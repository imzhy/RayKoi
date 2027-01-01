"""Offline checks for tag handling, release channels and the draft publication gate."""
from contextlib import chdir
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import release


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.enterContext(chdir(tmp.name))
        self.enterContext(patch.dict(os.environ, {
            "GITHUB_EVENT_NAME": "push", "GITHUB_REF_TYPE": "tag",
            "GITHUB_REPOSITORY": "owner/project", "GITHUB_SHA": "commit",
        }))
        Path("dist").mkdir()

    def prepare(self, tag):
        os.environ["GITHUB_REF_NAME"] = tag
        version = tag.removeprefix("v")
        fields = f'name = "raykoi"\nversion = "{version}"\n'
        Path("Cargo.toml").write_text("[package]\n" + fields)
        Path("Cargo.lock").write_text("[[package]]\n" + fields)
        manifest = Path("dist", "RayKoi-SHA256SUMS-" + version)
        with manifest.open("w") as stream:
            for suffix in release.SUFFIXES:
                path = Path("dist", f"RayKoi-{version}-{suffix}")
                path.write_text(suffix)
                print(release.digest(path), path.name, sep="  ", file=stream)
        return version

    def test_guardrails(self):
        version = self.prepare("v1.0.0-alpha")
        os.environ["GITHUB_REF_NAME"] = "v1.0.0"
        with self.assertRaises(SystemExit):
            release.project_version()
        os.environ["GITHUB_EVENT_NAME"] = "workflow_dispatch"
        self.assertEqual(release.project_version(), version)
        with self.assertRaises(SystemExit):
            release.publish(version, {})
        Path("Cargo.lock").write_text('[[package]]\nname = "raykoi"\nversion = "1.0.0"\n')
        with self.assertRaises(SystemExit):
            release.project_version()
        next(Path("dist").glob("*.zip")).write_bytes(b"tampered")
        with self.assertRaises(SystemExit):
            release.verify_packages(version)

    def exercise(self, tag, *, annotated=False, corrupt=False):
        self.prepare(tag)
        version = release.project_version()
        hashes = release.verify_packages(version)
        preview = "-" in version
        created = False
        published = False

        def github(*args):
            nonlocal created, published
            if "/git/ref/" in args[1] and annotated:
                return '{"object":{"type":"tag","sha":"annotation"}}'
            if "/git/" in args[1]:
                return '{"object":{"type":"commit","sha":"commit"}}'
            if args[:2] == ("release", "create"):
                self.assertIn("--draft", args)
                self.assertIn("--verify-tag", args)
                self.assertEqual("--prerelease" in args, preview)
                self.assertEqual(set(args[-6:]), {"dist/" + name for name in hashes})
                created = True
                return ""
            if args[:2] == ("release", "view"):
                return "123"
            self.assertTrue(created)
            self.assertEqual(args[:2], ("api", "repos/owner/project/releases/123"))
            if "PATCH" in args:
                self.assertIn("draft=false", args)
                self.assertIn("make_latest=false" if preview else "make_latest=true", args)
                published = True
                return json.dumps(dict(draft=False, prerelease=preview, html_url="verified"))
            assets = [dict(name=n, size=Path("dist", n).stat().st_size, state="uploaded",
                           digest="sha256:" + sha) for n, sha in hashes.items()]
            if corrupt:
                assets[0]["digest"] = None
            return json.dumps(dict(draft=True, tag_name=tag, prerelease=preview, assets=assets))

        with patch.object(release, "gh", github):
            if corrupt:
                with self.assertRaises(SystemExit):
                    release.publish(version, hashes)
            else:
                release.publish(version, hashes)
        self.assertEqual(published, not corrupt)

    def test_stable(self):
        self.exercise("1.0.0")

    def test_alpha(self):
        self.exercise("v1.0.0-alpha", annotated=True)

    def test_numbered_beta(self):
        self.exercise("v1.0.0-beta.2")

    def test_missing_digest_keeps_draft(self):
        self.exercise("v1.0.0", corrupt=True)


if __name__ == "__main__":
    unittest.main()
