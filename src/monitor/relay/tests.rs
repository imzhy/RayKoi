use super::*;
use tokio::{net::UdpSocket, time::timeout};

const TIMEOUT: Duration = Duration::from_secs(5);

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

async fn wait_for_totals(relay: &Relay, expected: (u64, u64)) {
    while relay.totals() != expected {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn transfer(from: &mut TcpStream, to: &mut TcpStream, data: &[u8]) {
    from.write_all(data).await.unwrap();
    let mut buf = vec![0u8; data.len()];
    to.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data);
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
        wait_for_totals(&relay, (18, 5)).await;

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
        wait_for_totals(&relay, (22, 5)).await;
        relay.disconnect(0);
        closed(&mut second).await;
        closed(&mut b).await;
        assert!(relay.connections().is_empty());
        assert!(relay.running());
        relay.stop();
        assert!(!relay.running());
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
        recv.send_to(&data, peer).await.unwrap();
        let n = send.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], &data);
        wait_for_totals(&relay, (24, 23)).await;
        let rows = relay.connections();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].protocol, "SOCKS5 UDP");
        assert_eq!((rows[0].up, rows[0].down), (24, 23));
        relay.disconnect(rows[0].id);
        closed(&mut client).await;
        closed(&mut server).await;
    })
    .await
    .unwrap();
}
