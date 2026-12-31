use super::{Application, Batch, Socket, UdpOwners};
use std::{
    cell::Cell,
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv6Addr, SocketAddr},
    os::{fd::FromRawFd, unix::fs::MetadataExt},
};

// Only a search-order hint for this worker. Even for a repeated PID the
// kernel socket inode and live descriptors must match on each connection.
thread_local! {
    static LAST_OWNER: Cell<Option<u32>> = const { Cell::new(None) };
}

// Ask the kernel for this exact client socket, without dumping /proc/net/tcp.
// The AF_INET lookup also handles IPv4-mapped dual-stack clients.
fn tcp_inode(client: SocketAddr, listener: SocketAddr, uid: u32) -> Option<u32> {
    const NETLINK_SOCK_DIAG: i32 = 4;
    const SOCK_DIAG_BY_FAMILY: u16 = 20;
    // SAFETY: no borrowed pointers. A fresh descriptor keeps replies isolated
    // and the kernel queues the result synchronously during the write.
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            NETLINK_SOCK_DIAG,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: the socket returned an owned descriptor and this is its only owner.
    let mut socket = unsafe { File::from_raw_fd(fd) };

    // Linux UAPI: nlmsghdr (16 bytes) followed by inet_diag_req_v2 (56).
    // Only addresses and ports use network byte order.
    let mut request = [0; 72];
    request[..4].copy_from_slice(&72_u32.to_ne_bytes());
    request[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    request[6..8].copy_from_slice(&1_u16.to_ne_bytes()); // NLM_F_REQUEST
    request[16] = if client.is_ipv4() {
        libc::AF_INET
    } else {
        libc::AF_INET6
    } as u8;
    request[17] = libc::IPPROTO_TCP as u8;
    request[20..24].fill(0xff); // all states
    request[24..26].copy_from_slice(&client.port().to_be_bytes());
    request[26..28].copy_from_slice(&listener.port().to_be_bytes());
    for (offset, ip) in [(28, client.ip()), (44, listener.ip())] {
        match ip {
            IpAddr::V4(addr) => request[offset..offset + 4].copy_from_slice(&addr.octets()),
            IpAddr::V6(addr) => request[offset..offset + 16].copy_from_slice(&addr.octets()),
        }
    }
    request[64..72].fill(0xff); // INET_DIAG_NOCOOKIE
    socket.write_all(&request).ok()?;

    // inet_diag_msg ends with the owner's UID and the socket inode.
    let mut reply = [0; 88];
    if socket.read(&mut reply).ok()? != reply.len()
        || reply[4..6] != SOCK_DIAG_BY_FAMILY.to_ne_bytes()
        || reply[80..84] != uid.to_ne_bytes()
    {
        return None;
    }
    let inode = u32::from_ne_bytes(reply[84..88].try_into().ok()?);
    (inode != 0).then_some(inode)
}

// /proc/net/{udp,udp6} represents each address as native-endian 32-bit
// words. The port is printed in host order, including for IPv6.
fn udp_row(line: &str, uid: u32) -> Option<(SocketAddr, u32)> {
    let mut fields = line.split_ascii_whitespace();
    let (ip, port) = fields.nth(1)?.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let owner = fields.nth(5)?.parse::<u32>().ok()?;
    let inode = fields.nth(1)?.parse::<u32>().ok()?;
    let word = |s| Some(u32::from_str_radix(s, 16).ok()?.to_ne_bytes());
    let ip = match ip.len() {
        8 => IpAddr::from(word(ip)?),
        32 => {
            let mut bytes = [0; 16];
            for (i, chunk) in bytes.chunks_exact_mut(4).enumerate() {
                chunk.copy_from_slice(&word(ip.get(i * 8..i * 8 + 8)?)?);
            }
            IpAddr::V6(Ipv6Addr::from(bytes))
        }
        _ => return None,
    };
    Some((
        SocketAddr::new(ip, port),
        if owner == uid { inode } else { 0 },
    ))
}

fn udp_sockets(uid: u32) -> UdpOwners {
    let mut owners = UdpOwners::default();
    for path in ["/proc/net/udp", "/proc/net/udp6"] {
        let Ok(file) = File::open(path) else { continue };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if let Some((addr, inode)) = udp_row(&line, uid) {
                owners.insert(addr, inode);
            }
        }
    }
    owners
}

pub(super) fn resolve(batch: &Batch) {
    // pkexec sets PKEXEC_UID to the invoking desktop user's UID. Only the
    // elevated helper uses it. Ordinary lookups stay with the effective UID.
    // SAFETY: geteuid has no arguments or preconditions.
    let mut uid = unsafe { libc::geteuid() };
    if uid == 0
        && let Ok(value) = std::env::var("PKEXEC_UID")
    {
        let Ok(caller) = value.parse() else { return };
        uid = caller;
    }
    let mut udp = None;
    let mut sockets: HashMap<u32, Vec<&Application>> = HashMap::new();
    for (&key, apps) in batch {
        let inode = match key {
            Socket::Tcp(local, remote) => tcp_inode(local, remote, uid),
            Socket::Udp(local) => udp.get_or_insert_with(|| udp_sockets(uid)).owner(local),
        };
        if let Some(inode) = inode {
            sockets.entry(inode).or_default().extend(apps);
        }
    }
    if sockets.is_empty() {
        return;
    }
    let last = LAST_OWNER.get();
    if let Some(pid) = last {
        check_process(pid, uid, &mut sockets);
        if sockets.is_empty() {
            return;
        }
    }
    let Ok(entries) = fs::read_dir("/proc") else {
        return;
    };
    // Newer processes first to catch short-lived clients such as curl.
    let mut pids: Vec<_> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .collect();
    pids.sort_unstable_by(|a, b| b.cmp(a));
    for pid in pids {
        if Some(pid) != last {
            check_process(pid, uid, &mut sockets);
            if sockets.is_empty() {
                return;
            }
        }
    }
}

fn check_process(pid: u32, uid: u32, sockets: &mut HashMap<u32, Vec<&Application>>) {
    let dir = format!("/proc/{pid}");
    if !fs::metadata(&dir).is_ok_and(|stat| stat.uid() == uid) {
        return;
    }
    let Ok(files) = fs::read_dir(format!("{dir}/fd")) else {
        return;
    };
    for file in files.flatten() {
        let Ok(target) = fs::read_link(file.path()) else {
            continue;
        };
        if let Some(key) = target
            .to_str()
            .and_then(|s| s.strip_prefix("socket:["))
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<u32>().ok())
            && let Some(apps) = sockets.remove(&key)
        {
            if let Ok(path) = fs::read_link(format!("{dir}/exe")) {
                for app in apps {
                    app.set(&path);
                }
                LAST_OWNER.set(Some(pid));
            }
            if sockets.is_empty() {
                return;
            }
        }
    }
}

#[cfg(all(test, target_endian = "little"))]
mod tests {
    use super::udp_row;

    #[test]
    fn parses_proc_udp_addresses_and_rejects_another_users_inode() {
        for (encoded, addr) in [
            ("010012C6", "198.18.0.1:443"),
            ("696C73FD000000000000000001000000", "[fd73:6c69::1]:443"),
        ] {
            let line = format!("1: {encoded}:01BB 00000000:0000 07 0:0 00:0 0 1234 0 555 2");
            assert_eq!(udp_row(&line, 1234), Some((addr.parse().unwrap(), 555)));
            assert_eq!(udp_row(&line, 9876), Some((addr.parse().unwrap(), 0)));
        }
    }
}
