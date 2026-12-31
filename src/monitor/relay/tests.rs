use super::*;
use tokio::{net::UdpSocket, time::timeout};

const TIMEOUT: Duration = Duration::from_secs(5);

// Real routing logs, not a mock routing table. Use a local Shadowsocks node
// for both dialects so this test doesn't require Internet access or a CA.
#[test]
#[ignore = "requires XRAY_PATH and SING_BOX_PATH"]
fn bundled_cores_split_local_traffic_by_outbound() -> Result<()> {
    use crate::{
        engine::{Core, Engine},
        routing::{Mode, Rules},
    };
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpStream as Client,
    };

    let reserve = || Listener::bind((Ipv4Addr::LOCALHOST, 0));
    let (ss, spare) = (reserve()?, reserve()?);
    let ss_port = ss.local_addr()?.port();
    let proxy_target = Listener::bind((Ipv4Addr::new(127, 0, 0, 2), 0))?;
    let direct_target = reserve()?;
    let config = json!({
        "inbounds":[
            {"listen":"127.0.0.1","port":ss_port,"protocol":"shadowsocks",
             "settings":{"method":"aes-128-gcm","password":"fixture","network":"tcp"}},
            {"listen":"127.0.0.1","port":spare.local_addr()?.port(),"protocol":"http"}
        ],
        "outbounds":[{"protocol":"freedom","settings":{"firewall":[
            {"action":"allow","network":"tcp","ip":["127.0.0.2/32"],"port":proxy_target.local_addr()?.port().to_string()},
            {"action":"block"}
        ]}}]
    });
    let _server = Engine::start_reserved(&Core::Xray.resolve()?, &config, [ss, spare])?;
    let rules = Rules {
        mode: Mode::Rules,
        direct: "127.0.0.1".into(),
        proxy: "127.0.0.2".into(),
        ..Rules::default()
    };
    for core in [Core::Xray, Core::SingBox] {
        let front = Listeners::bind(Ports { socks: 0, http: 0 })?;
        let address = front.http.local_addr()?;
        let (a, b) = (reserve()?, reserve()?);
        let ports = Ports {
            socks: a.local_addr()?.port(),
            http: b.local_addr()?.port(),
        };
        let link = match core {
            Core::Xray => format!("ss://aes-128-gcm:fixture@127.0.0.1:{ss_port}"),
            Core::SingBox => {
                "tuic://00112233-4455-4677-8899-aabbccddeeff:test@127.0.0.1:443?sni=test.invalid"
                    .into()
            }
        };
        let mut config = rules.config(ports, &link)?;
        if core == Core::SingBox {
            config["outbounds"][0] = json!({
                "type":"shadowsocks","tag":"proxy","server":"127.0.0.1","server_port":ss_port,
                "method":"aes-128-gcm","password":"fixture"
            });
        }
        let routes = Routes::default();
        let _engine = Engine::start_metered(&core.resolve()?, &mut config, [a, b], routes.clone())?;
        let mut relay = Relay::start(front, ports, routes)?;
        let mut expected = 0;
        for (target, proxied) in [(&direct_target, false), (&proxy_target, true)] {
            let addr = target.local_addr()?;
            let mut client = Client::connect(address)?;
            client.set_read_timeout(Some(TIMEOUT))?;
            let request = format!(
                "GET http://{addr}/private HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            );
            client.write_all(request.as_bytes())?;
            target.set_nonblocking(true)?;
            let deadline = Instant::now() + TIMEOUT;
            let (mut origin, _) = loop {
                match target.accept() {
                    Ok(pair) => break pair,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            origin.set_nonblocking(false)?;
            origin.set_read_timeout(Some(TIMEOUT))?;
            assert!(origin.read(&mut [0; 2048])? > 0);
            origin.write_all(
                b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nOK",
            )?;
            drop(origin);
            let mut response = String::new();
            client.read_to_string(&mut response)?;
            assert!(response.ends_with("OK"));
            if proxied {
                expected = request.len() as u64;
            }
        }
        relay.stop();
        let deadline = Instant::now() + TIMEOUT;
        let usage = loop {
            let usage = relay.take_usage();
            if !usage.sites.is_empty() || Instant::now() >= deadline {
                break usage;
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(usage.sites.len(), 1, "{core:?}: {usage:?}");
        let (up, down) = usage.sites["127.0.0.2"];
        assert_eq!(up, expected);
        assert!(down > 0);
        assert_eq!(
            usage.apps.values().copied().collect::<Vec<_>>(),
            [(up, down)]
        );
    }
    Ok(())
}

fn start_relay(backend: u16) -> (Relay, Ports) {
    let front = Listeners::bind(Ports { socks: 0, http: 0 }).unwrap();
    let ports = Ports {
        socks: front.socks.local_addr().unwrap().port(),
        http: front.http.local_addr().unwrap().port(),
    };
    let relay = Relay::start(
        front,
        Ports {
            socks: backend,
            http: backend,
        },
        Routes::default(),
    )
    .unwrap();
    (relay, ports)
}

async fn closed(socket: &mut TcpStream) {
    match socket.read_u8().await {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
            ) => {}
        other => panic!("connection should have closed: {other:?}"),
    }
}

async fn wait_for_active(relay: &Relay, expected: (u64, u64)) {
    while relay
        .connections()
        .iter()
        .fold((0, 0), |(up, down), r| (up + r.up, down + r.down))
        != expected
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn transfer(from: &mut TcpStream, to: &mut TcpStream, data: &[u8]) {
    from.write_all(data).await.unwrap();
    let mut buf = vec![0u8; data.len()];
    to.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data);
}

#[test]
fn target_probe_normalizes_hosts_and_discards_non_host_data() {
    for (request, expected) in [
        ("CONNECT Example.TEST.:443 HTTP/1.1\r\n\r\n", "example.test"),
        ("CONNECT [2001:db8::1]:443 HTTP/1.1\r\n\r\n", "2001:db8::1"),
        (
            "GET http://user:pwd@host.test:8080/a?secret=1 HTTP/1.1\r\n\r\n",
            "host.test",
        ),
        (
            "GET /private HTTP/1.1\r\nhOsT: origin.test:80\r\n\r\n",
            "origin.test",
        ),
        ("GET / HTTP/1.1\r\n\r\nHost: body.test\r\n", ""),
    ] {
        let mut probe = target::Probe::Http(Vec::new());
        let site = request
            .as_bytes()
            .chunks(2)
            .find_map(|chunk| probe.inspect(chunk));
        assert_eq!(site.as_deref(), Some(expected));
        assert!(
            probe
                .inspect(b"GET http://later.test/ HTTP/1.1\r\n")
                .is_none()
        );
    }
    let mut probe = target::Probe::Http(Vec::new());
    assert!(probe.inspect(&[b'x'; 9000]).is_none());
    assert!(matches!(probe, target::Probe::Off));
    let mut probe = target::Probe::Socks(Vec::new());
    assert!(probe.inspect(b"\0\x03\x08abc").is_none());
    assert_eq!(probe.inspect(b".test\0Pmore").as_deref(), Some("abc.test"));
    assert_eq!(
        target::datagram(&[
            0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 53
        ])
        .as_deref(),
        Some("::1")
    );
    assert_eq!(target::datagram(b"\0\0\0\x03\x17abc"), None);
}

#[tokio::test]
async fn fragmented_connect_stream_is_counted_once_across_snapshots() {
    timeout(TIMEOUT, async {
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (mut relay, ports) = start_relay(backend.local_addr().unwrap().port());
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, ports.http))
            .await
            .unwrap();
        let (mut server, _) = backend.accept().await.unwrap();
        let request = b"CONNECT server.test:443 HTTP/1.1\r\n\r\n";
        // Each fragment must arrive without the proxy waiting for a full header.
        for bytes in request.chunks(6) {
            transfer(&mut client, &mut server, bytes).await;
        }
        let up = request.len() as u64;
        assert!(relay.connections().is_empty());
        assert!(relay.take_usage().sites.is_empty());
        relay
            .shared
            .routes
            .set_local(Local::Http(server.peer_addr().unwrap().port()), true);
        wait_for_active(&relay, (up, 0)).await;
        assert_eq!(relay.take_usage().sites["server.test"], (up, 0));
        transfer(&mut server, &mut client, b"reply").await;
        transfer(&mut client, &mut server, b"data").await;
        wait_for_active(&relay, (up + 4, 5)).await;
        relay.stop();
        let usage = relay.take_usage();
        assert_eq!(usage.sites["server.test"], (4, 5));
        assert_eq!(usage.apps.values().next(), Some(&(4, 5)));
        assert!(relay.take_usage().sites.is_empty());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn only_confirmed_proxy_connections_are_counted_shown_and_disconnected() {
    timeout(TIMEOUT, async {
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (mut relay, ports) = start_relay(backend.local_addr().unwrap().port());
        let mut streams = Vec::new();
        let helper = Routes::helper();
        for (site, decision) in [
            ("direct.test", Some(false)),
            ("pending.test", None),
            ("proxy.test", Some(true)),
        ] {
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, ports.http))
                .await
                .unwrap();
            let (mut server, addr) = backend.accept().await.unwrap();
            let request = format!("CONNECT {site}:443 HTTP/1.1\r\n\r\n");
            transfer(&mut client, &mut server, request.as_bytes()).await;
            if let Some(proxy) = decision {
                helper.set_local(Local::Http(addr.port()), proxy);
            }
            transfer(&mut server, &mut client, b"response").await;
            streams.push((client, server, request.len() as u64));
        }
        assert!(relay.take_usage().sites.is_empty());
        relay.apply_routes(helper.take_local());
        assert!(helper.take_local().is_empty());
        let (mut client, mut server, up) = streams.pop().unwrap();
        wait_for_active(&relay, (up, 8)).await;
        assert_eq!(relay.connections().len(), 1);
        let usage = relay.take_usage();
        assert_eq!(usage.sites, HashMap::from([("proxy.test".into(), (up, 8))]));
        assert_eq!(usage.apps.values().copied().collect::<Vec<_>>(), [(up, 8)]);
        relay.disconnect(0);
        closed(&mut client).await;
        closed(&mut server).await;
        for (mut client, mut server, _) in streams {
            transfer(&mut client, &mut server, b"still open").await;
        }
        relay.stop();
        assert!(relay.take_usage().apps.is_empty());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn http_and_socks_connect_are_counted_and_cancelled_individually() {
    timeout(TIMEOUT, async {
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (mut relay, ports) = start_relay(backend.local_addr().unwrap().port());
        let mut first = TcpStream::connect((Ipv4Addr::LOCALHOST, ports.http))
            .await
            .unwrap();
        let (mut a, _) = backend.accept().await.unwrap();
        let mut second = TcpStream::connect((Ipv4Addr::LOCALHOST, ports.socks))
            .await
            .unwrap();
        let (mut b, _) = backend.accept().await.unwrap();
        transfer(&mut first, &mut a, b"GET /").await;
        transfer(&mut a, &mut first, b"200").await;
        transfer(&mut second, &mut b, &[5, 1, 0]).await;
        transfer(&mut b, &mut second, &[5, 0]).await;
        transfer(&mut second, &mut b, &[5, 1, 0, 1, 127, 0, 0, 1, 0, 80]).await;
        relay
            .shared
            .routes
            .set_local(Local::Http(a.peer_addr().unwrap().port()), true);
        relay
            .shared
            .routes
            .set_local(Local::Socks(b.peer_addr().unwrap().port()), true);
        wait_for_active(&relay, (18, 5)).await;

        let rows = relay.connections();
        assert_eq!(rows.len(), 2);
        let http = rows.iter().find(|r| r.protocol == "HTTP").unwrap();
        assert_eq!(http.port, first.local_addr().unwrap().port());
        assert_eq!((http.up, http.down), (5, 3));
        relay.disconnect(http.id);
        closed(&mut first).await;
        closed(&mut a).await;
        assert_eq!(relay.connections().len(), 1);
        transfer(&mut second, &mut b, b"test").await;
        wait_for_active(&relay, (17, 2)).await;
        relay.disconnect(0);
        closed(&mut second).await;
        closed(&mut b).await;
        assert!(relay.connections().is_empty());
        assert!(relay.running());
        relay.stop();
        assert!(!relay.running());
        let usage = relay.take_usage();
        assert_eq!(usage.sites[""], (5, 3));
        assert_eq!(usage.sites["127.0.0.1"], (17, 2));
        assert_eq!(usage.apps.values().map(|v| v.0).sum::<u64>(), 22);
        assert_eq!(usage.apps.values().map(|v| v.1).sum::<u64>(), 5);
        assert!(relay.take_usage().sites.is_empty());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn udp_associate_uses_ephemeral_loopback_ports_and_counts_datagrams() {
    timeout(TIMEOUT, async {
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (relay, ports) = start_relay(backend.local_addr().unwrap().port());
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, ports.socks))
            .await
            .unwrap();
        let (mut server, _) = backend.accept().await.unwrap();
        let send = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let recv = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        transfer(&mut client, &mut server, &[5, 1, 0]).await;
        transfer(&mut server, &mut client, &[5, 0]).await;
        client
            .write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        let mut header = [0u8; 10];
        server.read_exact(&mut header).await.unwrap();
        assert_eq!(&header[..8], &[5, 3, 0, 1, 127, 0, 0, 1]);
        let source = u16::from_be_bytes([header[8], header[9]]);
        assert_ne!(source, 0);
        header[1] = 0;
        header[8..].copy_from_slice(&recv.local_addr().unwrap().port().to_be_bytes());
        server.write_all(&header).await.unwrap();
        client.read_exact(&mut header).await.unwrap();
        assert_eq!(&header[..8], &[5, 0, 0, 1, 127, 0, 0, 1]);
        let port = u16::from_be_bytes([header[8], header[9]]);
        assert_ne!(port, recv.local_addr().unwrap().port());

        send.connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        let data = [0, 0, 0, 1, 127, 0, 0, 1, 0, 53, 42];
        send.send(&data).await.unwrap();
        let mut buf = [0; 256];
        let (n, peer) = recv.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], &data);
        assert_eq!(peer.port(), source);
        relay.shared.routes.set_local(Local::Udp(source), true);
        recv.send_to(&data, peer).await.unwrap();
        let n = send.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], &data);
        wait_for_active(&relay, (24, 23)).await;
        let rows = relay.connections();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].protocol, "SOCKS5 UDP");
        assert_eq!((rows[0].up, rows[0].down), (24, 23));
        // A single association may address several independent destinations.
        let other = [0, 0, 0, 3, 4, b't', b'e', b's', b't', 0, 53, 42];
        send.send(&other).await.unwrap();
        let (n, _) = recv.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], &other);
        wait_for_active(&relay, (36, 23)).await;
        let usage = relay.take_usage();
        assert_eq!(usage.sites["127.0.0.1"], (24, 23));
        assert_eq!(usage.sites["test"], (12, 0));
        relay.disconnect(rows[0].id);
        closed(&mut client).await;
        closed(&mut server).await;
        assert!(relay.take_usage().apps.is_empty());
    })
    .await
    .unwrap();
}
