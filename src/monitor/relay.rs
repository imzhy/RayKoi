//! One I/O thread for both loopback listeners. Each TCP socket pair (and any
//! associated UDP sockets) lives inside a cancellable, bounded task.
mod socks;
mod target;
pub(crate) use target::http as http_host;
#[cfg(test)]
mod tests;

use super::{
    Connection, Usage,
    application::{Application, Resolver},
    routes::{Decision, Local, Routes},
};
use crate::Ports;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    net::{Ipv4Addr, TcpListener as Listener},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};

const MAX_CONNECTIONS: usize = 2048;
// IDs are unique across engine switches, so a stale UI action can't close a
// different connection after a reconnect.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(super) struct Listeners {
    socks: Listener,
    http: Listener,
}

impl Listeners {
    pub(super) fn bind(ports: Ports) -> Result<Self> {
        let listen = |port: u16| -> Result<Listener> {
            let bind = || Listener::bind((Ipv4Addr::LOCALHOST, port));
            // On Linux a concurrent core launch may still hold the previous
            // listener between fork and exec when switching nodes. Give only
            // that transient address conflict a short, bounded grace period.
            #[cfg(target_os = "linux")]
            let bind = || {
                let mut socket = bind();
                for _ in 0..10 {
                    if !matches!(&socket, Err(e) if e.kind() == io::ErrorKind::AddrInUse) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                    socket = bind();
                }
                socket
            };
            let socket =
                bind().with_context(|| format!("无法监听 127.0.0.1:{port}，端口可能已被占用"))?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        };
        Ok(Self {
            socks: listen(ports.socks)?,
            http: listen(ports.http)?,
        })
    }
}

#[derive(Default)]
struct Counts {
    up: AtomicU64,
    down: AtomicU64,
}

#[derive(Default)]
struct Meter {
    route: Decision,
    closed: OnceLock<Instant>,
    app: Application,
    site: OnceLock<String>,
    totals: Counts,
    // The copy loops never wait for the sampler. UDP may multiplex different
    // destinations, so only that case needs a per-association map.
    stream: Counts,
    datagrams: OnceLock<Mutex<HashMap<String, (u64, u64)>>>,
}

impl Meter {
    fn drain(&self, usage: &mut Usage) {
        let app = self.app.name().unwrap_or_default();
        let up = self.stream.up.swap(0, Relaxed);
        let down = self.stream.down.swap(0, Relaxed);
        if up != 0 || down != 0 {
            let site = self.site.get().map_or("", String::as_str);
            usage.record(app, site, up, down);
        }
        if let Some(datagrams) = self.datagrams.get() {
            let mut packets = datagrams.lock().unwrap_or_else(|err| err.into_inner());
            for (site, (up, down)) in packets.drain() {
                usage.record(app, &site, up, down);
            }
        }
    }
}

#[derive(Default)]
struct Ledger {
    // Retain closed streams until the sample so short-lived requests count
    // even after removal from the active list, and app lookups can finish.
    meters: Vec<Arc<Meter>>,
    usage: Usage,
}

impl Ledger {
    fn collect(&mut self) {
        let mut waiting = 0;
        self.meters.retain_mut(|meter| {
            // Once exclusive, neither the task nor its online record can
            // publish another byte. Check this before draining the last delta.
            let live = Arc::get_mut(meter).is_none();
            match meter.route.proxy() {
                Some(true) => {
                    meter.drain(&mut self.usage);
                    live
                }
                Some(false) => false,
                None if live => true,
                // A short request may finish before the route reader runs.
                // Bound both retention and count under repeated failed requests.
                None => {
                    waiting += 1;
                    waiting <= MAX_CONNECTIONS
                        && meter.closed.get_or_init(Instant::now).elapsed() < Duration::from_secs(2)
                }
            }
        });
    }
}

struct Record {
    protocol: &'static str,
    port: u16,
    start: Instant,
    meter: Arc<Meter>,
    // Removing the record drops this sender, immediately waking the task.
    _cancel: oneshot::Sender<()>,
}

#[derive(Default)]
struct Shared {
    routes: Routes,
    online: Mutex<BTreeMap<u64, Record>>,
    ledger: Mutex<Ledger>,
    applications: Resolver,
}

impl Shared {
    fn online(&self) -> MutexGuard<'_, BTreeMap<u64, Record>> {
        self.online.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(|err| err.into_inner())
    }
}

pub(super) struct Relay {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl Relay {
    pub(super) fn start(front: Listeners, private: Ports, routes: Routes) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let (socks, http) = {
            let _guard = rt.enter();
            (
                TcpListener::from_std(front.socks)?,
                TcpListener::from_std(front.http)?,
            )
        };
        let shared = Arc::new(Shared {
            routes,
            ..Default::default()
        });
        let state = shared.clone();
        let (stop, stopped) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("raykoi-io".into())
            .spawn(move || {
                rt.block_on(async {
                    tokio::select! {
                        _ = stopped => (),
                        _ = accept(&state, socks, private.socks, true) => (),
                        _ = accept(&state, http, private.http, false) => (),
                    }
                });
                // Dropping the runtime cancels any remaining tasks, including
                // half-closed connections waiting for the remote side to finish.
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
            stop: Some(stop),
        })
    }

    pub(super) fn running(&self) -> bool {
        self.worker.as_ref().is_some_and(|h| !h.is_finished())
    }

    pub(super) fn stop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    pub(super) fn apply_routes(&self, decisions: Vec<(Local, bool)>) {
        for (key, proxy) in decisions {
            self.shared.routes.set_local(key, proxy);
        }
    }

    pub(super) fn take_usage(&self) -> Usage {
        let mut ledger = self.shared.ledger();
        ledger.collect();
        std::mem::take(&mut ledger.usage)
    }

    pub(super) fn connections(&self) -> Vec<Connection> {
        self.shared
            .online()
            .iter()
            .rev()
            .filter(|(_, r)| r.meter.route.proxy() == Some(true))
            .map(|(&id, r)| Connection {
                id,
                protocol: r.protocol,
                port: r.port,
                up: r.meter.totals.up.load(Relaxed),
                down: r.meter.totals.down.load(Relaxed),
                seconds: r.start.elapsed().as_secs(),
            })
            .collect()
    }

    pub(super) fn disconnect(&self, id: u64) {
        let mut online = self.shared.online();
        if id == 0 {
            online.retain(|_, r| r.meter.route.proxy() != Some(true));
        } else {
            online.remove(&id);
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Flow {
    shared: Arc<Shared>,
    meter: Arc<Meter>,
    id: u64,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.shared.online().remove(&self.id);
    }
}

impl Flow {
    fn upload(&self, n: usize) {
        self.meter.stream.up.fetch_add(n as u64, Relaxed);
        self.meter.totals.up.fetch_add(n as u64, Relaxed);
    }

    fn download(&self, n: usize) {
        self.meter.stream.down.fetch_add(n as u64, Relaxed);
        self.meter.totals.down.fetch_add(n as u64, Relaxed);
    }

    fn datagram(&self, bytes: &[u8], upload: bool) {
        let site = target::datagram(bytes).unwrap_or_default();
        self.meter.site.get_or_init(|| site.clone());
        let packets = self.meter.datagrams.get_or_init(Default::default);
        let mut packets = packets.lock().unwrap_or_else(|err| err.into_inner());
        // Bound distinct names until the next drain, retaining all bytes.
        let key = if packets.len() >= 128 && !packets.contains_key(&site) {
            String::new()
        } else {
            site
        };
        let n = bytes.len() as u64;
        let counts = packets.entry(key).or_default();
        if upload {
            counts.0 += n;
            self.meter.totals.up.fetch_add(n, Relaxed);
        } else {
            counts.1 += n;
            self.meter.totals.down.fetch_add(n, Relaxed);
        }
    }

    async fn run(&self, mut client: TcpStream, port: u16, socks: bool) -> io::Result<()> {
        let mut server = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let source = server.local_addr()?.port();
        self.shared.routes.register(
            if socks {
                Local::Socks(source)
            } else {
                Local::Http(source)
            },
            &self.meter.route,
        );
        client.set_nodelay(true)?;
        server.set_nodelay(true)?;

        let mut probe = target::Probe::default();
        if socks {
            let negotiation = socks::negotiate(&mut client, &mut server, self, &mut probe);
            if let Some(association) =
                tokio::time::timeout(Duration::from_secs(20), negotiation).await??
            {
                return association.run(client, server, self).await;
            }
        } else {
            probe = target::Probe::Http(Vec::new());
        }
        let (cr, cw) = client.split();
        let (sr, sw) = server.split();
        tokio::try_join!(
            copy(cr, sw, |bytes| {
                if let Some(site) = probe.inspect(bytes) {
                    let _ = self.meter.site.set(site);
                }
                self.upload(bytes.len());
            }),
            copy(sr, cw, |bytes| self.download(bytes.len()))
        )?;
        Ok(())
    }
}

async fn copy(
    mut from: impl AsyncReadExt + Unpin,
    mut to: impl AsyncWriteExt + Unpin,
    mut count: impl FnMut(&[u8]),
) -> io::Result<()> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            return to.shutdown().await;
        }
        // Count each completed write even if a peer cancels midway through the buffer.
        let mut pending = &buf[..n];
        while !pending.is_empty() {
            let written = to.write(pending).await?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            count(&pending[..written]);
            pending = &pending[written..];
        }
    }
}

async fn accept(shared: &Arc<Shared>, front: TcpListener, port: u16, socks: bool) {
    loop {
        let (client, peer) = match front.accept().await {
            Ok(pair) => pair,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(_) => return,
        };
        if !peer.ip().is_loopback() || shared.online().len() >= MAX_CONNECTIONS {
            continue;
        }
        let (cancel, cancelled) = oneshot::channel();
        let id = NEXT_ID.fetch_add(1, Relaxed);
        let meter = Arc::new(Meter {
            app: shared.applications.lookup(peer, client.local_addr().ok()),
            ..Default::default()
        });
        {
            let mut ledger = shared.ledger();
            if ledger.meters.len() >= 3 * MAX_CONNECTIONS {
                ledger.collect();
            }
            ledger.meters.push(meter.clone());
        }
        shared.online().insert(
            id,
            Record {
                protocol: if socks { "SOCKS5" } else { "HTTP" },
                port: peer.port(),
                start: Instant::now(),
                meter: meter.clone(),
                _cancel: cancel,
            },
        );
        let flow = Flow {
            shared: shared.clone(),
            meter,
            id,
        };
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = cancelled => (),
                _ = flow.run(client, port, socks) => (),
            }
        });
    }
}
