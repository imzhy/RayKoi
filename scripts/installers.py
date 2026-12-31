#!/usr/bin/env python3
"""Build Linux DEB, AppImage and per-user Windows setup from RayKoi's archives."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

if __package__:
    from . import sing_box
    from .bundle_linux import sha256, verify_runtime
    from .package import LINUX_GLIBC, check_linux_binaries
else:
    import sing_box
    from bundle_linux import sha256, verify_runtime
    from package import LINUX_GLIBC, check_linux_binaries


ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
RUNTIME = ROOT / ".runtime" / "assets" / "runtime-x86_64"
RUNTIME_SHA256 = "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"
DESKTOP = """[Desktop Entry]
Type=Application
Name=RayKoi
GenericName=Proxy Client
GenericName[zh_CN]=代理客户端
Exec=raykoi
Icon=raykoi
Terminal=false
Categories=Network;
"""


def write(path, data, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data.encode("utf-8") if isinstance(data, str) else data)
    path.chmod(mode)


def unpack(name, folder, windows):
    """Copy only regular files with predictable relative paths, also safe for NSIS."""
    files = []
    names = set()

    def copy(filename, stream):
        parts = filename.split("/")
        if len(parts) < 2 or parts[0] != name or not all(
            re.fullmatch(r"[\w.+ -]+", part) and not part.endswith((" ", "."))
            for part in parts[1:]
        ):
            raise ValueError(f"Unsafe archive path: {filename}")
        rel = Path(*parts[1:])
        if str(rel).casefold() in names:
            raise ValueError(f"Duplicate archive path: {filename}")
        names.add(str(rel).casefold())
        files.append(rel)
        target = folder / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        with stream, target.open("xb") as out:
            shutil.copyfileobj(stream, out)
        target.chmod(0o755 if str(rel) in ("xray", "sing-box", "raykoi") else 0o644)

    if windows:
        with zipfile.ZipFile(DIST / (name + ".zip")) as archive:
            for item in archive.infolist():
                if item.is_dir():
                    continue
                if stat.S_ISLNK(item.external_attr >> 16):
                    raise ValueError(f"Unexpected symlink: {item.filename}")
                copy(item.filename, archive.open(item))
    else:
        with tarfile.open(DIST / (name + ".tar.gz"), "r:gz") as archive:
            for item in archive:
                if item.isdir():
                    continue
                if not item.isfile():
                    raise ValueError(f"Unexpected archive member: {item.name}")
                copy(item.name, archive.extractfile(item))
    ext = ".exe" if windows else ""
    for entry in ("raykoi" + ext, "xray" + ext, "sing-box" + ext, sing_box.LICENSE,
                  "geoip.dat", "geosite.dat", "geoip-cn.json", "geosite-cn.json"):
        if Path(entry) not in files or not (folder / entry).stat().st_size:
            raise ValueError(f"Missing or empty payload file: {entry}")
    sing_box.verify("windows" if windows else "linux", folder)
    if (folder / "LICENSE").read_text(encoding="utf-8") != (ROOT / "LICENSE").read_text(encoding="utf-8"):
        raise ValueError("RayKoi license does not match the source tree")
    return sorted(files)


def linux(work, version, *, deb, appimage):
    name = f"RayKoi-{version}-linux-x64"
    root = work / "linux"
    payload = root / "usr/lib/raykoi"
    unpack(name, payload, False)
    libraries = verify_runtime(payload / "runtime")
    check_linux_binaries(payload / "raykoi", payload / "xray", payload / "sing-box", *libraries)
    (root / "usr/bin").mkdir(parents=True)
    (root / "usr/bin/raykoi").symlink_to("../lib/raykoi/raykoi")
    write(root / "usr/share/applications/raykoi.desktop", DESKTOP)
    icon = "usr/share/icons/hicolor/256x256/apps/raykoi.png"
    write(root / icon, (ROOT / "assets/raykoi-256.png").read_bytes())
    for folder in root.rglob("*"):
        if not folder.is_symlink() and folder.is_dir():
            folder.chmod(0o755)
    root.chmod(0o755)

    outputs = []
    if deb:
        path = work / (name + ".deb")
        build_deb(root, version, path)
        outputs.append(path)
    if appimage:
        path = work / (name + ".AppImage")
        build_appimage(root, icon, path)
        outputs.append(path)
    return outputs


def build_deb(root, version, deb):
    libc = ".".join(map(str, LINUX_GLIBC))
    # dpkg sorts 0.4.1~alpha before 0.4.1. Keep the SemVer spelling in asset names.
    deb_version = version.replace("-", "~", 1)
    size = sum((p.stat().st_size + 1023) // 1024 for p in root.rglob("*")
               if not p.is_symlink() and p.is_file())
    write(root / "DEBIAN/control", f"""Package: raykoi
Version: {deb_version}
Architecture: amd64
Section: net
Priority: optional
Maintainer: RayKoi contributors <raykoi@example.invalid>
Installed-Size: {size}
Depends: libc6 (>= {libc}), libgcc-s1, libstdc++6, libxcb1, libxkbcommon-x11-0, libfontconfig1, libdrm2, libegl1, libwayland-client0, libglib2.0-0t64 | libglib2.0-0, ca-certificates
Recommends: libglib2.0-bin, gsettings-desktop-schemas, dconf-gsettings-backend | gsettings-backend, fonts-noto-cjk, libvulkan1, xdg-desktop-portal, pkexec | policykit-1
Suggests: libkf6config-bin | libkf5config-bin
Description: RayKoi desktop proxy client
 Rust and GPUI desktop application with Xray, sing-box and a private Vulkan software renderer.
""")
    (root / "DEBIAN").chmod(0o755)
    # Both control and data archives must be readable by Ubuntu 20.04's dpkg.
    subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "-z3", "--build",
                    root, deb], check=True, stdout=sys.stderr)
    (root / "DEBIAN/control").unlink()
    (root / "DEBIAN").rmdir()


def build_appimage(root, icon, app):
    # AppRun resolves to the real executable so both cores and their data files are
    # siblings of current_exe(). APPIMAGE stays available to login launch.
    (root / "AppRun").symlink_to("usr/lib/raykoi/raykoi")
    (root / "raykoi.desktop").symlink_to("usr/share/applications/raykoi.desktop")
    (root / "raykoi.png").symlink_to(icon)
    (root / ".DirIcon").symlink_to("raykoi.png")
    runtime = RUNTIME.read_bytes()
    if hashlib.sha256(runtime).hexdigest() != RUNTIME_SHA256:
        raise ValueError("Unexpected AppImage runtime, run scripts/fetch-assets.py")
    fs = app.parent / "root.squashfs"
    subprocess.run(["mksquashfs", root, fs, "-noappend", "-all-root", "-no-progress",
                    "-comp", "gzip", "-processors", "2"], check=True, stdout=sys.stderr)
    with app.open("wb") as dest, fs.open("rb") as data:
        dest.write(runtime)
        shutil.copyfileobj(data, dest)
    app.chmod(0o755)


def windows(work, version):
    name = f"RayKoi-{version}-windows-x64"
    payload = work / "payload"
    files = unpack(name, payload, True)
    if any(str(p).casefold() in ("uninstall.exe", "raykoi.ico") for p in files):
        raise ValueError("Archive contains installer-reserved file names")
    write(payload / "raykoi.ico", (ROOT / "assets/raykoi.ico").read_bytes())
    files.append(Path("raykoi.ico"))
    install, remove = [], []
    dirs = set()
    for path in files:
        win = str(path).replace("/", "\\")
        subdir = str(path.parent).replace("/", "\\")
        folder = "$INSTDIR" if subdir == "." else "$INSTDIR\\" + subdir
        install.extend([f'SetOutPath "{folder}"', f'File "payload/{path}"'])
        if win.lower() != "raykoi.exe":  # handled before touching any other file
            remove.append(f'Delete "$INSTDIR\\{win}"')
        for parent in path.parents:
            if str(parent) != ".":
                dirs.add(str(parent).replace("/", "\\"))
    for folder in sorted(dirs, reverse=True):
        remove.append(f'RMDir "$INSTDIR\\{folder}"')
    size = sum((payload / path).stat().st_size for path in files) // 1024
    # The fixed Windows resource requires four numbers, even for a prerelease.
    numeric = version.partition("-")[0] + ".0"
    script = (NSI.replace("@VERSION@", version).replace("@NUMERIC_VERSION@", numeric)
              .replace("@SIZE@", str(size))
              .replace("@FILES@", "\n".join(install)).replace("@DELETE@", "\n".join(remove)))
    write(work / "setup.nsi", script.encode("utf-8-sig"))
    subprocess.run(["makensis", "-V2", "setup.nsi"], cwd=work, check=True, stdout=sys.stderr)
    setup = work / (name + "-setup.exe")
    if not setup.is_file():
        raise RuntimeError("NSIS did not produce the installer")
    return setup


NSI = r'''
Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\RayKoi"
!define MUI_ICON "payload/raykoi.ico"
!define MUI_UNICON "payload/raykoi.ico"
Name "RayKoi @VERSION@"
OutFile "RayKoi-@VERSION@-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\RayKoi"
SetCompressor /SOLID lzma
SetCompressorDictSize 16
VIProductVersion "@NUMERIC_VERSION@"
VIAddVersionKey "ProductName" "RayKoi"
VIAddVersionKey "ProductVersion" "@VERSION@"
VIAddVersionKey "FileDescription" "RayKoi Setup"
VIAddVersionKey "FileVersion" "@VERSION@"
VIAddVersionKey "LegalCopyright" "RayKoi contributors"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\raykoi.exe"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

LangString CloseRayKoi ${LANG_SIMPCHINESE} "请先从系统托盘退出 RayKoi，等待代理停止后重试。"
LangString CloseRayKoi ${LANG_ENGLISH} "Quit RayKoi from the system tray and wait for the proxy to stop, then retry."

Section "RayKoi"
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\RayKoi"
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "RayKoi requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCmp $0 "$INSTDIR" ready
  StrCmp $0 "" 0 conflict
  IfFileExists "$INSTDIR\*.*" conflict ready
conflict:
  MessageBox MB_ICONSTOP "RayKoi installation path already in use: $INSTDIR" /SD IDOK
  Abort
ready:
  ; The updater may still be restoring the system proxy or stopping TUN.
  ; Check for a locked executable before overwriting any payload file.
  IfFileExists "$INSTDIR\raykoi.exe" 0 install_files
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\raykoi.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r1'
  StrCmp $1 -1 0 unlocked
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(CloseRayKoi)" /SD IDCANCEL IDRETRY ready
  Abort
unlocked:
  System::Call 'kernel32::CloseHandle(p r1)'
install_files:
  SetOverwrite on
@FILES@
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfFileExists "$SMPROGRAMS\RayKoi.lnk" menu_done
  CreateShortcut "$SMPROGRAMS\RayKoi.lnk" "$INSTDIR\raykoi.exe" "" "$INSTDIR\raykoi.ico"
  WriteRegDWORD HKCU "${KEY}" "CreatedMenuLink" 1
menu_done:
  IfFileExists "$DESKTOP\RayKoi.lnk" desktop_done
  CreateShortcut "$DESKTOP\RayKoi.lnk" "$INSTDIR\raykoi.exe" "" "$INSTDIR\raykoi.ico"
  WriteRegDWORD HKCU "${KEY}" "CreatedDesktopLink" 1
desktop_done:
  WriteRegStr HKCU "${KEY}" "DisplayName" "RayKoi"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "@VERSION@"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\raykoi.ico"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" @SIZE@
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\RayKoi" 0 abort_uninstall
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 abort_uninstall
  ; Stop if the GUI is in use. Never delete profiles or sweep directories.
  ClearErrors
  Delete "$INSTDIR\raykoi.exe"
  IfErrors in_use
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "RayKoi"
  StrCmp $0 '"$INSTDIR\raykoi.exe"' 0 skip_login
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "RayKoi"
skip_login:
  ReadRegDWORD $0 HKCU "${KEY}" "CreatedDesktopLink"
  StrCmp $0 "1" 0 skip_desktop
  Delete "$DESKTOP\RayKoi.lnk"
skip_desktop:
  ReadRegDWORD $0 HKCU "${KEY}" "CreatedMenuLink"
  StrCmp $0 "1" 0 skip_menu
  Delete "$SMPROGRAMS\RayKoi.lnk"
skip_menu:
@DELETE@
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${KEY}"
  Goto done
in_use:
  MessageBox MB_ICONSTOP "Please quit RayKoi from the system tray and retry." /SD IDOK
abort_uninstall:
  Abort
done:
SectionEnd
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--only", choices=("linux", "windows", "appimage"),
                        help="Build only the Linux DEB, Windows setup, or standalone AppImage")
    parser.add_argument("--appimage", action="store_true", help="Also build the optional AppImage")
    args = parser.parse_args()
    if args.appimage and args.only in ("windows", "appimage"):
        parser.error("--appimage is for adding an AppImage to a DEB build")
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}(?:-alpha)?", args.version):
        parser.error("expected a version such as 0.4.1 or 0.4.1-alpha")
    # Stage on a native Linux filesystem even if dist is a host bind mount.
    # Only copy finished artifacts back to the shared directory.
    with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory(dir=DIST) as stage:
        work = Path(tmp)
        archives = []
        outputs = []
        if args.only != "windows":
            archives.append(DIST / f"RayKoi-{args.version}-linux-x64.tar.gz")
            outputs.extend(linux(work, args.version, deb=args.only != "appimage",
                                 appimage=args.appimage or args.only == "appimage"))
        if args.only in (None, "windows"):
            archives.append(DIST / f"RayKoi-{args.version}-windows-x64.zip")
            outputs.append(windows(work, args.version))
        for output in outputs:
            staged = Path(stage) / output.name
            shutil.copy(output, staged)
            staged.replace(DIST / output.name)
        for path in archives + [DIST / output.name for output in outputs]:
            print(f"{sha256(path)}  {path.name}")


if __name__ == "__main__":
    main()
