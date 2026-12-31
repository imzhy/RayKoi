//! Observe routing decisions on a private pipe. Only the core knows which
//! outbound won after sniffing, DNS, geo rules and policy priorities.
//! Never log raw lines: even a normal HTTP access entry can contain a URL.
use crate::engine::Core;
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read},
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_PENDING: usize = 16384;
const LIFETIME: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Local {
    Http(u16),
    Socks(u16),
    Udp(u16),
}

// A registration belongs to the relay socket, not the original application's
// port. If that socket is reused the new flow gets its own fresh decision.
#[derive(Default)]
pub(super) struct Decision(Arc<AtomicU8>);

impl Decision {
    pub(super) fn proxy(&self) -> Option<bool> {
        match self.0.load(Relaxed) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}

type Tuple = (SocketAddr, SocketAddr, bool);

#[derive(Default)]
struct State {
    local: HashMap<Local, Weak<AtomicU8>>,
    // In TUN mode the desktop still owns the loopback relay. Only forward
    // its internal socket keys and decisions over the existing private pipe.
    forward: Option<HashMap<Local, bool>>,
    tun: HashMap<Tuple, (Instant, bool)>,
}

// Never share a registry between engines, including on a quick reconnect.
#[derive(Clone, Default)]
pub(crate) struct Routes(Arc<Mutex<State>>);

impl Routes {
    pub(crate) fn helper() -> Self {
        Self(Arc::new(Mutex::new(State {
            forward: Some(HashMap::new()),
            ..Default::default()
        })))
    }

    pub(crate) fn take_local(&self) -> Vec<(Local, bool)> {
        self.state()
            .forward
            .as_mut()
            .map(|m| m.drain().collect())
            .unwrap_or_default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn register(&self, key: Local, decision: &Decision) {
        let mut state = self.state();
        if state.local.len() >= MAX_PENDING {
            state.local.retain(|_, weak| weak.strong_count() != 0);
        }
        state.local.insert(key, Arc::downgrade(&decision.0));
    }

    pub(super) fn set_local(&self, key: Local, proxy: bool) {
        let mut state = self.state();
        if let Some(events) = &mut state.forward {
            if events.len() < MAX_PENDING || events.contains_key(&key) {
                *events.entry(key).or_insert(true) &= proxy;
            }
        } else if let Some(flag) = state.local.get(&key).and_then(Weak::upgrade) {
            // On mixed routes in a reused HTTP stream, don't attribute
            // ambiguous bytes to the node. A direct decision wins.
            flag.fetch_max(if proxy { 1 } else { 2 }, Relaxed);
        }
    }

    pub(crate) fn set_tun(&self, local: SocketAddr, remote: SocketAddr, udp: bool, proxy: bool) {
        let mut state = self.state();
        let key = (local, remote, udp);
        if state.tun.len() >= MAX_PENDING && !state.tun.contains_key(&key) {
            state.tun.retain(|_, (at, _)| at.elapsed() < LIFETIME);
            if state.tun.len() >= MAX_PENDING {
                state.tun.clear();
            }
        }
        state.tun.insert(key, (Instant::now(), proxy));
    }

    pub(crate) fn take_tun(
        &self,
        local: SocketAddr,
        remote: SocketAddr,
        udp: bool,
    ) -> Option<bool> {
        let (at, result) = self.state().tun.remove(&(local, remote, udp))?;
        (at.elapsed() < LIFETIME).then_some(result)
    }

    pub(crate) fn listen(self, core: Core, pipe: impl Read + Send + 'static) -> io::Result<()> {
        thread::Builder::new()
            .name("raykoi-routes".into())
            .spawn(move || {
                let mut pending = Pending::new();
                read_lines(pipe, |line| match core {
                    Core::Xray => self.xray(line),
                    Core::SingBox => self.sing_box(line, &mut pending),
                });
            })?;
        Ok(())
    }

    fn xray(&self, line: &str) {
        // 'from tcp:... accepted tcp:... [socks-in >> proxy]'.
        // Explicit rules use ->, default routes use >>. HTTP has no tcp:.
        let Some((head, route)) = line.strip_suffix(']').and_then(|s| s.rsplit_once(" [")) else {
            return;
        };
        let Some((tag, outbound)) = route
            .split_once(" -> ")
            .or_else(|| route.split_once(" >> "))
            .or_else(|| route.split_once(" ==> "))
        else {
            return;
        };
        let Some((_, rest)) = head.split_once(" from ") else {
            return;
        };
        let Some((src, dst)) = rest.split_once(" accepted ") else {
            return;
        };
        let udp = src.starts_with("udp:");
        let parse = |s: &str| {
            s.strip_prefix("tcp:")
                .or_else(|| s.strip_prefix("udp:"))
                .unwrap_or(s)
                .parse::<SocketAddr>()
                .ok()
        };
        let Some(local) = parse(src) else { return };
        let proxy = outbound == "proxy";
        match tag {
            "http-in" if local.ip().is_loopback() => {
                self.set_local(Local::Http(local.port()), proxy)
            }
            "socks-in" if local.ip().is_loopback() => {
                self.set_local(
                    if udp {
                        Local::Udp(local.port())
                    } else {
                        Local::Socks(local.port())
                    },
                    proxy,
                );
            }
            "tun" => {
                if let Some(remote) = parse(dst) {
                    self.set_tun(local, remote, udp, proxy);
                }
            }
            _ => {}
        }
    }

    fn sing_box(&self, line: &str, pending: &mut Pending) {
        // Interleaved 'from', 'to' and outbound events carry the core's
        // connection ID. For SOCKS UDP the source is the TCP control socket.
        let Some((context, body)) = line
            .strip_prefix("INFO[")
            .and_then(|s| s.split_once("] ["))
            .and_then(|(_, rest)| rest.split_once("] "))
        else {
            return;
        };
        let Some(id) = context
            .split_ascii_whitespace()
            .next()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            return;
        };
        let Some((component, event)) = body.split_once(": ") else {
            return;
        };
        if component.starts_with("outbound/") && event.starts_with("outbound ") {
            if let Some((time, source)) = pending.remove(&id)
                && time.elapsed() < LIFETIME
            {
                let proxy = component.ends_with("[proxy]");
                match source {
                    Source::Loopback(key) => self.set_local(key, proxy),
                    Source::Tun(local, Some(remote), udp) => {
                        self.set_tun(local, remote, udp, proxy)
                    }
                    Source::Tun(_, None, _) => {}
                }
            }
            return;
        }
        let Some(rest) = event.strip_prefix("inbound ") else {
            return;
        };
        let udp = rest.starts_with("packet ");
        let Some(rest) = rest
            .strip_prefix("packet ")
            .unwrap_or(rest)
            .strip_prefix("connection ")
        else {
            return;
        };
        if let Some(s) = rest.strip_prefix("from ") {
            pending.remove(&id);
            let Ok(local) = s.parse::<SocketAddr>() else {
                return;
            };
            let source = match component {
                "inbound/http[http-in]" if local.ip().is_loopback() => {
                    Source::Loopback(Local::Http(local.port()))
                }
                "inbound/socks[socks-in]" if local.ip().is_loopback() => {
                    Source::Loopback(Local::Socks(local.port()))
                }
                "inbound/tun[tun]" => Source::Tun(local, None, udp),
                _ => return,
            };
            if pending.len() >= MAX_PENDING {
                pending.retain(|_, (at, _)| at.elapsed() < LIFETIME);
                if pending.len() >= MAX_PENDING {
                    pending.clear();
                }
            }
            pending.insert(id, (Instant::now(), source));
        } else if component == "inbound/tun[tun]"
            && let Some(s) = rest.strip_prefix("to ")
            && let Some((_, Source::Tun(_, dest, _))) = pending.get_mut(&id)
        {
            *dest = s.parse().ok();
        }
    }
}

enum Source {
    Loopback(Local),
    Tun(SocketAddr, Option<SocketAddr>, bool),
}
type Pending = HashMap<u32, (Instant, Source)>;

// Bound memory even for malformed lines, and discard their entire remainder.
fn read_lines(pipe: impl Read, mut handle: impl FnMut(&str)) {
    const MAX: usize = 16 * 1024;
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    loop {
        line.clear();
        if !matches!(reader.by_ref().take(MAX as u64).read_until(b'\n', &mut line), Ok(n) if n > 0)
        {
            break;
        }
        if !line.ends_with(b"\n") {
            if reader.skip_until(b'\n').is_err() {
                break;
            }
            continue;
        }
        if let Ok(s) = std::str::from_utf8(&line) {
            handle(s.trim_end());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xray_accepts_only_the_selected_tag_and_matching_socket() {
        let routes = Routes::default();
        let http = Decision::default();
        let udp = Decision::default();
        routes.register(Local::Http(61642), &http);
        routes.register(Local::Udp(61642), &udp);
        routes.xray("2026/12/31 01:02:03 from 127.0.0.1:61642 accepted http://site.test/path?q=hidden [http-in -> direct]");
        routes.xray("2026/12/31 01:02:03 from udp:127.0.0.1:61642 accepted udp:127.0.0.2:53 [socks-in >> proxy]");
        assert_eq!(http.proxy(), Some(false));
        assert_eq!(udp.proxy(), Some(true));
        let next = Decision::default();
        routes.register(Local::Http(61642), &next);
        routes
            .xray("2026/12/31 01:02:03 from 127.0.0.1:61642 rejected //host:80 [http-in -> proxy]");
        assert_eq!(next.proxy(), None);
        routes
            .xray("2026/12/31 01:02:03 from 127.0.0.1:61642 accepted //host:80 [http-in -> proxy]");
        assert_eq!(next.proxy(), Some(true));
        assert_eq!(http.proxy(), Some(false));
        routes.xray("2026/12/31 01:02:03 from tcp:198.18.0.1:7777 accepted tcp:192.0.2.5:443 [tun -> blocked]");
        let src = "198.18.0.1:7777".parse().unwrap();
        let dst = "192.0.2.5:443".parse().unwrap();
        assert_eq!(routes.take_tun(src, dst, true), None);
        assert_eq!(routes.take_tun(src, dst, false), Some(false));
        assert_eq!(routes.take_tun(src, dst, false), None);
    }

    #[test]
    fn sing_box_keeps_interleaved_sessions_and_tun_destinations_separate() {
        let routes = Routes::default();
        let mut pending = Pending::new();
        let tcp = Decision::default();
        routes.register(Local::Socks(1155), &tcp);
        for event in [
            "[123 0ms] inbound/socks[socks-in]: inbound connection from 127.0.0.1:1155",
            "[124 0ms] inbound/tun[tun]: inbound packet connection from [fd73:6c69:6e6b::1]:5855",
            "[125 0ms] inbound/tun[tun]: inbound connection from 198.18.0.1:1234",
            "[124 1ms] inbound/tun[tun]: inbound packet connection to [2001:db8::1]:53",
            "[123 1ms] inbound/socks[socks-in]: inbound connection to example.org:443",
            "[125 1ms] inbound/tun[tun]: inbound connection to 192.0.2.5:443",
            "[125 1ms] outbound/direct[direct]: outbound connection to 192.0.2.5:443",
            "[123 2ms] outbound/tuic[proxy]: outbound connection to example.org:443",
            "[124 2ms] outbound/tuic[proxy]: outbound packet connection to [2001:db8::1]:53",
        ] {
            routes.sing_box(&format!("INFO[0000] {event}"), &mut pending);
        }
        assert!(pending.is_empty());
        assert_eq!(tcp.proxy(), Some(true));
        let src = "[fd73:6c69:6e6b::1]:5855".parse().unwrap();
        let dst = "[2001:db8::1]:53".parse().unwrap();
        assert_eq!(routes.take_tun(src, dst, true), Some(true));
        assert_eq!(
            routes.take_tun(
                "198.18.0.1:1234".parse().unwrap(),
                "192.0.2.5:443".parse().unwrap(),
                false
            ),
            Some(false)
        );
    }

    #[test]
    fn oversized_lines_are_completely_skipped() {
        let line = format!("{}tail\nnext\r\n", "x".repeat(20000));
        let mut seen = Vec::new();
        read_lines(line.as_bytes(), |s| seen.push(s.to_owned()));
        assert_eq!(seen, ["next"]);
    }
}
