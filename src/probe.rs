//! Manual end-to-end checks use an isolated Xray with no application routing rules.
use crate::{Ports, http_client, node};
use anyhow::{Result, ensure};
use std::{
    net::{Ipv4Addr, TcpListener},
    time::Instant,
};

const DOWNLOAD_BYTES: usize = 3_000_000;
const MAX_BYTES: usize = 3_100_000;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Latency,
    Fastest,
    Download,
}
#[derive(Default, Clone, Copy)]
pub struct Score {
    pub ms: Option<u64>,
    pub speed: Option<u64>,
    pub failed: bool,
}

pub fn check(link: &str, kind: Kind) -> Result<u64> {
    let target = if kind == Kind::Download {
        "https://speed.cloudflare.com/__down?bytes=3000000"
    } else {
        "https://www.gstatic.com/generate_204"
    };
    run(link, kind, target, &crate::engine::resolve()?)
}
fn run(link: &str, kind: Kind, target: &str, binary: &std::path::Path) -> Result<u64> {
    let socks = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let http = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let ports = Ports {
        socks: socks.local_addr()?.port(),
        http: http.local_addr()?.port(),
    };
    drop((socks, http));
    let mut engine = crate::engine::Engine::start(
        binary,
        &node::config(&node::parse(link)?, ports.socks, ports.http),
        ports.socks,
        ports.http,
    )?;
    let result = http_client::run(measure(ports.http, kind, target));
    engine.poll()?;
    result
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
        let bin =
            std::path::PathBuf::from(std::env::var_os("RAYKOI_TEST_XRAY").context("missing Xray")?);
        let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let dest = origin.local_addr()?.port();
        let a = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let b = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let (one, two) = (a.local_addr()?.port(), b.local_addr()?.port());
        drop((a, b));
        let config = json!({"inbounds":[
            {"listen":"127.0.0.1","port":one,"protocol":"shadowsocks","settings":{"method":"aes-128-gcm","password":"fixture","network":"tcp"}},
            {"listen":"127.0.0.1","port":two,"protocol":"http","settings":{}}
        ],"outbounds":[{"protocol":"freedom","settings":{"firewall":[
            {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":dest.to_string()},
            {"action":"block"}
        ]}}]});
        let _server = crate::engine::Engine::start(&bin, &config, one, two)?;
        let worker = thread::spawn(move || -> Result<()> {
            for size in [0, 3000000] {
                let (mut connection, _) = origin.accept()?;
                let mut request = [0; 2048];
                ensure!(connection.read(&mut request)? > 0);
                write!(
                    connection,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n"
                )?;
                connection.write_all(&vec![b'x'; size])?;
            }
            Ok(())
        });
        let link = format!("ss://YWVzLTEyOC1nY206Zml4dHVyZQ@127.0.0.1:{one}");
        let target = format!("http://127.0.0.1:{dest}/local");
        assert!(run(&link, Kind::Latency, &target, &bin)? > 0);
        assert!(run(&link, Kind::Download, &target, &bin)? > 0);
        worker.join().unwrap()
    }
    #[test]
    fn measurements_use_explicit_proxy_and_check_size_and_status() -> Result<()> {
        for (kind, status, size, ok) in [
            (Kind::Fastest, "204 No Content", 0, true),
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
