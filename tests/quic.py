#!/usr/bin/env python3
"""Offline TUIC and Hysteria2 tests. Run with CLIENT XRAY SING_BOX paths.

Requires Python 3.8+ and OpenSSL. All servers listen only on loopback.
The temporary CA is supplied only to the client process via --ca-file.
"""

import argparse
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import queue
import secrets
import shutil
import socket
import struct
import subprocess as sp
import tempfile
import threading
import time
import uuid

from e2e import IP, SNI, Target, certificates


@contextlib.contextmanager
def process(argv, env=None):
    # Do not expose links or server keys via argv or error output.
    flags = sp.CREATE_NO_WINDOW if os.name == "nt" else 0
    with sp.Popen(argv, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.DEVNULL,
                  env=env, creationflags=flags) as child:
        try:
            yield child
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=5)


@contextlib.contextmanager
def server(binary, protocol, directory, target, obfs=None):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((IP, 0))
        port = sock.getsockname()[1]
    user = {"password": secrets.token_hex(16)}
    inbound = {
        "type": protocol, "listen": IP, "listen_port": port, "users": [user],
        "tls": {"enabled": True, "alpn": ["h3"],
                "certificate_path": str(directory / "server.pem"),
                "key_path": str(directory / "server.key")},
    }
    auth = user["password"]
    query = "sni=" + SNI
    if protocol == "tuic":
        user["uuid"] = str(uuid.uuid4())
        auth = user["uuid"] + ":" + auth
        inbound["congestion_control"] = "bbr"
        query += "&congestion_control=bbr&udp_relay_mode=native&allow_insecure=0&disable_sni=0&alpn=h3"
    elif obfs:
        password = secrets.token_hex(16)
        inbound["obfs"] = {"type": obfs, "password": password}
        # A one-port list exercises Xray's UDP mask without targeting other services.
        query += f"&obfs={obfs}&obfs-password={password}&mport={port}"
        protocol = "hy2"
    config = {
        "log": {"disabled": True}, "inbounds": [inbound],
        "outbounds": [{"type": "direct", "tag": "origin"}],
        "route": {"rules": [
            {"ip_cidr": [IP + "/32"], "port": [target.server_port], "network": "tcp",
             "action": "route", "outbound": "origin"},
            {"action": "reject"},
        ]},
    }
    with process([binary, "run", "-c", "stdin"]) as child:
        child.stdin.write(json.dumps(config).encode())
        child.stdin.close()
        deadline = time.monotonic() + 8
        while True:
            time.sleep(0.05)
            if child.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError(f"Local {protocol} server failed to start")
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
                try:
                    probe.bind((IP, port))
                except OSError:
                    break
        yield f"{protocol}://{auth}@{IP}:{port}/?{query}#Loopback"
        if child.poll() is not None:
            raise RuntimeError(f"Local {protocol} server stopped unexpectedly")


def request(port, origin, socks):
    with socket.create_connection((IP, port), timeout=6) as sock:
        path = f"http://{IP}:{origin}/test"
        if socks:
            # SOCKS5 CONNECT to the numeric loopback address, with no DNS lookup.
            with sock.makefile("rb") as reply:
                sock.sendall(b"\x05\x01\x00")
                if reply.read(2) != b"\x05\x00":
                    raise RuntimeError("SOCKS5 negotiation failed")
                sock.sendall(b"\x05\x01\x00\x01" + socket.inet_aton(IP) + struct.pack("!H", origin))
                header = reply.read(4)
                if header[:3] != b"\x05\x00\x00" or len(header) != 4:
                    raise RuntimeError("SOCKS5 CONNECT failed")
                size = {1: 4, 4: 16}.get(header[3])
                if size is None or len(reply.read(size + 2)) != size + 2:
                    raise RuntimeError("Invalid SOCKS5 endpoint")
            path = "/test"
        sock.sendall(f"GET {path} HTTP/1.1\r\nHost: {IP}:{origin}\r\nConnection: close\r\n\r\n".encode())
        with http.client.HTTPResponse(sock) as response:
            response.begin()
            return response.read(1024) if response.status == 200 else None


def exercise(client, env, directory, target, link, trusted):
    with socket.socket() as one, socket.socket() as two:
        one.bind((IP, 0))
        two.bind((IP, 0))
        socks, http = one.getsockname()[1], two.getsockname()[1]
    argv = [client, "--stdio", "--socks-port", str(socks), "--http-port", str(http)]
    if trusted:
        argv.extend(["--ca-file", str(directory / "ca.pem")])
    with process(argv, env) as child:
        child.stdin.write((link + "\n").encode())
        child.stdin.flush()
        # select() on Windows cannot wait on subprocess pipes.
        ready = queue.Queue()
        threading.Thread(target=lambda: ready.put(child.stdout.readline(4096)), daemon=True).start()
        if not ready.get(timeout=12).startswith(b"READY "):
            raise RuntimeError("Client did not start with the expected core")
        before = target.hits
        if trusted:
            for port in (http, socks):
                if request(port, target.server_port, port == socks) != target.body:
                    raise RuntimeError("Unexpected proxy response")
            if target.hits != before + 2:
                raise RuntimeError("HTTP and SOCKS did not both reach the local origin")
        else:
            try:
                body = request(http, target.server_port, False)
            except (ConnectionResetError, http.client.RemoteDisconnected):
                body = None
            if body is not None or target.hits != before:
                raise RuntimeError("The proxy accepted an untrusted server")
        child.stdin.close()
        if child.wait(timeout=6) != 0:
            raise RuntimeError("Client failed to stop on EOF")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("client", "xray", "sing_box"):
        parser.add_argument(name, type=lambda value: str(Path(value).resolve(strict=True)))
    args = parser.parse_args()
    if os.name == "nt" and not shutil.which("openssl"):
        git_bin = Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "Git/usr/bin"
        os.environ["PATH"] = str(git_bin) + os.pathsep + os.environ["PATH"]
    with tempfile.TemporaryDirectory() as temp, http.server.ThreadingHTTPServer((IP, 0), Target) as target:
        directory = Path(temp).resolve()
        certificates(directory)
        target.hits = 0
        target.body = secrets.token_bytes(256)
        worker = threading.Thread(target=target.serve_forever, daemon=True)
        worker.start()
        try:
            for protocol, obfs in (("tuic", None), ("hysteria2", None),
                                   ("hysteria2", "salamander"), ("hysteria2", "gecko")):
                # Fail immediately if the client selects the wrong binary.
                absent = str(directory / "wrong-core")
                env = dict(os.environ, XRAY_PATH=args.xray if protocol == "hysteria2" else absent,
                           SING_BOX_PATH=args.sing_box if protocol == "tuic" else absent)
                with server(args.sing_box, protocol, directory, target, obfs) as link:
                    exercise(args.client, env, directory, target, link, trusted=True)
                    if not obfs:
                        exercise(args.client, env, directory, target, link, trusted=False)
                detail = obfs + " and UDP hop" if obfs else "untrusted certificate rejection"
                print(f"{protocol}: core selection, HTTP, SOCKS5 and {detail} passed")
        finally:
            target.shutdown()
            worker.join(timeout=2)


if __name__ == "__main__":
    main()
