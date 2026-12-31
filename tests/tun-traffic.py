#!/usr/bin/env python3
"""Exercise both TUN cores inside an isolated Linux network namespace.

Requires an offline test container with /dev/net/tun, NET_ADMIN, NET_RAW,
iproute2 and a dummy default route on labnet. Never run on the host.
"""

import argparse
import json
from pathlib import Path
import socket
import subprocess as sp
import sys
import time


def check_lab():
    interfaces = json.loads(sp.check_output(["ip", "-j", "-d", "link", "show"]))
    by_name = {i["ifname"]: i for i in interfaces}
    if (not Path("/.dockerenv").exists() or set(by_name) != {"lo", "labnet"}
            or by_name["labnet"]["linkinfo"]["info_kind"] != "dummy"):
        raise RuntimeError("Requires an isolated Docker network with only lo and dummy labnet")


def run(client, mode, sing_box=False):
    check_lab()
    label = "sing-box" if sing_box else "Xray"
    link = ("tuic://00112233-4455-4677-8899-aabbccddeeff:test@10.42.33.2:442?sni=test.invalid"
            if sing_box else
            "vless://00112233-4455-4677-8899-aabbccddeeff@10.42.33.2:442?security=tls&sni=test.invalid")
    req = dict(link=link if mode != "Direct" else "", socks=18180, http=18181,
               rules=dict(mode=mode, direct="192.0.2.8", blocked="192.0.2.9",
                          proxy="test.example.org,203.0.113.7,192.0.2.7,2001:db8::12",
                          lan=True, dns="", internal_dns=""))
    wire = json.dumps(req).encode()
    with sp.Popen([client, "--tun-helper"], stdin=sp.PIPE, stdout=sp.PIPE) as helper:
        def send(data):
            helper.stdin.write(data)
            helper.stdin.flush()

        def number():
            data = helper.stdout.read(4)
            assert len(data) == 4, f"{label} helper stopped"
            return int.from_bytes(data, "little")

        def sample():
            send(b"\x02")
            size = number()
            assert 0 < size <= 2 * 1024 * 1024
            data = helper.stdout.read(size)
            assert b"private" not in data
            return json.loads(data)

        try:
            assert helper.stdout.read(1) == b"\x01"
            send(len(wire).to_bytes(4, "little") + wire)
            assert number() > 0
            adapter = Path("/sys/class/net") / f"raykoi{helper.pid}"
            assert adapter.exists()
            time.sleep(0.4)
            first = sample()
            # Only documentation addresses are used. The core answers the
            # local TCP handshake without needing a reachable upstream.
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp, \
                    socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as udp6, \
                    socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as direct, \
                    socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as blocked, \
                    socket.create_connection(("127.0.0.1", req["http"]), timeout=3) as proxied_http, \
                    socket.create_connection(("127.0.0.1", req["http"]), timeout=3) as direct_http, \
                    socket.socket() as tcp:
                # Exercise the desktop relay's private ports simultaneously.
                # Only route decisions, never these bytes, belong in the helper reply.
                for stream, ip in [(proxied_http, "192.0.2.7"), (direct_http, "192.0.2.8")]:
                    stream.sendall(f"CONNECT {ip}:443 HTTP/1.1\r\nHost: {ip}:443\r\n\r\n".encode())
                udp.sendto(b"test packet", ("192.0.2.7", 443))
                udp6.sendto(b"test6", ("2001:db8::12", 123))
                direct.sendto(b"a" * 1000, ("192.0.2.8", 443))
                blocked.sendto(b"b" * 1000, ("192.0.2.9", 443))
                tcp.settimeout(3)
                tcp.connect(("203.0.113.7", 80))
                tcp.sendall(b"GET /private HTTP/1.1\r\nHost: test.example.org\r\n\r\n")
                # Packet observation and the core's route pipe are asynchronous.
                # Accumulate each delta exactly once while waiting for both.
                apps, sites, local = {}, {}, {}
                expected = {"192.0.2.7", "2001:db8::12", "test.example.org"}
                if mode == "Proxy":
                    expected.update(("192.0.2.8", "192.0.2.9"))
                until = time.monotonic() + 5
                time.sleep(0.6)
                while True:
                    after = sample()
                    for group, bucket in [("apps", apps), ("sites", sites)]:
                        for key, delta in after["usage"][group].items():
                            counts = bucket.setdefault(key, [0, 0])
                            counts[0] += delta[0]
                            counts[1] += delta[1]
                    local.update((k["Http"], v) for k, v in after.get("local", []))
                    if mode == "Direct" or (expected.issubset(sites) and len(local) == 2):
                        break
                    if time.monotonic() >= until:
                        raise AssertionError((label, mode, sites, local))
                    time.sleep(0.1)
                if mode == "Direct":
                    assert after["up"] == after["down"] == 0 and not apps and not sites, after
                    assert not after.get("local")
                else:
                    assert local == {proxied_http.getsockname()[1]: True,
                                     direct_http.getsockname()[1]: mode == "Proxy"}, local
                    if mode == "Proxy":
                        # Global proxy ignores the split rules. The same packets
                        # must now count, with no extra copies from the relay.
                        assert sites["192.0.2.8"] == sites["192.0.2.9"] == [1028, 0], sites
                    assert set(sites) == expected, sites
                    assert sites["192.0.2.7"] == [39, 0], sites
                    assert sites["2001:db8::12"] == [53, 0], sites
                    assert min(sites["test.example.org"]) > 0, sites
                    assert "sing-box" not in apps
                    app = apps[Path(sys.executable).resolve().name]
                    for i, key in enumerate(("up", "down")):
                        assert 0 < app[i] == sum(row[i] for row in sites.values())
                        assert app[i] == after[key] - first[key]
                next_sample = sample()
                assert "192.0.2.7" not in next_sample["usage"]["sites"]
                assert not next_sample.get("local")
        finally:
            helper.stdin.close()
            helper.wait(timeout=8)
        assert helper.returncode == 0 and not adapter.exists()
        print(f"PASS {label} TUN {mode}, TCP, UDP, IPv4, IPv6, app, host, accounting and cleanup")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    args = parser.parse_args()
    run(args.client.resolve(), "Direct")
    for engine in (False, True):
        run(args.client.resolve(), "Rules", engine)
        run(args.client.resolve(), "Proxy", engine)
