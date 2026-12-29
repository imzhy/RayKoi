//! Keep startup, process monitoring and shutdown off GPUI's event loop.
use crate::{
    Ports,
    monitor::{Managed, Snapshot, TrafficCounter},
    routing::Rules,
    tun,
    watcher::Watcher,
};
use std::{sync::mpsc, thread, time::Duration};

pub enum Command {
    Start {
        link: String,
        auto: bool,
        tun: bool,
        rules: Rules,
    },
    Disconnect(u64),
    AutoProxy(bool),
    Stop,
    Quit,
}
pub enum Event {
    Running(u32),
    Traffic(Snapshot),
    Stopped,
    Failed(String),
}

pub struct Service {
    requests: mpsc::Sender<Command>,
    worker: Option<thread::JoinHandle<()>>,
}

enum Backend {
    Local(Managed),
    Tunnel(tun::Session, TrafficCounter),
}
impl Backend {
    fn pid(&self) -> u32 {
        match self {
            Self::Local(m) => m.pid(),
            Self::Tunnel(session, _) => session.pid(),
        }
    }
    fn snapshot(&mut self) -> Option<Snapshot> {
        match self {
            Self::Local(m) => Some(m.snapshot()),
            Self::Tunnel(session, meter) => {
                session.totals().map(|(up, down)| meter.snapshot(up, down))
            }
        }
    }
    fn poll(&mut self) -> anyhow::Result<()> {
        match self {
            Self::Local(m) => m.poll(),
            Self::Tunnel(session, _) => session.poll(),
        }
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        if let Self::Tunnel(session, meter) = self {
            if let Some((up, down)) = session.totals() {
                meter.snapshot(up, down);
            }
            session.stop();
        }
    }
}
#[derive(Default)]
struct Session {
    proxy: Option<Watcher>,
    engine: Option<Backend>,
}

impl Session {
    fn stop(&mut self) -> Result<(), anyhow::Error> {
        let result = self
            .proxy
            .take()
            .map(|mut guard| guard.restore())
            .transpose();
        self.engine = None;
        result.map(|_| ())
    }
    fn check(&mut self) -> anyhow::Result<()> {
        if let Some(guard) = &mut self.proxy {
            guard.check()?;
        }
        if let Some(child) = &mut self.engine {
            child.poll()?;
        }
        Ok(())
    }
    fn apply(&mut self, ports: Ports, command: Command) -> anyhow::Result<Event> {
        let enabled = match command {
            Command::Start {
                link,
                auto,
                tun,
                rules,
            } => {
                // Switching nodes reuses the existing system proxy snapshot.
                self.engine = None;
                self.engine = Some(if tun {
                    anyhow::ensure!(!auto && self.proxy.is_none(), "请先关闭系统代理");
                    Backend::Tunnel(
                        tun::Session::start(&link, ports, &rules)?,
                        TrafficCounter::new(),
                    )
                } else {
                    Backend::Local(Managed::start(ports, |p| rules.start(p, &link))?)
                });
                auto
            }
            Command::Disconnect(_) => unreachable!(),
            Command::AutoProxy(auto) => {
                anyhow::ensure!(
                    !matches!(self.engine, Some(Backend::Tunnel(..))),
                    "TUN 已开启"
                );
                auto
            }
            Command::Stop | Command::Quit => {
                self.stop()?;
                return Ok(Event::Stopped);
            }
        };
        let Some(engine) = &self.engine else {
            return Ok(Event::Stopped);
        };
        if enabled && self.proxy.is_none() {
            self.proxy = Some(Watcher::start(ports)?);
        } else if !enabled && let Some(mut guard) = self.proxy.take() {
            guard.restore()?;
        }
        Ok(Event::Running(engine.pid()))
    }
    fn failed(&mut self, err: anyhow::Error) -> Event {
        Event::Failed(self.stop().err().unwrap_or(err).to_string())
    }
}

impl Service {
    pub fn new(ports: Ports) -> std::io::Result<(Self, async_channel::Receiver<Event>)> {
        let (requests, inbox) = mpsc::channel();
        let (events, receiver) = async_channel::unbounded();
        let worker = thread::Builder::new()
            .name("xray-supervisor".into())
            .spawn(move || {
                let mut session = Session::default();
                loop {
                    // No timers or polling while the proxy is idle.
                    let command = if session.engine.is_some() {
                        match inbox.recv_timeout(Duration::from_millis(950)) {
                            Ok(command) => command,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if let Err(e) = session.check() {
                                    let _ = events.try_send(session.failed(e));
                                } else if events.len() < 2
                                    && let Some(data) =
                                        session.engine.as_mut().and_then(Backend::snapshot)
                                {
                                    let _ = events.try_send(Event::Traffic(data));
                                }
                                continue;
                            }
                        }
                    } else {
                        match inbox.recv() {
                            Ok(command) => command,
                            Err(_) => break,
                        }
                    };
                    if matches!(command, Command::Quit) {
                        break;
                    }
                    if let Command::Disconnect(id) = command {
                        if let Some(Backend::Local(engine)) = session.engine.as_mut() {
                            engine.disconnect(id);
                        }
                        continue;
                    }
                    let event = session
                        .apply(ports, command)
                        .unwrap_or_else(|e| session.failed(e));
                    if events.try_send(event).is_err() {
                        break;
                    }
                }
                let _ = session.stop();
            })?;
        Ok((
            Self {
                requests,
                worker: Some(worker),
            },
            receiver,
        ))
    }

    pub fn send(&self, command: Command) -> bool {
        self.requests.send(command).is_ok()
    }

    pub fn shutdown(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.send(Command::Quit);
            let _ = worker.join();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.shutdown();
    }
}
