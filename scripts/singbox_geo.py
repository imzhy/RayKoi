"""Generate sing-box's local China rules from the same pinned Xray datasets."""
import ipaddress
import json
from pathlib import Path


# Xray common/geodata/geodat.proto uses only varints and length-delimited
# fields here. Keep the packaging step independent of protoc and pip.
def fields(data):
    pos = 0

    def varint():
        nonlocal pos
        value = 0
        for shift in range(0, 64, 7):
            if pos >= len(data):
                break
            byte = data[pos]
            pos += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value
        raise ValueError("Invalid geodata varint")

    while pos < len(data):
        number, wire = divmod(varint(), 8)
        if wire == 0:
            yield number, varint()
        elif wire == 2:
            size = varint()
            if size > len(data) - pos:
                raise ValueError("Truncated geodata")
            yield number, data[pos:pos + size]
            pos += size
        else:
            raise ValueError("Unexpected geodata encoding")


def china(path):
    for number, entry in fields(path.read_bytes()):
        if number != 1:
            continue
        code = next((v for k, v in fields(entry) if k == 1), b"")
        if code.upper() == b"CN":
            for key, value in fields(entry):
                if key == 2:
                    yield dict(fields(value))
                elif key == 3 and value:
                    raise ValueError("Unsupported reverse IP rule")
            return
    raise ValueError(f"CN missing from {path}")


def generate(directory):
    ips = [str(ipaddress.ip_network((row[1], row.get(2, 0))))
           for row in china(directory / "geoip.dat")]
    domains = {}
    kinds = ("domain_keyword", "domain_regex", "domain_suffix", "domain")
    for row in china(directory / "geosite.dat"):
        key = kinds[row.get(1, 0)]
        domains.setdefault(key, []).append(row[2].decode("utf-8"))
    if not ips or not domains:
        raise ValueError("Empty China rules")
    for name, rule in [("geoip", {"ip_cidr": ips}), ("geosite", domains)]:
        data = json.dumps({"version": 3, "rules": [rule]}, sort_keys=True, separators=(",", ":"))
        (directory / f"{name}-cn.json").write_bytes(data.encode("utf-8"))


if __name__ == "__main__":
    generate(Path(__file__).resolve().parents[1] / ".runtime" / "assets")
