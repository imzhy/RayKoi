//! Read-only IP accounting on the adapter created by this TUN helper.
//! Never switch a physical adapter or the TUN into promiscuous mode.
use super::Sink;
use std::{
    io,
    mem::{size_of, size_of_val},
    net::Ipv6Addr,
    os::windows::io::{FromRawSocket, OwnedSocket},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    NetworkManagement::IpHelper::{
        FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_ROW,
    },
    Networking::WinSock::*,
};

const V4: [u8; 4] = [198, 18, 0, 1];
const V6: [u8; 16] = Ipv6Addr::new(0xfd73, 0x6c69, 0x6e6b, 0, 0, 0, 0, 1).octets();

pub(super) fn start(name: &str, sink: Sink) -> io::Result<()> {
    if name != crate::tun::adapter(std::process::id()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let luid = crate::tun::platform::luid(name).ok_or(io::ErrorKind::NotFound)?;
    // SAFETY: the converter initialized the full 64-bit NET_LUID union.
    let id = unsafe { luid.Value };
    // A disabled IPv6 stack must not prevent IPv4 metering (and vice versa).
    let spawn = |v6: bool| {
        let sink = sink.clone();
        let worker = if v6 { "tun-ipv6" } else { "tun-ipv4" };
        thread::Builder::new()
            .name(worker.into())
            .spawn(move || observe(id, v6, sink))
    };
    let v4 = spawn(false);
    let v6 = spawn(true);
    v4.or(v6).map(drop)
}

// SIO_RCVALL selects its interface by the bound address. Refuse even a valid
// TUN address if that address also exists on another interface.
fn interface(id: u64, v6: bool) -> Option<u32> {
    let family = if v6 { AF_INET6 } else { AF_INET };
    let mut table = ptr::null_mut();
    // SAFETY: IP Helper returns a system-allocated table of NumEntries rows.
    // Check si_family before reading the matching address union member. No
    // references into the allocation survive FreeMibTable.
    unsafe {
        if GetUnicastIpAddressTable(family, &mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*table).NumEntries as usize,
        );
        let mut matching = rows.iter().filter(|r| {
            r.Address.si_family == family
                && if v6 {
                    r.Address.Ipv6.sin6_addr.u.Byte == V6
                } else {
                    r.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes() == V4
                }
        });
        let index = matching
            .next()
            .filter(|r| {
                r.InterfaceLuid.Value == id
                    && r.InterfaceIndex != 0
                    && r.DadState == IpDadStatePreferred
                    && matching.next().is_none()
            })
            .map(|r| r.InterfaceIndex);
        FreeMibTable(table.cast());
        index
    }
}

struct Winsock;

impl Drop for Winsock {
    fn drop(&mut self) {
        // SAFETY: matched to a successful WSAStartup, after the socket closes.
        unsafe {
            WSACleanup();
        }
    }
}

fn observe(id: u64, v6: bool, sink: Sink) {
    // SAFETY: the output points to a fully sized, writable WSADATA.
    if unsafe { WSAStartup(0x0202, &mut WSADATA::default()) } != 0 {
        return;
    }
    let _winsock = Winsock;
    // The adapter appears before the core finishes assigning its addresses.
    let deadline = Instant::now() + Duration::from_secs(5);
    let index = loop {
        if !sink.running() || Instant::now() >= deadline {
            return;
        }
        if let Some(index) = interface(id, v6) {
            break index;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let (family, protocol) = if v6 {
        (AF_INET6, IPPROTO_IPV6)
    } else {
        (AF_INET, IPPROTO_IP)
    };
    // SAFETY: the default provider is selected and no protocol pointer is used.
    let fd = unsafe {
        WSASocketW(
            family.into(),
            SOCK_RAW,
            protocol,
            ptr::null(),
            0,
            WSA_FLAG_NO_HANDLE_INHERIT | WSA_FLAG_OVERLAPPED,
        )
    };
    if fd == INVALID_SOCKET {
        return;
    }
    // SAFETY: WSASocketW returned an unowned, valid socket.
    let _socket = unsafe { OwnedSocket::from_raw_socket(fd as _) };
    let (addr, len) = if v6 {
        (
            SOCKADDR_INET {
                Ipv6: SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_addr: IN6_ADDR {
                        u: IN6_ADDR_0 { Byte: V6 },
                    },
                    ..Default::default()
                },
            },
            size_of::<SOCKADDR_IN6>(),
        )
    } else {
        (
            SOCKADDR_INET {
                Ipv4: SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(V4),
                        },
                    },
                    ..Default::default()
                },
            },
            size_of::<SOCKADDR_IN>(),
        )
    };
    // SAFETY: the sockaddr length matches the initialized union member.
    if unsafe { bind(fd, ptr::from_ref(&addr).cast(), len as i32) } != 0
        || interface(id, v6) != Some(index)
    {
        return;
    }
    let mut returned = 0;
    // SAFETY: both operations are synchronous. Nonblocking reads and bounded
    // polling let the worker stop even on an idle or disappearing adapter.
    unsafe {
        if ioctlsocket(fd, FIONBIO, &mut 1) != 0
            || WSAIoctl(
                fd,
                SIO_RCVALL,
                ptr::from_ref(&RCVALL_IPLEVEL).cast(),
                size_of::<RCVALL_VALUE>() as u32,
                ptr::null_mut(),
                0,
                &mut returned,
                ptr::null_mut(),
                None,
            ) != 0
        {
            return;
        }
    }
    let recv_msg = if v6 { ipv6_recv_msg(fd) } else { None };
    let mut buffer = vec![0u8; 40 + 65_535 + 40];
    let mut poll = WSAPOLLFD {
        fd,
        events: POLLRDNORM,
        revents: 0,
    };
    let mut checked = Instant::now();
    while sink.running() {
        if checked.elapsed() >= Duration::from_secs(1) {
            if interface(id, v6) != Some(index) {
                return;
            }
            checked = Instant::now();
        }
        match receive(fd, recv_msg, v6, index, &mut buffer) {
            Ok(Some(packet)) => sink.packet(packet),
            Ok(None) | Err(WSAEMSGSIZE) => (),
            Err(WSAEWOULDBLOCK) => {
                // SAFETY: one valid descriptor and one writable poll result.
                if unsafe { WSAPoll(&mut poll, 1, 100) } < 0
                    || poll.revents & (POLLERR | POLLHUP | POLLNVAL) != 0
                {
                    return;
                }
            }
            Err(_) => return,
        }
    }
}

fn ipv6_recv_msg(fd: SOCKET) -> LPFN_WSARECVMSG {
    let mut receive: LPFN_WSARECVMSG = None;
    let mut returned = 0;
    // SAFETY: request the function pointer for this exact Winsock provider.
    // If ancillary data is unavailable, only accept complete IP packets.
    unsafe {
        if setsockopt(
            fd,
            IPPROTO_IPV6,
            IPV6_PKTINFO,
            ptr::from_ref(&1u32).cast(),
            4,
        ) != 0
            || WSAIoctl(
                fd,
                SIO_GET_EXTENSION_FUNCTION_POINTER,
                ptr::from_ref(&WSAID_WSARECVMSG).cast(),
                size_of_val(&WSAID_WSARECVMSG) as u32,
                ptr::from_mut(&mut receive).cast(),
                size_of::<LPFN_WSARECVMSG>() as u32,
                &mut returned,
                ptr::null_mut(),
                None,
            ) != 0
        {
            return None;
        }
    }
    receive
}

// Only IPV6_PKTINFO is requested. Its control message starts with a
// pointer-aligned WSACMSGHDR, immediately followed by the IN6_PKTINFO.
#[repr(C)]
#[derive(Default)]
struct PacketInfo {
    header: CMSGHDR,
    data: IN6_PKTINFO,
}

fn receive(
    fd: SOCKET,
    recv_msg: LPFN_WSARECVMSG,
    v6: bool,
    index: u32,
    buffer: &mut [u8],
) -> Result<Option<&[u8]>, WSA_ERROR> {
    let payload = &mut buffer[40..];
    let mut source = SOCKADDR_IN6::default();
    let mut meta = PacketInfo::default();
    let mut data = WSABUF {
        len: payload.len() as u32,
        buf: payload.as_mut_ptr(),
    };
    let mut msg = WSAMSG {
        name: ptr::from_mut(&mut source).cast(),
        namelen: size_of_val(&source) as i32,
        lpBuffers: &mut data,
        dwBufferCount: 1,
        Control: WSABUF {
            len: size_of_val(&meta) as u32,
            buf: ptr::from_mut(&mut meta).cast(),
        },
        dwFlags: 0,
    };
    // SAFETY: all buffers are initialized, writable and live for the synchronous
    // call. No pointer or reference escapes a single receive operation.
    let size = unsafe {
        if let Some(read) = recv_msg {
            let mut n = 0;
            if read(fd, &mut msg, &mut n, ptr::null_mut(), None) != 0 {
                return Err(WSAGetLastError());
            }
            n as usize
        } else {
            let n = recv(fd, data.buf, data.len as i32, 0);
            if n < 0 {
                return Err(WSAGetLastError());
            }
            n as usize
        }
    };
    if size > payload.len() || msg.dwFlags & MSG_TRUNC != 0 {
        return Ok(None);
    }
    let packet = &payload[..size];
    if !v6 {
        let valid =
            size >= 20 && packet[0] >> 4 == 4 && ((packet[12..16] == V4) ^ (packet[16..20] == V4));
        return Ok(valid.then_some(&buffer[40..40 + size]));
    }
    if size >= 40
        && packet[0] >> 4 == 6
        && u16::from_be_bytes([packet[4], packet[5]]) as usize + 40 == size
        && ((packet[8..24] == V6) ^ (packet[24..40] == V6))
    {
        return Ok(Some(&buffer[40..40 + size]));
    }
    // Some providers strip IPv6 headers on raw sockets. Reconstruct only
    // from verified source and destination metadata on this interface.
    let needed = size_of::<CMSGHDR>() + size_of::<IN6_PKTINFO>();
    if msg.dwFlags & MSG_CTRUNC != 0
        || msg.namelen < size_of_val(&source) as i32
        || source.sin6_family != AF_INET6
        || (msg.Control.len as usize) < needed
        || meta.header.cmsg_len < needed
        || meta.header.cmsg_level != IPPROTO_IPV6
        || meta.header.cmsg_type != IPV6_PKTINFO
        || meta.data.ipi6_ifindex != index
    {
        return Ok(None);
    }
    // SAFETY: both IPv6 address members were initialized and layout-checked.
    let (src, dst) = unsafe { (source.sin6_addr.u.Byte, meta.data.ipi6_addr.u.Byte) };
    Ok(restore_header(&mut buffer[..40 + size], src, dst))
}

fn restore_header(buffer: &mut [u8], src: [u8; 16], dst: [u8; 16]) -> Option<&[u8]> {
    if (src == V6) == (dst == V6) {
        return None;
    }
    let (header, data) = buffer.split_at_mut(40);
    let size = u16::try_from(data.len()).ok()?;
    // A stripped IPv6 header also loses Next Header. Verify the transport
    // checksum, including the IPv6 pseudo-header, before assigning TCP/UDP.
    let mut sum = size as u32;
    for bytes in [src.as_slice(), dst.as_slice(), data as &[u8]] {
        for word in bytes.chunks(2) {
            sum += u16::from_be_bytes([word[0], word.get(1).copied().unwrap_or(0)]) as u32;
        }
    }
    let proto = if (sum + 17) % 65_535 == 0
        && size >= 8
        && u16::from_be_bytes([data[4], data[5]]) == size
    {
        17
    } else if (sum + 6) % 65_535 == 0
        && size >= 20
        && (20..=size).contains(&((data[12] >> 4) as u16 * 4))
    {
        6
    } else {
        return None;
    };
    header.fill(0);
    header[0] = 0x60;
    header[4..6].copy_from_slice(&size.to_be_bytes());
    header[6] = proto;
    header[8..24].copy_from_slice(&src);
    header[24..40].copy_from_slice(&dst);
    Some(buffer)
}

#[cfg(test)]
mod tests {
    use super::{Ipv6Addr, V6, restore_header};

    const PEER: [u8; 16] = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 7).octets();

    #[test]
    fn stripped_ipv6_uses_verified_lengths_addresses_and_transport() {
        let mut udp = [0u8; 51];
        udp[40..].copy_from_slice(&[4, 210, 0, 53, 0, 11, 0xf0, 0xc5, 1, 2, 3]);
        let packet = restore_header(&mut udp, V6, PEER).unwrap();
        assert_eq!(&packet[..8], &[0x60, 0, 0, 0, 0, 11, 17, 0]);
        assert_eq!(packet[8..24], V6);
        assert_eq!(packet[24..40], PEER);
        assert!(restore_header(&mut udp, PEER, PEER).is_none());
        udp[50] ^= 1;
        assert!(restore_header(&mut udp, V6, PEER).is_none());

        let mut tcp = [0u8; 60];
        tcp[40..].copy_from_slice(&[
            1, 187, 4, 210, 0, 0, 0, 1, 0, 0, 0, 2, 0x50, 0x10, 0, 127, 0xa2, 0xbc, 0, 0,
        ]);
        let packet = restore_header(&mut tcp, PEER, V6).unwrap();
        assert_eq!(&packet[4..7], &[0, 20, 6]);
        assert_eq!(packet[8..24], PEER);
        assert_eq!(packet[24..40], V6);
    }
}
