//! Measurements use an isolated core with no application routing rules.
use crate::{
    engine::{Core, Engine},
    http_client, node,
};
use anyhow::{Result, ensure};
use std::{
    net::{Ipv4Addr, TcpListener},
    sync::Mutex,
    time::Instant,
};

pub const DOWNLOAD_BYTES: usize = 3_000_000;
const MAX_BYTES: usize = 3_100_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Latency,
    Download,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Reading {
    #[default]
    Untested,
    Failed,
    Value(u64),
}

impl Reading {
    pub fn value(self) -> Option<u64> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Score {
    pub latency: Reading,
    pub speed: Reading,
}

impl Score {
    pub fn record(&mut self, kind: Kind, result: Option<u64>) {
        let reading = result.map_or(Reading::Failed, Reading::Value);
        match kind {
            Kind::Latency => self.latency = reading,
            Kind::Download => self.speed = reading,
        }
    }
}

// The listener must be released before the child binds it. Keep its number
// reserved among probe workers until the child is ready, even if startup fails.
static STARTING_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

struct StartingPort(u16);

impl StartingPort {
    fn reserve() -> Result<(Self, TcpListener)> {
        let mut ports = STARTING_PORTS.lock().unwrap_or_else(|err| err.into_inner());
        for _ in 0..16 {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let port = socket.local_addr()?.port();
            if !ports.contains(&port) {
                ports.push(port);
                return Ok((Self(port), socket));
            }
        }
        anyhow::bail!("无法为测速分配空闲端口")
    }
}

impl Drop for StartingPort {
    fn drop(&mut self) {
        let mut ports = STARTING_PORTS.lock().unwrap_or_else(|err| err.into_inner());
        ports.retain(|port| *port != self.0);
    }
}

/// Both measurements for a node share one isolated core.
pub struct Session {
    engine: Engine,
    port: u16,
}

impl Session {
    pub fn open(link: &str) -> Result<Self> {
        let node = node::parse(link)?;
        Self::start(&node, &Core::for_node(&node).resolve()?)
    }

    fn start(node: &node::Node, binary: &std::path::Path) -> Result<Self> {
        let (socks, a) = StartingPort::reserve()?;
        let (http, b) = StartingPort::reserve()?;
        let config = node::config(node, socks.0, http.0);
        let engine = Engine::start_reserved(binary, &config, [a, b])?;
        Ok(Self {
            engine,
            port: http.0,
        })
    }

    pub fn check(
        &mut self,
        kind: Kind,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<u64> {
        let target = match kind {
            Kind::Latency => "https://www.gstatic.com/generate_204",
            Kind::Download => "https://speed.cloudflare.com/__down?bytes=3000000",
        };
        self.request(kind, target, cancel)
    }

    fn request(
        &mut self,
        kind: Kind,
        target: &str,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<u64> {
        let result = http_client::run(async {
            tokio::select! {
                _ = cancel.changed() => anyhow::bail!("已取消测速"),
                result = measure(self.port, kind, target) => result,
            }
        });
        self.engine.poll()?;
        result
    }
}

async fn measure(port: u16, kind: Kind, target: &str) -> Result<u64> {
    // An explicit proxy bypasses all environment proxy and NO_PROXY settings.
    // Count the actual response bytes without negotiating compression.
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
        .map_err(http_client::request_error)?;
    let timeout = if kind == Kind::Download { 20 } else { 9 };
    let client = http_client::client(6, timeout, |builder| builder.proxy(proxy.clone()).no_gzip())?;
    let started = Instant::now();
    let mut response = client
        .get(target)
        .send()
        .await
        .map_err(http_client::request_error)?;
    let latency = started.elapsed();
    ensure!(response.status().is_success(), "连接失败");
    ensure!(
        response.content_length().unwrap_or(0) <= MAX_BYTES as u64,
        "测速响应过大"
    );
    let mut size = 0;
    while let Some(chunk) = response.chunk().await.map_err(http_client::request_error)? {
        ensure!(chunk.len() <= MAX_BYTES - size, "测速响应过大");
        size += chunk.len();
    }
    if kind == Kind::Download {
        let elapsed = started.elapsed();
        ensure!(size == DOWNLOAD_BYTES && !elapsed.is_zero(), "下载不完整");
        Ok((size as f64 / elapsed.as_secs_f64()) as u64)
    } else {
        Ok((latency.as_secs_f64() * 1000.).round().max(1.) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::{
        io::{Read, Write},
        thread,
        time::Duration,
    };

    #[test]
    #[ignore = "requires RAYKOI_TEST_XRAY"]
    fn local_xray_probe() -> Result<()> {
        use serde_json::json;
        use std::{collections::HashSet, net::TcpStream};

        const WORKERS: usize = 4;
        let bin =
            std::path::PathBuf::from(std::env::var_os("RAYKOI_TEST_XRAY").context("missing Xray")?);
        let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let dest = origin.local_addr()?.port();
        let a = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let b = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let (one, two) = (a.local_addr()?.port(), b.local_addr()?.port());
        let config = json!({"inbounds":[
            {"listen":"127.0.0.1","port":one,"protocol":"shadowsocks","settings":{"method":"aes-128-gcm","password":"fixture","network":"tcp"}},
            {"listen":"127.0.0.1","port":two,"protocol":"http","settings":{}}
        ],"outbounds":[{"protocol":"freedom","settings":{"firewall":[
            {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":dest.to_string()},
            {"action":"block"}
        ]}}]});
        let _server = Engine::start_reserved(&bin, &config, [a, b])?;
        let worker = thread::spawn(move || -> Result<()> {
            origin.set_nonblocking(true)?;
            for size in [0, DOWNLOAD_BYTES] {
                // No client can finish this measurement until all four
                // independent cores have forwarded their request.
                let mut clients = Vec::new();
                let deadline = Instant::now() + Duration::from_secs(12);
                for _ in 0..WORKERS {
                    let mut connection = loop {
                        match origin.accept() {
                            Ok((stream, _)) => break stream,
                            Err(e)
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    && Instant::now() < deadline =>
                            {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(e) => return Err(e.into()),
                        }
                    };
                    connection.set_nonblocking(false)?;
                    connection.set_read_timeout(Some(Duration::from_secs(5)))?;
                    connection.set_write_timeout(Some(Duration::from_secs(5)))?;
                    ensure!(connection.read(&mut [0; 2048])? > 0);
                    clients.push(connection);
                }
                let body = vec![b'x'; size];
                for mut connection in clients {
                    write!(
                        connection,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n"
                    )?;
                    connection.write_all(&body)?;
                }
            }
            Ok(())
        });
        let link = format!("ss://YWVzLTEyOC1nY206Zml4dHVyZQ@127.0.0.1:{one}");
        let target = format!("http://127.0.0.1:{dest}/local");
        let node = node::parse(&link)?;
        let ports = thread::scope(|scope| {
            let mut clients = Vec::new();
            for _ in 0..WORKERS {
                clients.push(scope.spawn(|| -> Result<u16> {
                    let mut session = Session::start(&node, &bin)?;
                    let (_tx, mut cancel) = tokio::sync::watch::channel(false);
                    assert!(session.request(Kind::Latency, &target, &mut cancel)? > 0);
                    assert!(session.request(Kind::Download, &target, &mut cancel)? > 0);
                    Ok(session.port)
                }));
            }
            clients
                .into_iter()
                .map(|client| client.join().unwrap())
                .collect::<Result<HashSet<_>>>()
        })?;
        worker.join().unwrap()?;
        assert_eq!(ports.len(), WORKERS);
        for port in ports {
            let addr = (Ipv4Addr::LOCALHOST, port).into();
            assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_err());
        }
        Ok(())
    }

    #[test]
    fn failed_measurements_do_not_hide_the_other_result() {
        let mut score = Score::default();
        score.record(Kind::Latency, Some(48));
        assert_eq!(score.speed, Reading::Untested);
        score.record(Kind::Download, None);
        assert_eq!(score.latency.value(), Some(48));
        assert_eq!(score.speed, Reading::Failed);
        score.record(Kind::Download, Some(750_000));
        score.record(Kind::Latency, None);
        assert_eq!(score.latency, Reading::Failed);
        assert_eq!(score.speed.value(), Some(750_000));
    }

    #[test]
    fn measurements_use_explicit_proxy_and_check_size_and_status() -> Result<()> {
        for (kind, status, size, ok) in [
            (Kind::Latency, "204 No Content", 0, true),
            (Kind::Latency, "302 Found", 0, false),
            (Kind::Download, "200 OK", DOWNLOAD_BYTES, true),
            (Kind::Download, "200 OK", 123, false),
        ] {
            let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let port = proxy.local_addr()?.port();
            let server = thread::spawn(move || -> Result<()> {
                let (mut socket, _) = proxy.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                socket.set_write_timeout(Some(Duration::from_secs(3)))?;
                let mut buf = [0; 2048];
                let mut used = 0;
                while !buf[..used].windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = socket.read(&mut buf[used..])?;
                    ensure!(n > 0);
                    used += n;
                }
                assert!(buf.starts_with(b"GET http://127.0.0.1:1/probe "));
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n"
                )?;
                socket.write_all(&vec![b'x'; size])?;
                Ok(())
            });
            let result = http_client::run(measure(port, kind, "http://127.0.0.1:1/probe"));
            assert_eq!(result.is_ok_and(|value| value > 0), ok);
            server.join().unwrap()?;
        }
        Ok(())
    }
}
