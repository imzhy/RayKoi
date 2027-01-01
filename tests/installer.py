#!/usr/bin/env python3
"""Check Windows uninstall safeguards and compile a tiny fixture. Never run setup."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import installers


class UninstallTests(unittest.TestCase):
    section = installers.NSI.split('Section "Uninstall"', 1)[1].split("SectionEnd", 1)[0]

    def test_deletion_requires_opt_in_and_confirmation(self):
        page = installers.NSI.split("Function un.DataPage", 1)[1].split('Section "RayKoi"', 1)[0]
        self.assertIn("${NSD_Check} $KeepData", page)
        self.assertIn("StrCmp $0 ${BST_UNCHECKED} 0 keep", page)
        self.assertIn('/SD IDNO IDYES confirmed\n  Abort\nconfirmed:\n  StrCpy $PurgeData 1', page)
        self.assertEqual(installers.NSI.count("StrCpy $PurgeData 1"), 1)
        self.assertIn("IfSilent remove_program\n  StrCmp $PurgeData 1 0 remove_program", self.section)

    def test_cleanup_is_fail_closed(self):
        self.assertEqual(installers.NSI.count("--purge-local-data"), 1)
        before, after = self.section.split(r"""ExecWait '"$INSTDIR\raykoi.exe" --purge-local-data' $1""")
        self.assertIn(r'StrCmp $INSTDIR "$LOCALAPPDATA\Programs\RayKoi" 0 invalid_location', before)
        self.assertIn(r'ReadRegStr $0 HKCU "${KEY}" "InstallLocation"', before)
        self.assertIn(r'CreateFileW(w "$INSTDIR\raykoi.exe"', before)
        self.assertIn("StrCmp $1 -1 in_use", before)
        self.assertNotRegex(before, r"(?m)^\s*(Delete|RMDir)")
        checks, removal = after.split("remove_program:", 1)
        self.assertIn("IfErrors purge_failed\n  StrCmp $1 0 0 purge_failed", checks)
        self.assertIn(r'Delete "$INSTDIR\raykoi.exe"', removal)
        self.assertIn("Abort", after.split("purge_failed:", 1)[1])
        self.assertNotRegex(self.section, r"(?i)RMDir\s+/r")

    @unittest.skipUnless(shutil.which("makensis"), "NSIS is required to compile the fixture")
    def test_compile(self):
        def dummy_payload(name, folder, windows):
            files = [Path("raykoi.exe"), Path("nested/readme.txt")]
            for path in files:
                installers.write(folder / path, b"fixture")
            return files

        with tempfile.TemporaryDirectory() as tmp, patch.object(installers, "unpack", dummy_payload):
            setup = installers.windows(Path(tmp), "1.2.3-beta.2")
            with setup.open("rb") as stream:
                self.assertEqual(stream.read(2), b"MZ")

    @unittest.skipUnless(shutil.which("dpkg-deb"), "dpkg-deb is required to build the fixture")
    def test_only_deb_registers_uninstall_action(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "root"
            desktop = Path("usr/share/applications/raykoi.desktop")
            installers.write(root / desktop, installers.DESKTOP)
            deb = Path(tmp) / "raykoi.deb"
            installers.build_deb(root, "1.2.3-beta.2", deb)
            subprocess.run(["dpkg-deb", "--extract", deb, Path(tmp) / "result"], check=True)
            entry = (Path(tmp) / "result" / desktop).read_text()
            self.assertIn("Actions=Uninstall;", entry)
            self.assertIn("Exec=/usr/bin/raykoi --uninstall", entry)
            self.assertNotIn("--uninstall", (root / desktop).read_text())


if __name__ == "__main__":
    unittest.main()
