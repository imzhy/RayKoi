//! Join packet counts on the temporary adapter to this core's routing
//! decisions. Only confirmed proxy flows contribute to the totals and
//! breakdowns sent to the GUI over the private control pipe.
mod host;
#[cfg(target_os = "linux")]
#[path = "meter/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "meter/windows.rs"]
mod platform;
#[cfg(test)]
mod tests;

use crate::monitor::{
    Usage,
    application::{Application, Resolver},
    routes::Routes,
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const V4: IpAddr = IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1));
const V6: IpAddr = IpAddr::V6(Ipv6Addr::new(0xfd73, 0x6c69, 0x6e6b, 0, 0, 0, 0, 1));
const PEER4: IpAddr = IpAddr::V4(Ipv4Addr::new(198, 18, 0, 2));
const PEER6: IpAddr = IpAddr::V6(Ipv6Addr::new(0xfd73, 0x6c69, 0x6e6b, 0, 0, 0, 0, 2));
const MAX_FLOWS: usize = 8192;
const ROUTE_WAIT: Duration = Duration::from_secs(10);
const UDP_IDLE: Duration = Duration::from_secs(20);

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct Key {
    local: SocketAddr,
    remote: SocketAddr,
    udp: bool,
}

struct Packet<'a> {
    key: Key,
    sent: bool,
    len: u64,
    syn: Option<u32>,
    closed: bool,
    prefix: &'a [u8],
}

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn parse(bytes: &[u8]) -> Option<Packet<'_>> {
    let (source, dest, mut proto, mut offset, len) = match bytes.first()? >> 4 {
        4 => {
            let ip = |n| {
                Some(IpAddr::V4(Ipv4Addr::from(
                    <[u8; 4]>::try_from(bytes.get(n..n + 4)?).ok()?,
                )))
            };
            let header = usize::from(bytes[0] & 15) * 4;
            if header < 20 || word(bytes, 6)? & 0x1fff != 0 {
                return None;
            }
            (ip(12)?, ip(16)?, bytes[9], header, word(bytes, 2)? as usize)
        }
        6 => {
            let ip = |n| {
                Some(IpAddr::V6(Ipv6Addr::from(
                    <[u8; 16]>::try_from(bytes.get(n..n + 16)?).ok()?,
                )))
            };
            (ip(8)?, ip(24)?, bytes[6], 40, 40 + word(bytes, 4)? as usize)
        }
        _ => return None,
    };
    let sent = matches!(source, V4 | V6);
    if sent == matches!(dest, V4 | V6) {
        return None;
    }
    let bytes = &bytes[..len.min(bytes.len())];
    if source.is_ipv6() {
        for _ in 0..8 {
            let ext = bytes.get(offset..)?;
            let size = match proto {
                0 | 43 | 60 => (usize::from(*ext.get(1)?) + 1) * 8,
                44 if word(ext, 2)? & 0xfff8 == 0 => 8,
                51 => (usize::from(*ext.get(1)?) + 2) * 4,
                _ => break,
            };
            proto = *ext.first()?;
            offset += size;
        }
    }
    let data = bytes.get(offset..)?;
    let (syn, closed, prefix) = match proto {
        6 => {
            let header = usize::from(*data.get(12)? >> 4) * 4;
            if header < 20 {
                return None;
            }
            let payload = data.get(header..)?;
            let flags = data[13];
            let syn = if sent && flags & 0x12 == 2 {
                Some(u32::from_be_bytes(data[4..8].try_into().ok()?))
            } else {
                None
            };
            (syn, flags & 5 != 0, if sent { payload } else { &[][..] })
        }
        17 if data.len() >= 8 => (None, false, &[][..]),
        _ => return None,
    };
    let a = SocketAddr::new(source, word(data, 0)?);
    let b = SocketAddr::new(dest, word(data, 2)?);
    let (local, remote) = if sent { (a, b) } else { (b, a) };
    Some(Packet {
        key: Key {
            local,
            remote,
            udp: proto == 17,
        },
        sent,
        len: len as u64,
        syn,
        closed,
        prefix,
    })
}

struct Flow {
    app: Application,
    site: String,
    proxy: Option<bool>,
    syn: Option<u32>,
    inspect: bool,
    closed: bool,
    first: Instant,
    last: Instant,
    lookup: Instant,
    up: u64,
    down: u64,
}

impl Flow {
    fn drain(&mut self, usage: &mut Usage) {
        if self.proxy == Some(true) && (self.up != 0 || self.down != 0) {
            usage.record(
                self.app.name().unwrap_or_default(),
                &self.site,
                self.up,
                self.down,
            );
        }
        self.up = 0;
        self.down = 0;
    }

    fn expired(&self, now: Instant, udp: bool) -> bool {
        if self.proxy.is_none() {
            return now.duration_since(self.first) >= ROUTE_WAIT;
        }
        let idle = if self.closed {
            Duration::from_secs(2)
        } else if udp {
            UDP_IDLE
        } else {
            Duration::from_secs(120)
        };
        now.duration_since(self.last) >= idle
    }
}

#[derive(Default)]
struct Ledger {
    routes: Routes,
    flows: HashMap<Key, Flow>,
    finished: Usage,
    up: u64,
    down: u64,
}

impl Ledger {
    fn observe(&mut self, packet: Packet<'_>, now: Instant, resolver: &Resolver) {
        let key = packet.key;
        // The system TCP stack can send a translated copy via the TUN peer.
        if matches!(key.remote.ip(), PEER4 | PEER6) {
            return;
        }
        let resolve = || resolver.lookup_tun(key.local, key.remote, key.udp);
        // A fresh SYN (not a retransmit) must never inherit the previous
        // connection's proxy decision, even between two GUI samples.
        if (packet.syn.is_some() || key.udp)
            && self.flows.get(&key).is_some_and(|flow| {
                if key.udp {
                    now.duration_since(flow.last) >= UDP_IDLE
                } else {
                    flow.closed || flow.syn != packet.syn || !flow.inspect
                }
            })
            && let Some(mut previous) = self.flows.remove(&key)
        {
            if previous.proxy.is_none() {
                // An undelivered decision for the old tuple is ambiguous.
                self.routes.take_tun(key.local, key.remote, key.udp);
            }
            previous.drain(&mut self.finished);
        }
        if self.flows.len() >= MAX_FLOWS && !self.flows.contains_key(&key) {
            return;
        }
        let flow = self.flows.entry(key).or_insert_with(|| Flow {
            app: resolve(),
            site: key.remote.ip().to_string(),
            proxy: None,
            syn: packet.syn,
            inspect: !key.udp,
            closed: false,
            first: now,
            last: now,
            lookup: now,
            up: 0,
            down: 0,
        });
        if now.duration_since(flow.lookup) >= Duration::from_secs(1)
            && (flow.app.name().is_none()
                || (key.udp && now.duration_since(flow.last) >= Duration::from_secs(2)))
        {
            flow.app = resolve();
            flow.lookup = now;
        }
        flow.last = now;
        flow.closed |= packet.closed;
        if packet.sent {
            if flow.inspect && !packet.prefix.is_empty() {
                flow.inspect = false;
                if let Some(name) = host::hostname(packet.prefix) {
                    flow.site = name;
                }
            }
            flow.up += packet.len;
        } else {
            flow.down += packet.len;
        }
    }

    fn sample(&mut self, now: Instant) -> super::Reading {
        let mut out = std::mem::take(&mut self.finished);
        self.flows.retain(|key, flow| {
            let decision = self.routes.take_tun(key.local, key.remote, key.udp);
            if flow.proxy.is_none() && flow.expired(now, key.udp) {
                return false;
            }
            if let Some(proxy) = decision {
                // A change of route can split a sample. Never publish a
                // batch that might contain bytes from a direct connection.
                if flow.proxy == Some(false) && proxy {
                    flow.drain(&mut out);
                }
                flow.proxy = Some(proxy);
            }
            // The packet socket can run ahead of DNS, sniffing and routing.
            // Keep only counters and labels while waiting, never packet data.
            if flow.proxy.is_some() {
                flow.drain(&mut out);
            }
            !flow.expired(now, key.udp)
        });
        for &(up, down) in out.apps.values() {
            self.up = self.up.saturating_add(up);
            self.down = self.down.saturating_add(down);
        }
        super::Reading {
            up: self.up,
            down: self.down,
            usage: out,
            local: Vec::new(),
        }
    }
}

#[derive(Default)]
struct State {
    ledger: Mutex<Ledger>,
    resolver: Resolver,
    stopped: AtomicBool,
}

#[derive(Clone, Default)]
struct Sink(Arc<State>);

impl Sink {
    fn new(routes: Routes) -> Self {
        Self(Arc::new(State {
            ledger: Mutex::new(Ledger {
                routes,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    fn running(&self) -> bool {
        !self.0.stopped.load(Ordering::Relaxed)
    }

    fn packet(&self, bytes: &[u8]) {
        if let Some(packet) = parse(bytes) {
            let mut ledger = self.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
            ledger.observe(packet, Instant::now(), &self.0.resolver);
        }
    }
}

pub(super) struct Meter {
    sink: Sink,
}

impl Meter {
    pub(super) fn start(name: &str, routes: Routes) -> Self {
        let sink = Sink::new(routes);
        // On restricted systems the tunnel can still work. Never fall back
        // to whole-adapter counters, which include direct traffic.
        let _ = platform::start(name, sink.clone());
        Self { sink }
    }

    pub(super) fn sample(&self) -> super::Reading {
        let mut ledger = self.sink.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
        ledger.sample(Instant::now())
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.sink.0.stopped.store(true, Ordering::Relaxed);
    }
}
