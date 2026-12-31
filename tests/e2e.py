#!/usr/bin/env python3
"""Linux loopback test: python3 tests/e2e.py PATH_TO_CLIENT PATH_TO_XRAY.

Requires Python 3.8+, OpenSSL and curl. The temporary CA is never installed.
"""

import argparse
import contextlib
import http.server
import json
import os
from pathlib import Path
import secrets
import select
import signal
import socket
import subprocess as sp
import tempfile
import threading
import time
from urllib.parse import urlencode
import uuid


IP = "127.0.0.1"
SNI = "gateway.test.invalid"
WS_HOST = "ws.test.invalid"
WS_PATH = "/raykoi/test"


def certificates(directory):
    def openssl(*args):
        sp.run(["openssl", *args], cwd=directory, stdout=sp.DEVNULL,
               stderr=sp.DEVNULL, timeout=15, check=True)

    key = ["-newkey", "rsa:2048", "-nodes", "-sha256"]
    # Focal's system openssl.cnf already sets basicConstraints for a CA.
    # Use an isolated profile so the extension is never duplicated.
    (directory / "ca.cnf").write_text("[req]\ndistinguished_name=dn\n[dn]\n")
    openssl("req", "-config", "ca.cnf", "-x509", *key, "-days", "1", "-subj", "/CN=RayKoi temporary CA",
            "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-keyout", "ca.key", "-out", "ca.pem")
    openssl("req", "-new", *key, "-subj", "/CN=" + SNI,
            "-keyout", "server.key", "-out", "server.csr")
    (directory / "extensions").write_text(
        "basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n"
        "subjectAltName=DNS:" + SNI + "\n"
    )
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem",
            "-CAkey", "ca.key", "-CAcreateserial", "-days", "1", "-sha256",
            "-extfile", "extensions", "-out", "server.pem")
    openssl("verify", "-CAfile", "ca.pem", "-verify_hostname", SNI, "server.pem")


@contextlib.contextmanager
def process(argv, env, stdout=sp.DEVNULL):
    # A private session lets failed tests reap the client's Xray as well.
    # Never forward raw child logs, which may contain the private test link.
    with sp.Popen(argv, stdin=sp.PIPE, stdout=stdout, stderr=sp.DEVNULL,
                  env=env, start_new_session=True) as child:
        try:
            yield child
        finally:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGKILL)


def listening(port):
    try:
        with socket.create_connection((IP, port), timeout=0.3):
            return True
    except OSError:
        return False


class Target(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.hits += 1
        self.send_response(200)
        self.send_header("Content-Length", str(len(self.server.body)))
        self.end_headers()
        self.wfile.write(self.server.body)

    def log_message(self, *args):
        pass


class Lab:
    def __init__(self, xray, directory, target):
        self.xray = str(Path(xray).resolve(strict=True))
        self.directory = directory
        self.target = target
        self.user = str(uuid.uuid4())
        # Hold all sockets concurrently so the port numbers are distinct.
        with contextlib.ExitStack() as stack:
            sockets = [stack.enter_context(socket.socket()) for _ in range(3)]
            for sock in sockets:
                sock.bind((IP, 0))
            self.server_port, self.socks_port, self.http_port = (
                sock.getsockname()[1] for sock in sockets
            )

    def server_config(self):
        return {
            "log": {"loglevel": "none"},
            "inbounds": [{
                "listen": IP, "port": self.server_port, "protocol": "vless",
                "settings": {"users": [{"id": self.user}], "decryption": "none"},
                "streamSettings": {
                    "network": "ws", "security": "tls",
                    "wsSettings": {"path": WS_PATH, "host": WS_HOST},
                    "tlsSettings": {
                        "alpn": ["http/1.1"],
                        "certificates": [{
                            "certificateFile": str(self.directory / "server.pem"),
                            "keyFile": str(self.directory / "server.key"),
                        }],
                    },
                },
            }],
            # Only the per-test HTTP origin may be reached through this server.
            "outbounds": [{"protocol": "freedom", "settings": {"firewall": [
                {"action": "allow", "network": "tcp", "ip": [IP + "/32"],
                 "port": str(self.target.server_port)},
                {"action": "block"},
            ]}}],
        }

    def client_env(self, trusted=True):
        env = dict(os.environ, XRAY_PATH=self.xray)
        env.pop("SSL_CERT_FILE", None)
        if trusted:
            env["SSL_CERT_FILE"] = str(self.directory / "ca.pem")
        return env

    def link(self, sni=SNI):
        query = urlencode({"type": "ws", "security": "tls", "encryption": "none",
                           "host": WS_HOST, "sni": sni, "path": WS_PATH})
        return f"vless://{self.user}@{IP}:{self.server_port}?{query}#Loopback"

    def check(self, allowed=True):
        for mode, port in [("socks5h", self.socks_port), ("http", self.http_port)]:
            before = self.target.hits
            # Disable curlrc and override NO_PROXY, including localhost exceptions.
            result = sp.run([
                "curl", "--disable", "--silent", "--fail", "--noproxy", "",
                "--proxy", f"{mode}://{IP}:{port}", "--max-time", "5",
                f"http://{IP}:{self.target.server_port}/test",
            ], capture_output=True, timeout=7)
            if allowed:
                if (result.returncode != 0 or result.stdout != self.target.body
                        or self.target.hits != before + 1):
                    raise RuntimeError(f"{mode} proxy response failed (curl {result.returncode})")
            elif result.returncode == 0 or self.target.hits != before:
                raise RuntimeError(f"{mode} accepted a connection with invalid TLS")
            if not listening(port) or not listening(self.server_port):
                raise RuntimeError("Proxy or server stopped during a request")

    def assert_stopped(self):
        for port in (self.socks_port, self.http_port):
            with socket.socket() as sock:
                sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                sock.bind((IP, port))
                sock.listen()


@contextlib.contextmanager
def fixture(xray):
    """Start a real TLS + WebSocket VLESS server and a local HTTP origin."""
    with tempfile.TemporaryDirectory() as temp, \
            http.server.ThreadingHTTPServer((IP, 0), Target) as target:
        directory = Path(temp).resolve()
        certificates(directory)
        target.hits = 0
        target.body = secrets.token_bytes(256)
        lab = Lab(xray, directory, target)
        env = os.environ.copy()
        for var in ("XRAY_LOCATION_CONFDIR", "xray.location.confdir"):
            env.pop(var, None)
        with process([lab.xray, "run", "-format", "json", "-c", "stdin:"], env) as server:
            server.stdin.write(json.dumps(lab.server_config()).encode())
            server.stdin.close()
            deadline = time.monotonic() + 8
            while not listening(lab.server_port):
                if server.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("Xray test server did not start")
                time.sleep(0.05)
            worker = threading.Thread(target=target.serve_forever, daemon=True)
            worker.start()
            try:
                yield lab
            finally:
                target.shutdown()
                worker.join(timeout=2)


def exercise(client, lab, sni=SNI, trusted=True, private_ca=False):
    argv = [client, "--stdio", "--socks-port", str(lab.socks_port),
            "--http-port", str(lab.http_port)]
    if private_ca:
        argv.extend(["--ca-file", str(lab.directory / "ca.pem")])
    with process(argv, lab.client_env(trusted and not private_ca), sp.PIPE) as child:
        child.stdin.write((lab.link(sni) + "\n").encode())
        child.stdin.flush()
        if not select.select([child.stdout], [], [], 12)[0]:
            raise RuntimeError("Client startup timed out")
        ready = child.stdout.readline(4096)
        if not ready.startswith(b"READY") or lab.user.encode() in ready:
            raise RuntimeError("Invalid client readiness message")
        lab.check(allowed=trusted and sni == SNI)
        child.stdin.close()
        if child.wait(timeout=5) != 0:
            raise RuntimeError("Client did not exit cleanly on EOF")
        # Verify before process-group cleanup so an orphaned Xray fails the test.
        lab.assert_stopped()


def timeout_handler(*_):
    raise TimeoutError("Integration test exceeded 90 seconds")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    args = parser.parse_args()
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(90)
    with fixture(args.xray) as lab:
        client = str(args.client.resolve(strict=True))
        exercise(client, lab)
        print("PASS VLESS + WS + TLS via SOCKS5 and HTTP")
        exercise(client, lab, private_ca=True)
        print("PASS explicit per-process CA")
        exercise(client, lab, private_ca=True, sni="wrong.test.invalid")
        print("PASS explicit CA does not bypass hostname checks")
        exercise(client, lab, sni="wrong.test.invalid")
        print("PASS wrong TLS hostname rejected")
        exercise(client, lab, trusted=False)
        print("PASS untrusted CA rejected")
        print("PASS EOF shutdown and listener release after every run")
    signal.alarm(0)


if __name__ == "__main__":
    main()
