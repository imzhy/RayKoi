#!/usr/bin/env python3
"""Linux offline forwarding checks: python3 tests/protocols.py ./raykoi ./xray.

Use the same loopback-only HTTP target, proxy probes and process cleanup as
e2e.py. No service or CA is installed. No link or key is passed in argv.
"""

import argparse
import base64
import contextlib
import http.server
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import socketserver
import ssl
import subprocess as sp
import tempfile
import threading
import time
from urllib.parse import quote, urlencode

from e2e import (
    IP, SNI, WS_HOST, WS_PATH, Lab, Target, certificates, exercise,
    listening, process, timeout_handler,
)


@contextlib.contextmanager
def serving(server):
    with server:
        worker = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join(timeout=2)


class LocalTLS(socketserver.BaseRequestHandler):
    """Local TLS 1.3 handshake target for Xray REALITY. Never forward traffic."""

    def handle(self):
        self.request.settimeout(3)
        with contextlib.suppress(OSError):
            with self.server.tls.wrap_socket(self.request, server_side=True) as conn:
                conn.recv(1)


class LocalDatagram(socketserver.BaseRequestHandler):
    def handle(self):
        packet, sock = self.request
        if packet == getattr(self.server, "challenge", None):
            sock.sendto(self.server.reply, self.client_address)


def verify_udp(port, target):
    """SOCKS5 UDP ASSOCIATE, with a separate loopback-only UDP origin."""
    with socket.create_connection((IP, port), timeout=5) as control, \
            control.makefile("rb") as stream, \
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(5)
        control.sendall(b"\x05\x01\x00")
        if stream.read(2) != b"\x05\x00":
            raise RuntimeError("SOCKS5 negotiation failed")
        control.sendall(b"\x05\x03\x00\x01" + bytes(6))
        response = stream.read(10)
        if (len(response) != 10 or response[:4] != b"\x05\x00\x00\x01"
                or response[4:8] not in (socket.inet_aton(IP), bytes(4))):
            raise RuntimeError("SOCKS5 did not advertise a local IPv4 UDP relay")
        udp.connect((IP, int.from_bytes(response[8:], "big")))
        addr, dst = target.server_address
        header = b"\x00\x00\x00\x01" + socket.inet_aton(addr) + dst.to_bytes(2, "big")
        udp.send(header + target.challenge)
        if udp.recv(1024) != header + target.reply:
            raise RuntimeError("Unexpected UDP response")


def reality_target(directory):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.set_alpn_protocols(["h2", "http/1.1"])
    ctx.load_cert_chain(str(directory / "server.pem"), str(directory / "server.key"))
    server = socketserver.ThreadingTCPServer((IP, 0), LocalTLS)
    server.daemon_threads = True
    server.tls = ctx
    return server


def reality_keys(xray, env):
    # Generate an ephemeral pair with the bundled core. Keep stdout private.
    output = sp.run([xray, "x25519"], env=env, stdin=sp.DEVNULL, stdout=sp.PIPE,
                    stderr=sp.DEVNULL, timeout=5, check=True).stdout.decode("ascii")
    fields = {}
    for line in output.splitlines():
        name, sep, value = line.partition(":")
        if sep:
            fields[name.strip()] = value.strip()
    return fields["PrivateKey"], fields["Password (PublicKey)"]


class ProtocolLab(Lab):
    datagram = None

    def check(self, allowed=True):
        super().check(allowed)
        if self.datagram:
            verify_udp(self.socks_port, self.datagram)
            print("PASS Shadowsocks via SOCKS5 UDP", flush=True)

    def configure(self, protocol, ws=False, tls=False):
        self.config = super().server_config()
        inbound = self.config["inbounds"][0]
        inbound["protocol"] = protocol
        stream = inbound["streamSettings"]
        if not ws:
            stream["network"] = "tcp"
            del stream["wsSettings"]
        if not tls:
            stream["security"] = "none"
            del stream["tlsSettings"]
        self.use_ca = tls
        self.endpoint = f"{IP}:{self.server_port}"
        return inbound

    def link(self, sni=SNI):
        return self.uri

    def vmess(self, ws=False):
        inbound = self.configure("vmess", ws=ws, tls=ws)
        inbound["settings"] = {"users": [{"id": self.user}]}
        fields = {"v": "2", "add": IP, "port": str(self.server_port),
                  "id": self.user, "aid": 0, "scy": "auto", "net": "tcp"}
        if ws:
            fields.update(net="ws", tls="tls", host=WS_HOST, path=WS_PATH, sni=SNI)
        self.uri = "vmess://" + base64.b64encode(json.dumps(fields).encode()).decode()

    def trojan(self):
        inbound = self.configure("trojan", tls=True)
        password = self.user + "@:/+%"
        inbound["settings"] = {"users": [{"password": password}]}
        self.uri = f"trojan://{quote(password, safe='')}@{self.endpoint}?sni={SNI}"

    def shadowsocks(self, datagram):
        inbound = self.configure("shadowsocks")
        method = "aes-128-gcm"
        inbound["settings"] = {"network": "tcp,udp", "method": method, "password": self.user}
        self.datagram = datagram
        rules = self.config["outbounds"][0]["settings"]["firewall"]
        rules.insert(0, {"action": "allow", "network": "udp", "ip": [IP + "/32"],
                         "port": str(datagram.server_address[1])})
        auth = base64.urlsafe_b64encode(f"{method}:{self.user}".encode()).decode()
        self.uri = f"ss://{auth.rstrip('=')}@{self.endpoint}#Test"

    def vless_tcp(self):
        self.configure("vless", tls=True)
        self.uri = f"vless://{self.user}@{self.endpoint}?type=tcp&security=tls&sni={SNI}"

    def reality(self, port, env):
        inbound = self.configure("vless")
        flow = "xtls-rprx-vision"
        inbound["settings"]["users"][0]["flow"] = flow
        private, public = reality_keys(self.xray, env)
        sid = secrets.token_hex(8)
        inbound["streamSettings"].update(security="reality", realitySettings={
            "target": f"{IP}:{port}", "serverNames": [SNI], "privateKey": private,
            "shortIds": [sid],
        })
        params = urlencode({"security": "reality", "flow": flow, "type": "tcp",
                            "sni": SNI, "fp": "chrome", "pbk": public, "sid": sid})
        self.uri = f"vless://{self.user}@{self.endpoint}?{params}"

    def run(self, client, env):
        with process([self.xray, "run", "-format", "json", "-c", "stdin:"], env) as server:
            server.stdin.write(json.dumps(self.config).encode())
            server.stdin.close()
            deadline = time.monotonic() + 8
            while not listening(self.server_port):
                if server.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("Xray test server did not start")
                time.sleep(0.05)
            exercise(client, self, private_ca=self.use_ca)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    args = parser.parse_args()
    client = str(args.client.resolve(strict=True))
    env = os.environ.copy()
    for name in ("XRAY_LOCATION_CONFDIR", "xray.location.confdir"):
        env.pop(name, None)
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(90)
    with tempfile.TemporaryDirectory() as tmp, \
            serving(http.server.ThreadingHTTPServer((IP, 0), Target)) as target:
        directory = Path(tmp).resolve()
        certificates(directory)
        target.hits = 0
        target.body = secrets.token_bytes(256)
        with serving(reality_target(directory)) as tls_target, \
                serving(socketserver.UDPServer((IP, 0), LocalDatagram)) as datagram:
            datagram.reply = secrets.token_bytes(32)
            datagram.challenge = secrets.token_bytes(32)
            for name, configure in [
                ("VMess TCP", ProtocolLab.vmess),
                ("VMess WS + TLS", lambda lab: lab.vmess(ws=True)),
                ("Trojan TCP + TLS", ProtocolLab.trojan),
                ("Shadowsocks SIP002", lambda lab: lab.shadowsocks(datagram)),
                ("VLESS TCP + TLS", ProtocolLab.vless_tcp),
                ("VLESS TCP + REALITY + Vision",
                 lambda lab: lab.reality(tls_target.server_address[1], env)),
            ]:
                lab = ProtocolLab(args.xray, directory, target)
                try:
                    configure(lab)
                    lab.run(client, env)
                except Exception as exc:
                    raise RuntimeError(f"{name} forwarding failed") from exc
                print(f"PASS {name} via SOCKS5 and HTTP", flush=True)
    signal.alarm(0)


if __name__ == "__main__":
    main()
