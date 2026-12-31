use super::{Batch, Socket, UdpOwners, canonical};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    mem::size_of_val,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
        UDP_TABLE_OWNER_PID,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    Security::{
        GetLengthSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
};

fn process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: OpenProcess returns an owned, query-only handle or null.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

fn user_sid(process: &OwnedHandle) -> Option<Vec<u8>> {
    let mut token = ptr::null_mut();
    // SAFETY: request only token information. The buffer is pointer-aligned
    // and large enough for TOKEN_USER followed by the largest supported SID.
    unsafe {
        if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut contents = [0usize; 32];
        let mut bytes = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            contents.as_mut_ptr().cast(),
            size_of_val(&contents) as u32,
            &mut bytes,
        ) == 0
        {
            return None;
        }
        // The SID points into this buffer. Copy the value before returning.
        let sid = (*contents.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let len = GetLengthSid(sid);
        if len == 0 || len > SECURITY_MAX_SID_SIZE {
            return None;
        }
        Some(std::slice::from_raw_parts(sid.cast::<u8>(), len as usize).to_vec())
    }
}

fn desktop_user() -> Option<Vec<u8>> {
    // The TUN pipe handshake has validated the calling GUI's PID. The user
    // approving UAC can be a different account from the desktop client.
    let mut args = std::env::args_os().skip(1);
    let pid = if args.next().as_deref() == Some(OsStr::new("--tun-helper")) {
        args.next()?.to_str()?.parse().ok()?
    } else {
        std::process::id()
    };
    user_sid(&process(pid)?)
}

fn image(pid: u32, user: &[u8]) -> Option<PathBuf> {
    let handle = process(pid)?;
    if user_sid(&handle)? != user {
        return None;
    }
    let mut path = [0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: valid process handle, UTF-16 buffer and length in code units.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    };
    (ok != 0).then(|| PathBuf::from(OsString::from_wide(&path[..len as usize])))
}

fn table(family: u16, udp: bool) -> Vec<u32> {
    // One DWORD count followed by DWORD-aligned OWNER_PID rows. Allow for
    // growth between retries without allocating an unbounded table.
    let mut words = vec![0u32; 4096];
    for _ in 0..3 {
        let mut bytes = size_of_val(words.as_slice()) as u32;
        let buf = words.as_mut_ptr().cast();
        // SAFETY: the vector is initialized, aligned, and writable for bytes.
        let status = unsafe {
            if udp {
                GetExtendedUdpTable(buf, &mut bytes, 0, family.into(), UDP_TABLE_OWNER_PID, 0)
            } else {
                GetExtendedTcpTable(
                    buf,
                    &mut bytes,
                    0,
                    family.into(),
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            }
        };
        match status {
            NO_ERROR => return words,
            ERROR_INSUFFICIENT_BUFFER if bytes <= 16 * 1024 * 1024 => {
                words.resize(bytes.div_ceil(4) as usize + 256, 0);
            }
            _ => break,
        }
    }
    vec![]
}

fn endpoint(ip: impl Into<IpAddr>, port: u32) -> SocketAddr {
    canonical(SocketAddr::new(ip.into(), u16::from_be(port as u16)))
}

fn udp_sockets() -> UdpOwners {
    let mut owners = UdpOwners::default();
    if let Some((&count, words)) = table(AF_INET, true).split_first() {
        // SAFETY: the DWORD-aligned C rows contain only integers. align_to
        // limits the slice to complete rows in the allocated buffer.
        let rows = unsafe { words.align_to::<MIB_UDPROW_OWNER_PID>().1 };
        for row in rows.iter().take(count as usize) {
            owners.insert(
                endpoint(
                    Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()),
                    row.dwLocalPort,
                ),
                row.dwOwningPid,
            );
        }
    }
    if let Some((&count, words)) = table(AF_INET6, true).split_first() {
        // SAFETY: as above, with a 16-byte address.
        let rows = unsafe { words.align_to::<MIB_UDP6ROW_OWNER_PID>().1 };
        for row in rows.iter().take(count as usize) {
            owners.insert(
                endpoint(Ipv6Addr::from(row.ucLocalAddr), row.dwLocalPort),
                row.dwOwningPid,
            );
        }
    }
    owners
}

pub(super) fn resolve(batch: &Batch) {
    thread_local! {
        static USER: Option<Vec<u8>> = desktop_user();
    }
    USER.with(|user| {
        if let Some(user) = user {
            resolve_for_user(batch, user);
        }
    });
}

fn resolve_for_user(batch: &Batch, user: &[u8]) {
    // Only cache a PID within a single snapshot so PID reuse cannot result
    // in a stale application label on later lookups.
    let mut images = HashMap::new();
    let mut assign = |key, pid| {
        if pid != 0
            && let Some(apps) = batch.get(&key)
            && let Some(path) = images.entry(pid).or_insert_with(|| image(pid, user))
        {
            for app in apps {
                app.set(path);
            }
        }
    };
    let mut udp = None;
    for &key in batch.keys() {
        if let Socket::Udp(local) = key
            && let Some(pid) = udp.get_or_insert_with(udp_sockets).owner(local)
        {
            assign(key, pid);
        }
    }
    if batch
        .keys()
        .any(|k| matches!(k, Socket::Tcp(local, _) if local.is_ipv4()))
        && let Some((&count, words)) = table(AF_INET, false).split_first()
    {
        // SAFETY: the C rows contain only DWORDs, all bit patterns valid.
        let rows = unsafe { words.align_to::<MIB_TCPROW_OWNER_PID>().1 };
        for row in rows.iter().take(count as usize) {
            assign(
                Socket::Tcp(
                    endpoint(
                        Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()),
                        row.dwLocalPort,
                    ),
                    endpoint(
                        Ipv4Addr::from(row.dwRemoteAddr.to_ne_bytes()),
                        row.dwRemotePort,
                    ),
                ),
                row.dwOwningPid,
            );
        }
    }
    if batch.iter().any(|(key, apps)| {
        matches!(key, Socket::Tcp(..)) && apps.iter().any(|app| app.name().is_none())
    }) && let Some((&count, words)) = table(AF_INET6, false).split_first()
    {
        // SAFETY: as above, with two additional byte arrays. IPv4-mapped
        // endpoints are normalized to the corresponding IPv4 tuples.
        let rows = unsafe { words.align_to::<MIB_TCP6ROW_OWNER_PID>().1 };
        for row in rows.iter().take(count as usize) {
            assign(
                Socket::Tcp(
                    endpoint(Ipv6Addr::from(row.ucLocalAddr), row.dwLocalPort),
                    endpoint(Ipv6Addr::from(row.ucRemoteAddr), row.dwRemotePort),
                ),
                row.dwOwningPid,
            );
        }
    }
}
