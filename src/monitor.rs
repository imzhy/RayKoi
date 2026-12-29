//! Per-session metering for the desktop proxy. The Xray control API is never
//! exposed. Only local source ports and byte counts are held in memory.
mod history;
mod relay;

use crate::{Ports, engine::Engine};
use anyhow::{Result, ensure};
pub use history::TrafficCounter;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, TcpListener};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Day {
    pub date: String,
    pub up: u64,
    pub down: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Connection {
    pub id: u64,
    pub protocol: &'static str,
    pub port: u16,
    pub up: u64,
    pub down: u64,
    pub seconds: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub up: u64,
    pub down: u64,
    pub tx: u64,
    pub rx: u64,
    pub connections: Vec<Connection>,
    pub history: Vec<Day>,
    pub history_error: bool,
}

impl Snapshot {
    pub fn load() -> Self {
        TrafficCounter::new().snapshot(0, 0)
    }
}

/// A desktop engine and its two loopback listeners have one owner and lifetime.
/// CLI clients and latency probes start a normal Engine without accounting.
pub struct Managed {
    relay: relay::Relay,
    counter: TrafficCounter,
    engine: Engine,
}

impl Managed {
    pub fn start(ports: Ports, launch: impl FnOnce(Ports) -> Result<Engine>) -> Result<Self> {
        ensure!(
            ports.http > 0 && ports.socks > 0 && ports.http != ports.socks,
            "SOCKS5 和 HTTP 需要使用不同的有效端口"
        );
        let front = relay::Listeners::bind(ports)?;
        // Reserve both private ports concurrently before handing them to Engine.
        // Engine checks and reserves them again immediately before starting Xray.
        let socks = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let http = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let private = Ports {
            socks: socks.local_addr()?.port(),
            http: http.local_addr()?.port(),
        };
        drop((socks, http));
        let engine = launch(private)?;
        let relay = relay::Relay::start(front, private)?;
        Ok(Self {
            relay,
            counter: TrafficCounter::new(),
            engine,
        })
    }

    pub fn pid(&self) -> u32 {
        self.engine.pid()
    }

    pub fn poll(&mut self) -> Result<()> {
        self.engine.poll()?;
        ensure!(self.relay.running(), "本地代理监听器意外停止");
        Ok(())
    }

    pub fn disconnect(&mut self, id: u64) {
        self.relay.disconnect(id);
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let (up, down) = self.relay.totals();
        let mut sample = self.counter.snapshot(up, down);
        sample.connections = self.relay.connections();
        sample
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.relay.stop();
        let (up, down) = self.relay.totals();
        self.counter.snapshot(up, down);
    }
}
