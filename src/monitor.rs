//! Desktop traffic metering. Only daily byte totals, grouped by executable
//! name and destination host, are persisted. Live connections stay in memory.
pub(crate) mod application;
mod history;
mod relay;
pub(crate) mod routes;

use crate::{Ports, engine::Engine, routing::Rules, tun};
use anyhow::{Result, ensure};
pub use history::{NodeKey, TrafficCounter, month_start};
pub(crate) use relay::http_host;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, TcpListener},
    sync::Arc,
};
use time::OffsetDateTime;

pub fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub apps: HashMap<String, (u64, u64)>,
    pub sites: HashMap<String, (u64, u64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Day {
    pub date: String,
    pub up: u64,
    pub down: u64,
    pub usage: Arc<Usage>,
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
    pub node: Option<NodeKey>,
    pub up: u64,
    pub down: u64,
    pub tx: u64,
    pub rx: u64,
    pub connections: Vec<Connection>,
    pub history: Vec<Day>,
    pub history_error: bool,
}

impl Snapshot {
    pub fn load(node: Option<NodeKey>) -> Self {
        TrafficCounter::load(node)
    }
}

enum Backend {
    Local(Engine),
    Tunnel(tun::Session),
}

/// Keep both public listeners on the desktop even when the core runs in the
/// TUN helper. Explicit HTTP/SOCKS requests bypass the virtual interface.
/// CLI clients and latency probes start a normal Engine without accounting.
pub struct Managed {
    relay: relay::Relay,
    counter: TrafficCounter,
    engine: Backend,
}

impl Managed {
    pub fn start(
        ports: Ports,
        node: Option<NodeKey>,
        link: &str,
        rules: &Rules,
        tunnel: bool,
    ) -> Result<Self> {
        ensure!(
            ports.http > 0 && ports.socks > 0 && ports.http != ports.socks,
            "SOCKS5 和 HTTP 需要使用不同的有效端口"
        );
        ensure!(
            !tunnel || (ports.socks >= 1024 && ports.http >= 1024),
            "TUN 需要两个不同的非特权端口（1024–65535）"
        );
        let front = relay::Listeners::bind(ports)?;
        // Carry both reservations through spawn. Only the elevated TUN
        // process has to bind them again on the other side of the pipe.
        let socks = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let http = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let private = Ports {
            socks: socks.local_addr()?.port(),
            http: http.local_addr()?.port(),
        };
        let routes = routes::Routes::default();
        let engine = if tunnel {
            Backend::Tunnel(tun::Session::start(link, [socks, http], rules)?)
        } else {
            Backend::Local(rules.start([socks, http], link, routes.clone())?)
        };
        let relay = relay::Relay::start(front, private, routes)?;
        Ok(Self {
            relay,
            counter: TrafficCounter::new(node),
            engine,
        })
    }

    pub fn pid(&self) -> u32 {
        match &self.engine {
            Backend::Local(engine) => engine.pid(),
            Backend::Tunnel(session) => session.pid(),
        }
    }

    pub fn is_tunnel(&self) -> bool {
        matches!(self.engine, Backend::Tunnel(_))
    }

    pub fn poll(&mut self) -> Result<()> {
        match &mut self.engine {
            Backend::Local(engine) => engine.poll()?,
            Backend::Tunnel(session) => session.poll()?,
        }
        ensure!(self.relay.running(), "本地代理监听器意外停止");
        Ok(())
    }

    pub fn disconnect(&mut self, id: u64) {
        self.relay.disconnect(id);
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let mut sample = if let Backend::Tunnel(session) = &self.engine
            && let Some(reading) = session.sample()
        {
            self.relay.apply_routes(reading.local);
            self.counter.tunnel(
                reading.up,
                reading.down,
                reading.usage,
                self.relay.take_usage(),
            )
        } else {
            self.counter.record(self.relay.take_usage())
        };
        sample.connections = self.relay.connections();
        sample
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.relay.stop();
        self.snapshot();
    }
}
