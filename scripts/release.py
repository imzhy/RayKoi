#!/usr/bin/env python3
"""Validate release inputs and publish a verified draft in GitHub Actions (Python 3.11+)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib


NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION = rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(?:alpha|beta)(?:\.{NUMBER})?)?"
SUFFIXES = ("linux-x64.tar.gz", "linux-x64.deb", "linux-x64.AppImage",
            "windows-x64.zip", "windows-x64-setup.exe")


def project_version():
    package = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]
    version = package["version"]
    if not re.fullmatch(VERSION, version):
        raise SystemExit(f"Unsupported release version: {version}")
    lock = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))
    versions = [p["version"] for p in lock["package"] if p["name"] == package["name"]]
    if versions != [version]:
        raise SystemExit("Cargo.lock does not match Cargo.toml")
    if os.environ.get("GITHUB_EVENT_NAME") == "push":
        tag = os.environ["GITHUB_REF_NAME"]
        if tag not in (version, f"v{version}"):
            raise SystemExit(f"Tag {tag!r} does not match Cargo.toml ({version})")
    return version


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_packages(version, dist=Path("dist")):
    manifest = dist / f"RayKoi-SHA256SUMS-{version}"
    packages = [dist / f"RayKoi-{version}-{suffix}" for suffix in SUFFIXES]
    hashes = {}
    for path in packages:
        if not path.is_file() or not path.stat().st_size:
            raise SystemExit(f"Missing or empty package: {path}")
        hashes[path.name] = digest(path)
    expected = sorted(f"{sha}  {name}" for name, sha in hashes.items())
    if sorted(manifest.read_text(encoding="ascii").splitlines()) != expected:
        raise SystemExit("SHA-256 manifest does not match the five packages")
    hashes[manifest.name] = digest(manifest)
    return hashes


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True).strip()


def publish(version, hashes):
    if os.environ.get("GITHUB_EVENT_NAME") != "push" or os.environ.get("GITHUB_REF_TYPE") != "tag":
        raise SystemExit("Only tag pushes may publish a release")
    tag = os.environ["GITHUB_REF_NAME"]
    repo = os.environ["GITHUB_REPOSITORY"]
    api = f"repos/{repo}"
    number, _, channel = version.partition("-")
    title = f"RayKoi {number}"
    if channel:
        title += " " + channel.capitalize().replace(".", " ")

    def check_tag():
        # Annotated tags point to a tag object, lightweight tags to the commit.
        obj = json.loads(gh("api", f"{api}/git/ref/tags/{tag}"))["object"]
        if obj["type"] == "tag":
            obj = json.loads(gh("api", f"{api}/git/tags/{obj['sha']}"))["object"]
        if obj["type"] != "commit" or obj["sha"] != os.environ["GITHUB_SHA"]:
            raise SystemExit("Remote tag no longer matches the build commit")

    check_tag()
    flags = ["--prerelease"] if channel else []
    # No --clobber. An existing release must never be replaced by a rerun.
    gh("release", "create", tag, "--repo", repo, "--verify-tag", "--draft",
       "--title", title, "--generate-notes", *flags, *[f"dist/{name}" for name in hashes])
    release_id = gh("release", "view", tag, "--repo", repo, "--json", "databaseId",
                    "--jq", ".databaseId")
    endpoint = f"{api}/releases/{release_id}"
    draft = json.loads(gh("api", endpoint))
    if not draft["draft"] or draft["tag_name"] != tag or draft["prerelease"] != bool(channel):
        raise SystemExit("Unexpected draft metadata")
    assets = draft["assets"]
    if len(assets) != len(hashes) or {a["name"] for a in assets} != hashes.keys():
        raise SystemExit("Incomplete or unexpected release assets")
    for asset in assets:
        name = asset["name"]
        if (asset["state"] != "uploaded" or asset["size"] != (Path("dist") / name).stat().st_size
                or asset.get("digest") != "sha256:" + hashes[name]):
            raise SystemExit(f"Remote verification failed for {name}")
    check_tag()
    latest = "false" if channel else "true"
    result = json.loads(gh("api", endpoint, "--method", "PATCH", "-F", "draft=false",
                           "-f", f"make_latest={latest}"))
    if result["draft"] or result["prerelease"] != bool(channel):
        raise SystemExit("Unexpected publication status")
    print(result["html_url"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["version", "check", "publish"])
    command = parser.parse_args().command
    version = project_version()
    if command == "version":
        print(version)
        return
    hashes = verify_packages(version)
    print("Verified all five packages and the SHA-256 manifest")
    if command == "publish":
        publish(version, hashes)


if __name__ == "__main__":
    main()
