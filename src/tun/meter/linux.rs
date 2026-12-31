use super::Sink;
use std::{
    ffi::CString,
    fs, io,
    mem::{size_of, size_of_val},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    thread,
};

// A zero protocol keeps the socket inactive until it is bound to the
// freshly created RayKoi TUN. SOCK_DGRAM strips the link-layer header.
pub(super) fn start(name: &str, sink: Sink) -> io::Result<()> {
    if name != super::super::adapter(std::process::id())
        || !fs::exists(format!("/sys/class/net/{name}/tun_flags"))?
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let name = CString::new(name)?;
    // SAFETY: the name is NUL-terminated, the returned index is checked and
    // each syscall receives a pointer to a live value of the indicated size.
    let fd = unsafe {
        let index = libc::if_nametoindex(name.as_ptr());
        if index == 0 {
            return Err(io::Error::last_os_error());
        }
        let raw = libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(raw);
        let mut addr: libc::sockaddr_ll = std::mem::zeroed();
        addr.sll_family = libc::AF_PACKET as _;
        addr.sll_protocol = (libc::ETH_P_ALL as u16).to_be();
        addr.sll_ifindex = index as i32;
        if libc::bind(raw, (&raw const addr).cast(), size_of_val(&addr) as _) != 0 {
            return Err(io::Error::last_os_error());
        }
        let timeout = libc::timeval {
            tv_sec: 0,
            tv_usec: 200_000,
        };
        if libc::setsockopt(
            raw,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const timeout).cast(),
            size_of::<libc::timeval>() as _,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        fd
    };
    thread::Builder::new()
        .name("tun-meter".into())
        .spawn(move || {
            // Only a prefix is needed for connection attribution. The byte count
            // comes from the IP length, including when offload coalesces packets.
            let mut prefix = [0u8; 2048];
            while sink.running() {
                // SAFETY: fd remains owned and the whole prefix is writable.
                let n = unsafe {
                    libc::recv(fd.as_raw_fd(), prefix.as_mut_ptr().cast(), prefix.len(), 0)
                };
                if n > 0 {
                    sink.packet(&prefix[..n as usize]);
                } else if n == 0
                    || !matches!(
                        io::Error::last_os_error().kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    )
                {
                    break;
                }
            }
        })?;
    Ok(())
}
