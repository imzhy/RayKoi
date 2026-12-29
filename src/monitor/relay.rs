//! One I/O thread for both loopback listeners. Each TCP socket pair (and any
//! associated UDP sockets) lives inside a cancellable, bounded task.
mod socks;
#[cfg(test)]
mod tests;

use super::Connection;
use crate::Ports;
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, TcpListener as Listener},
    sync::{
        Arc, Mutex, MutexGuard,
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
            let socket = Listener::bind((Ipv4Addr::LOCALHOST, port))
                .with_context(|| format!("无法监听 127.0.0.1:{port}，端口可能已被占用"))?;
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

struct Record {
    protocol: &'static str,
    port: u16,
    start: Instant,
    counts: Arc<Counts>,
    // Removing the record drops this sender, immediately waking the task.
    _cancel: oneshot::Sender<()>,
}

#[derive(Default)]
struct Shared {
    online: Mutex<BTreeMap<u64, Record>>,
    totals: Counts,
}

impl Shared {
    fn online(&self) -> MutexGuard<'_, BTreeMap<u64, Record>> {
        self.online.lock().unwrap_or_else(|err| err.into_inner())
    }
}

pub(super) struct Relay {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl Relay {
    pub(super) fn start(front: Listeners, private: Ports) -> Result<Self> {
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
        let shared = Arc::new(Shared::default());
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

    pub(super) fn totals(&self) -> (u64, u64) {
        let total = &self.shared.totals;
        (total.up.load(Relaxed), total.down.load(Relaxed))
    }

    pub(super) fn connections(&self) -> Vec<Connection> {
        self.shared
            .online()
            .iter()
            .rev()
            .map(|(&id, r)| Connection {
                id,
                protocol: r.protocol,
                port: r.port,
                up: r.counts.up.load(Relaxed),
                down: r.counts.down.load(Relaxed),
                seconds: r.start.elapsed().as_secs(),
            })
            .collect()
    }

    pub(super) fn disconnect(&self, id: u64) {
        let mut online = self.shared.online();
        if id == 0 {
            online.clear();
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
    counts: Arc<Counts>,
    id: u64,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.shared.online().remove(&self.id);
    }
}

impl Flow {
    fn upload(&self, n: usize) {
        self.counts.up.fetch_add(n as u64, Relaxed);
        self.shared.totals.up.fetch_add(n as u64, Relaxed);
    }

    fn download(&self, n: usize) {
        self.counts.down.fetch_add(n as u64, Relaxed);
        self.shared.totals.down.fetch_add(n as u64, Relaxed);
    }

    async fn run(&self, mut client: TcpStream, port: u16, socks: bool) -> io::Result<()> {
        let mut server = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        client.set_nodelay(true)?;
        server.set_nodelay(true)?;

        if socks {
            let negotiation = socks::negotiate(&mut client, &mut server, self);
            if let Some(association) =
                tokio::time::timeout(Duration::from_secs(20), negotiation).await??
            {
                return association.run(client, server, self).await;
            }
        }
        let (cr, cw) = client.split();
        let (sr, sw) = server.split();
        tokio::try_join!(
            copy(cr, sw, |n| self.upload(n)),
            copy(sr, cw, |n| self.download(n))
        )?;
        Ok(())
    }
}

async fn copy(
    mut from: impl AsyncReadExt + Unpin,
    mut to: impl AsyncWriteExt + Unpin,
    count: impl Fn(usize),
) -> io::Result<()> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            return to.shutdown().await;
        }
        to.write_all(&buf[..n]).await?;
        count(n);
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
        let counts = Arc::new(Counts::default());
        shared.online().insert(
            id,
            Record {
                protocol: if socks { "SOCKS5" } else { "HTTP" },
                port: peer.port(),
                start: Instant::now(),
                counts: counts.clone(),
                _cancel: cancel,
            },
        );
        let flow = Flow {
            shared: shared.clone(),
            counts,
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
