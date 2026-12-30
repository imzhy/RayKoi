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
        system_proxy: bool,
        tun: bool,
        rules: Rules,
    },
    Disconnect(u64),
    SystemProxy(bool),
    Stop,
    Quit,
}
pub enum Event {
    Running { pid: u32, system_proxy: bool },
    SystemProxyFailed { pid: u32, error: String },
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
                system_proxy,
                tun,
                rules,
            } => {
                // Switching nodes reuses the existing system proxy snapshot.
                self.engine = None;
                self.engine = Some(if tun {
                    anyhow::ensure!(!system_proxy && self.proxy.is_none(), "请先关闭系统代理");
                    Backend::Tunnel(
                        tun::Session::start(&link, ports, &rules)?,
                        TrafficCounter::new(),
                    )
                } else {
                    Backend::Local(Managed::start(ports, |p| rules.start(p, &link))?)
                });
                system_proxy
            }
            Command::Disconnect(_) => unreachable!(),
            Command::SystemProxy(enabled) => {
                anyhow::ensure!(
                    !matches!(self.engine, Some(Backend::Tunnel(..))),
                    "TUN 已开启"
                );
                enabled
            }
            Command::Stop | Command::Quit => {
                self.stop()?;
                return Ok(Event::Stopped);
            }
        };
        let Some(pid) = self.engine.as_ref().map(Backend::pid) else {
            return Ok(Event::Stopped);
        };
        // A desktop settings error must not tear down the local listeners.
        if let Err(error) = self.set_system_proxy(ports, enabled) {
            return Ok(Event::SystemProxyFailed {
                pid,
                error: error.to_string(),
            });
        }
        Ok(Event::Running {
            pid,
            system_proxy: self.proxy.is_some(),
        })
    }
    fn set_system_proxy(&mut self, ports: Ports, enabled: bool) -> anyhow::Result<()> {
        if enabled && self.proxy.is_none() {
            self.proxy = Some(Watcher::start(ports)?);
        } else if !enabled && let Some(mut guard) = self.proxy.take() {
            guard.restore()?;
        }
        Ok(())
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
            .name("core-supervisor".into())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Core;
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    #[ignore = "requires the bundled cores via XRAY_PATH and SING_BOX_PATH"]
    fn switching_cores_reuses_desktop_ports() -> anyhow::Result<()> {
        let reserve = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0));
        let (one, two) = (reserve()?, reserve()?);
        let ports = Ports {
            socks: one.local_addr()?.port(),
            http: two.local_addr()?.port(),
        };
        drop((one, two));
        let mut session = Session::default();
        let mut previous = None;
        for (link, expected) in [
            (
                "vless://00112233-4455-4677-8899-aabbccddeeff@127.0.0.1:443?security=tls",
                Core::Xray,
            ),
            (
                "tuic://00112233-4455-4677-8899-aabbccddeeff:test@127.0.0.1:443?sni=test.invalid",
                Core::SingBox,
            ),
            ("hy2://test@127.0.0.1:443?sni=test.invalid", Core::Xray),
        ] {
            let rules = Rules::default();
            assert_eq!(Core::from_config(&rules.config(ports, link)?), expected);
            let command = Command::Start {
                link: link.into(),
                system_proxy: false,
                tun: false,
                rules,
            };
            let Event::Running { pid, system_proxy } = session.apply(ports, command)? else {
                panic!("the selected core did not start");
            };
            assert!(!system_proxy);
            assert_ne!(Some(pid), previous);
            previous = Some(pid);
            session.check()?;
        }
        session.stop()?;
        for port in [ports.socks, ports.http] {
            TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        }
        Ok(())
    }
}
