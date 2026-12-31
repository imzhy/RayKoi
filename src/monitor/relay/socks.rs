//! Xray creates an ephemeral UDP port per SOCKS5 UDP ASSOCIATE. Interpose
//! another loopback socket so datagrams can be counted and cancelled with the
//! associated control connection. All CONNECT destination bytes pass untouched.
use super::{Flow, target::Probe};
use std::{
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
};

pub(super) struct Association {
    public: UdpSocket,
    private: UdpSocket,
    client_port: u16,
}

fn frame(code: u8, port: u16) -> [u8; 10] {
    let [hi, lo] = port.to_be_bytes();
    [5, code, 0, 1, 127, 0, 0, 1, hi, lo]
}

pub(super) async fn negotiate(
    client: &mut TcpStream,
    server: &mut TcpStream,
    flow: &Flow,
    probe: &mut Probe,
) -> io::Result<Option<Association>> {
    let mut header = [0u8; 2];
    client.read_exact(&mut header).await?;
    server.write_all(&header).await?;
    flow.upload(2);
    if header[0] != 5 {
        return Ok(None);
    }
    let mut scratch = [0u8; 255];
    let methods = &mut scratch[..header[1] as usize];
    client.read_exact(methods).await?;
    server.write_all(methods).await?;
    flow.upload(methods.len());
    server.read_exact(&mut header).await?;
    client.write_all(&header).await?;
    flow.download(2);
    if header != [5, 0] {
        return Ok(None);
    }
    client.read_exact(&mut header).await?;
    if header != [5, 3] {
        server.write_all(&header).await?;
        flow.upload(2);
        if header == [5, 1] {
            *probe = Probe::Socks(Vec::new());
        }
        return Ok(None);
    }

    // Read only the address of the *client* UDP socket. Never resolve or
    // connect to an address supplied in this field. Responses always go to
    // the sending endpoint on the same loopback IP as the TCP peer.
    client.read_exact(&mut header).await?;
    let len = match header[1] {
        1 => 4,
        3 => client.read_u8().await? as usize,
        4 => 16,
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    client.read_exact(&mut scratch[..len]).await?;
    let client_port = client.read_u16().await?;
    flow.upload(6 + len + usize::from(header[1] == 3));

    let public = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let private = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    // Xray reports the UDP sender, sing-box reports the control connection.
    flow.shared.routes.register(
        super::Local::Udp(private.local_addr()?.port()),
        &flow.meter.route,
    );
    server
        .write_all(&frame(3, private.local_addr()?.port()))
        .await?;
    let mut response = [0u8; 10];
    server.read_exact(&mut response).await?;
    if response[1] != 0 {
        client.write_all(&response).await?;
        flow.download(response.len());
        return Err(ErrorKind::ConnectionRefused.into());
    }
    // The bundled Xray is bound to IPv4 localhost.
    if response[..8] != frame(0, 0)[..8] {
        return Err(ErrorKind::InvalidData.into());
    }
    let port = u16::from_be_bytes([response[8], response[9]]);
    private.connect((Ipv4Addr::LOCALHOST, port)).await?;
    if let Some(record) = flow.shared.online().get_mut(&flow.id) {
        record.protocol = "SOCKS5 UDP";
    }
    client
        .write_all(&frame(0, public.local_addr()?.port()))
        .await?;
    flow.download(10);
    Ok(Some(Association {
        public,
        private,
        client_port,
    }))
}

impl Association {
    pub(super) async fn run(
        self,
        mut client: TcpStream,
        mut server: TcpStream,
        flow: &Flow,
    ) -> io::Result<()> {
        let peer = client.peer_addr()?.ip();
        // RFC 1928: the association ends when either TCP control socket closes.
        tokio::select! {
            _ = client.read_u8() => Ok(()),
            _ = server.read_u8() => Ok(()),
            result = self.forward(peer, flow) => result,
        }
    }

    async fn forward(&self, peer: IpAddr, flow: &Flow) -> io::Result<()> {
        let mut up = vec![0; 65535];
        let mut down = vec![0; 65535];
        loop {
            let (n, src) = self.public.recv_from(&mut up).await?;
            if src.ip() == peer && (self.client_port == 0 || src.port() == self.client_port) {
                // Pin the source before forwarding the first packet.
                self.public.connect(src).await?;
                let sent = self.private.send(&up[..n]).await?;
                flow.datagram(&up[..sent], true);
                break;
            }
        }
        loop {
            tokio::select! {
                result = self.public.recv(&mut up) => {
                    let sent = self.private.send(&up[..result?]).await?;
                    flow.datagram(&up[..sent], true);
                }
                result = self.private.recv(&mut down) => {
                    let sent = self.public.send(&down[..result?]).await?;
                    flow.datagram(&down[..sent], false);
                }
            }
        }
    }
}
