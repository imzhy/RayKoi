//! Resolve original socket owners off the forwarding and sampling threads.
//! SOCKS uses its control connection. TUN supplies the original TCP tuple
//! or the local UDP endpoint seen on the virtual adapter.
#[cfg(target_os = "linux")]
#[path = "application/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "application/windows.rs"]
mod platform;

use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    sync::{Arc, OnceLock, mpsc},
    thread,
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Socket {
    Tcp(SocketAddr, SocketAddr),
    Udp(SocketAddr),
}

// A single UDP socket may talk to several sites in the same batch.
type Batch = HashMap<Socket, Vec<Application>>;

fn canonical(addr: SocketAddr) -> SocketAddr {
    SocketAddr::new(addr.ip().to_canonical(), addr.port())
}

// Windows returns PIDs and Linux returns inodes. Zero denotes an inaccessible
// owner or an ambiguous bind, including competing wildcard listeners.
#[derive(Default)]
struct UdpOwners(HashMap<SocketAddr, u32>);

impl UdpOwners {
    fn insert(&mut self, addr: SocketAddr, owner: u32) {
        self.0
            .entry(canonical(addr))
            .and_modify(|old| {
                if *old != owner {
                    *old = 0;
                }
            })
            .or_insert(owner);
    }

    fn owner(&self, addr: SocketAddr) -> Option<u32> {
        let addr = canonical(addr);
        let mut owner = self.0.get(&addr).copied();
        let mut check = |wildcard: SocketAddr| {
            if let Some(&candidate) = self.0.get(&wildcard) {
                if owner.is_some_and(|old| old != candidate) {
                    owner = Some(0);
                } else {
                    owner = Some(candidate);
                }
            }
        };
        if addr.is_ipv4() {
            check((Ipv4Addr::UNSPECIFIED, addr.port()).into());
        }
        // An IPv6 wildcard may be a dual-stack socket.
        check((Ipv6Addr::UNSPECIFIED, addr.port()).into());
        owner.filter(|&pid| pid != 0)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Application(Arc<OnceLock<String>>);

impl Application {
    pub(crate) fn name(&self) -> Option<&str> {
        self.0.get().map(String::as_str)
    }

    fn set(&self, path: &Path) {
        if let Some(name) = path.file_name().and_then(|s| s.to_str())
            && !name.trim().is_empty()
            && !name.contains(char::is_control)
        {
            let _ = self.0.set(name.to_owned());
        }
    }
}

pub(crate) struct Resolver(mpsc::SyncSender<(Socket, Application)>);

impl Default for Resolver {
    fn default() -> Self {
        const LIMIT: usize = 2048;
        let (tx, rx) = mpsc::sync_channel(LIMIT);
        // A burst of connections shares one table lookup. Dropping the sender
        // ends this worker, and a failed spawn simply leaves names unknown.
        let _ = thread::Builder::new()
            .name("raykoi-apps".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut batch = Batch::new();
                    for (key, app) in std::iter::once(first).chain(rx.try_iter().take(LIMIT - 1)) {
                        batch.entry(key).or_default().push(app);
                    }
                    platform::resolve(&batch);
                }
            });
        Self(tx)
    }
}

impl Resolver {
    pub(super) fn lookup(&self, peer: SocketAddr, local: Option<SocketAddr>) -> Application {
        if let Some(listener) = local
            && peer.ip().is_loopback()
            && listener.ip().is_loopback()
        {
            return self.enqueue(Socket::Tcp(canonical(peer), canonical(listener)));
        }
        Application::default()
    }

    pub(crate) fn lookup_tun(
        &self,
        local: SocketAddr,
        remote: SocketAddr,
        udp: bool,
    ) -> Application {
        let local = canonical(local);
        let remote = canonical(remote);
        if local.port() == 0 || local.ip().is_unspecified() || local.is_ipv4() != remote.is_ipv4() {
            return Application::default();
        }
        self.enqueue(if udp {
            Socket::Udp(local)
        } else {
            Socket::Tcp(local, remote)
        })
    }

    fn enqueue(&self, key: Socket) -> Application {
        // A full queue affects only the application label.
        let app = Application::default();
        let _ = self.0.try_send((key, app.clone()));
        app
    }
}

#[cfg(test)]
mod tests {
    use super::{Application, Resolver, UdpOwners};
    use std::{
        net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
        path::Path,
        time::{Duration, Instant},
    };

    #[test]
    fn keeps_only_the_executable_name() {
        let app = Application::default();
        app.set(Path::new("private/name\ninvalid"));
        assert_eq!(app.name(), None);
        app.set(Path::new("private/Editor.exe"));
        assert_eq!(app.name(), Some("Editor.exe"));
    }

    #[test]
    fn identifies_a_local_tcp_client() {
        let resolver = Resolver::default();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, peer) = listener.accept().unwrap();
        let app = resolver.lookup(peer, accepted.local_addr().ok());
        expect_current(&app);
        drop(client);
    }

    fn expect_current(app: &Application) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.name().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let exe = std::env::current_exe().unwrap();
        assert_eq!(app.name(), exe.file_name().unwrap().to_str());
    }

    #[test]
    fn tun_resolves_tcp_and_wildcard_udp_on_both_families() {
        let resolver = Resolver::default();
        for host in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
            let Ok(listener) = TcpListener::bind(SocketAddr::new(host, 0)) else {
                assert!(host.is_ipv6(), "IPv4 loopback required");
                continue;
            };
            let remote = listener.local_addr().unwrap();
            let client = TcpStream::connect(remote).unwrap();
            let (_accepted, local) = listener.accept().unwrap();
            expect_current(&resolver.lookup_tun(local, remote, false));
            drop(client);

            let bind = if host.is_ipv4() {
                "0.0.0.0:0"
            } else {
                "[::]:0"
            };
            let socket = UdpSocket::bind(bind).unwrap();
            let local = SocketAddr::new(host, socket.local_addr().unwrap().port());
            let apps = [
                resolver.lookup_tun(local, remote, true),
                resolver.lookup_tun(local, remote, true),
            ];
            for app in &apps {
                expect_current(app);
            }
        }
    }

    #[test]
    fn udp_ignores_unrelated_addresses_and_rejects_ambiguous_owners() {
        let mut owners = UdpOwners::default();
        let local = "198.18.0.1:3333".parse().unwrap();
        owners.insert("127.0.0.1:3333".parse().unwrap(), 1);
        assert_eq!(owners.owner(local), None);
        owners.insert("[::]:3333".parse().unwrap(), 2);
        assert_eq!(owners.owner(local), Some(2));
        owners.insert("[::ffff:198.18.0.1]:3333".parse().unwrap(), 2);
        assert_eq!(owners.owner(local), Some(2));
        owners.insert(local, 3);
        assert_eq!(owners.owner(local), None);
        owners.insert("[fd73::1]:3333".parse().unwrap(), 4);
        assert_eq!(owners.owner("[fd73::1]:3333".parse().unwrap()), None);
    }
}
