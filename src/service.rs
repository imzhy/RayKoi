//! Keep startup, process monitoring and shutdown off GPUI's event loop.
use crate::{
    Ports,
    monitor::{Managed, NodeKey, Snapshot, TrafficCounter},
    routing::Rules,
    watcher::Watcher,
};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(crate) const SAMPLE_PERIOD: Duration = Duration::from_secs(1);

// All modes keep the local HTTP/SOCKS listeners. Only one can take over
// applications' traffic automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyMode {
    Local,
    System,
    Tun,
}

pub enum Command {
    Start {
        link: String,
        node: Option<NodeKey>,
        mode: ProxyMode,
        rules: Rules,
    },
    Disconnect(u64),
    SystemProxy(bool),
    Stop,
    Quit,
}
pub enum Event {
    Running { pid: u32, mode: ProxyMode },
    SystemProxyFailed { pid: u32, error: String },
    Traffic(Snapshot, Instant),
    Stopped,
    Failed(String),
}

pub struct Service {
    requests: mpsc::Sender<Command>,
    worker: Option<thread::JoinHandle<ProxyMode>>,
}

#[derive(Default)]
struct Session {
    proxy: Option<Watcher>,
    engine: Option<Managed>,
}

impl Session {
    // Resolve any queued switch before taking the snapshot. The dashboard may
    // still show a requested mode whose authorization or startup failed.
    fn shutdown(&mut self) -> ProxyMode {
        let mode = if self.engine.is_none() || self.check().is_err() {
            ProxyMode::Local
        } else if self.engine.as_ref().is_some_and(Managed::is_tunnel) {
            ProxyMode::Tun
        } else if self.proxy.is_some() {
            ProxyMode::System
        } else {
            ProxyMode::Local
        };
        if let Err(error) = self.stop() {
            eprintln!("RayKoi: {error:#}");
        }
        mode
    }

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
        let mode = match command {
            Command::Start {
                link,
                node,
                mode,
                rules,
            } => {
                // Restore the desktop settings before stopping the local core
                // and waiting for elevation. A failed restore must abort TUN.
                if mode == ProxyMode::Tun {
                    let restored = if self.proxy.is_some() {
                        self.set_system_proxy(ports, false)
                    } else {
                        // A previous restore may have left a recovery record.
                        crate::watcher::recover()
                    };
                    if let Err(error) = restored {
                        if let Some(engine) = &self.engine {
                            return Ok(Event::SystemProxyFailed {
                                pid: engine.pid(),
                                error: error.to_string(),
                            });
                        }
                        return Err(error);
                    }
                }
                // Dropping a tunnel waits for its routes and sockets to be
                // released before installing a new system proxy.
                self.engine = None;
                self.engine = Some(Managed::start(
                    ports,
                    node,
                    &link,
                    &rules,
                    mode == ProxyMode::Tun,
                )?);
                mode
            }
            Command::Disconnect(_) => unreachable!(),
            Command::SystemProxy(enabled) => {
                anyhow::ensure!(
                    !self.engine.as_ref().is_some_and(Managed::is_tunnel),
                    "TUN 已开启"
                );
                if enabled {
                    ProxyMode::System
                } else {
                    ProxyMode::Local
                }
            }
            Command::Stop | Command::Quit => {
                self.stop()?;
                return Ok(Event::Stopped);
            }
        };
        let Some(pid) = self.engine.as_ref().map(Managed::pid) else {
            return Ok(Event::Stopped);
        };
        // A desktop settings error must not tear down the local listeners.
        if let Err(error) = self.set_system_proxy(ports, mode == ProxyMode::System) {
            return Ok(Event::SystemProxyFailed {
                pid,
                error: error.to_string(),
            });
        }
        Ok(Event::Running { pid, mode })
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
                TrafficCounter::prune_expired();
                let mut session = Session::default();
                let mut next_sample = None;
                loop {
                    // No timers or polling while the proxy is idle.
                    let command = if session.engine.is_some() {
                        // Keep the same deadline across commands and time spent reading counters.
                        let deadline =
                            *next_sample.get_or_insert_with(|| Instant::now() + SAMPLE_PERIOD);
                        match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
                            Ok(command) => command,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                let sampled_at = Instant::now();
                                next_sample = Some(sampled_at + SAMPLE_PERIOD);
                                if let Err(e) = session.check() {
                                    let _ = events.try_send(session.failed(e));
                                } else if let Some(data) =
                                    session.engine.as_mut().map(Managed::snapshot)
                                    && events.len() < 2
                                {
                                    let _ = events.try_send(Event::Traffic(data, sampled_at));
                                }
                                continue;
                            }
                        }
                    } else {
                        next_sample = None;
                        match inbox.recv() {
                            Ok(command) => command,
                            Err(_) => break,
                        }
                    };
                    if matches!(command, Command::Quit) {
                        break;
                    }
                    if matches!(command, Command::Start { .. }) {
                        next_sample = None;
                    }
                    if let Command::Disconnect(id) = command {
                        if let Some(engine) = session.engine.as_mut() {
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
                session.shutdown()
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

    pub fn shutdown(&mut self) -> Option<ProxyMode> {
        let worker = self.worker.take()?;
        self.send(Command::Quit);
        worker.join().ok()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Core;
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    fn shutdown_returns_the_final_worker_mode_only_once() {
        assert_eq!(Session::default().shutdown(), ProxyMode::Local);
        for mode in [ProxyMode::Local, ProxyMode::System, ProxyMode::Tun] {
            let (requests, inbox) = mpsc::channel();
            let mut service = Service {
                requests,
                worker: Some(thread::spawn(move || {
                    assert!(matches!(inbox.recv(), Ok(Command::Quit)));
                    mode
                })),
            };
            assert_eq!(service.shutdown(), Some(mode));
            assert_eq!(service.shutdown(), None);
        }
    }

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
                node: None,
                mode: ProxyMode::Local,
                rules,
            };
            let Event::Running { pid, mode } = session.apply(ports, command)? else {
                panic!("the selected core did not start");
            };
            assert_eq!(mode, ProxyMode::Local);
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
