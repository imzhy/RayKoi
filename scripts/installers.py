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

DEB_ACTION = """Actions=Uninstall;

[Desktop Action Uninstall]
Name=Uninstall RayKoi
Name[zh_CN]=卸载 RayKoi
Name[ja]=RayKoi をアンインストール
Name[ko]=RayKoi 제거
Exec=/usr/bin/raykoi --uninstall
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
Recommends: libglib2.0-bin, gsettings-desktop-schemas, dconf-gsettings-backend | gsettings-backend, fonts-noto-cjk, libvulkan1, xdg-desktop-portal, pkexec | policykit-1, zenity
Suggests: libkf6config-bin | libkf5config-bin
Description: RayKoi desktop proxy client
 Rust and GPUI desktop application with Xray, sing-box and a private Vulkan software renderer.
""")
    (root / "DEBIAN").chmod(0o755)
    # Both control and data archives must be readable by Ubuntu 20.04's dpkg.
    desktop = root / "usr/share/applications/raykoi.desktop"
    write(desktop, DESKTOP + DEB_ACTION)
    try:
        subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "-z3", "--build",
                        root, deb], check=True, stdout=sys.stderr)
    finally:
        # The same tree may also become an AppImage, which has no dpkg entry.
        write(desktop, DESKTOP)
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
!include "nsDialogs.nsh"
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
UninstPage custom un.DataPage un.ConfirmRemoval
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

LangString CloseRayKoi ${LANG_SIMPCHINESE} "请先从系统托盘退出 RayKoi，等待代理停止后重试。"
LangString CloseRayKoi ${LANG_ENGLISH} "Quit RayKoi from the system tray and wait for the proxy to stop, then retry."

Var KeepData
Var PurgeData
LangString un.Title ${LANG_SIMPCHINESE} "卸载 RayKoi"
LangString un.Title ${LANG_ENGLISH} "Uninstall RayKoi"
LangString un.Subtitle ${LANG_SIMPCHINESE} "选择卸载后是否保留当前用户的本地数据。"
LangString un.Subtitle ${LANG_ENGLISH} "Choose whether to keep your local data after uninstalling."
LangString un.Location ${LANG_SIMPCHINESE} "将从以下位置卸载 RayKoi$\r$\n$INSTDIR"
LangString un.Location ${LANG_ENGLISH} "RayKoi will be removed from$\r$\n$INSTDIR"
LangString un.Keep ${LANG_SIMPCHINESE} "保留本地数据（节点、订阅、流量、配置等）"
LangString un.Keep ${LANG_ENGLISH} "Keep local data (nodes, subscriptions, traffic history, settings, etc.)"
LangString un.Warning ${LANG_SIMPCHINESE} "取消勾选将永久删除当前用户的 RayKoi 数据，其他安装版和便携版也会受影响。请先备份需要保留的内容。"
LangString un.Warning ${LANG_ENGLISH} "Clearing this box permanently deletes your RayKoi data, including data shared with portable copies. Back up anything you need first."
LangString un.Confirm ${LANG_SIMPCHINESE} "确定要卸载 RayKoi 并永久删除本地节点、订阅、流量记录和配置等数据吗？此操作无法撤销。"
LangString un.Confirm ${LANG_ENGLISH} "Uninstall RayKoi and permanently delete your nodes, subscriptions, traffic history, settings and other local data? This cannot be undone."
LangString un.Invalid ${LANG_SIMPCHINESE} "无法确认 RayKoi 的安装位置或程序文件，已停止卸载。"
LangString un.Invalid ${LANG_ENGLISH} "Could not verify the RayKoi installation or executable. Uninstall stopped."
LangString un.PurgeFailed ${LANG_SIMPCHINESE} "未能清除全部本地数据，已停止卸载并保留程序。请退出所有 RayKoi 实例，检查文件权限后重试。"
LangString un.PurgeFailed ${LANG_ENGLISH} "Could not remove all local data. RayKoi remains installed. Quit all copies of RayKoi, check file permissions, then retry."

Function un.DataPage
  !insertmacro MUI_HEADER_TEXT "$(un.Title)" "$(un.Subtitle)"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error failed
  ${NSD_CreateLabel} 0 0 100% 38u "$(un.Location)"
  Pop $0
  ${NSD_CreateCheckBox} 0 46u 100% 20u "$(un.Keep)"
  Pop $KeepData
  StrCmp $KeepData error failed
  ${NSD_Check} $KeepData
  ${NSD_CreateLabel} 12u 70u -12u 48u "$(un.Warning)"
  Pop $0
  nsDialogs::Show
  Return
failed:
  SetErrorLevel 1
  Quit
FunctionEnd

Function un.ConfirmRemoval
  StrCpy $PurgeData 0
  ${NSD_GetState} $KeepData $0
  StrCmp $0 ${BST_UNCHECKED} 0 keep
  MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(un.Confirm)" /SD IDNO IDYES confirmed
  Abort
confirmed:
  StrCpy $PurgeData 1
keep:
FunctionEnd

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
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\RayKoi" 0 invalid_location
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 invalid_location
  ReadRegStr $0 HKCU "${KEY}" "UninstallString"
  StrCmp $0 '"$INSTDIR\Uninstall.exe"' 0 invalid_location
  ; Reject missing files and redirected installation directories or executables.
  System::Call 'kernel32::GetFileAttributesW(w "$LOCALAPPDATA\Programs") i.r0'
  IntOp $0 $0 & 0x410
  StrCmp $0 16 0 invalid_location
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0'
  IntOp $0 $0 & 0x410
  StrCmp $0 16 0 invalid_location
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\raykoi.exe") i.r0'
  IntOp $0 $0 & 0x410
  StrCmp $0 0 0 invalid_location
  ; Check for a running copy without modifying the executable needed for cleanup.
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\raykoi.exe", i 0x40010000, i 0, p 0, i 3, i 0, p 0) p.r1'
  StrCmp $1 -1 in_use
  System::Call 'kernel32::CloseHandle(p r1)'
  IfSilent remove_program
  StrCmp $PurgeData 1 0 remove_program
  ClearErrors
  SetOutPath "$INSTDIR"
  IfErrors purge_failed
  ExecWait '"$INSTDIR\raykoi.exe" --purge-local-data' $1
  IfErrors purge_failed
  StrCmp $1 0 0 purge_failed
  SetOutPath "$TEMP"
remove_program:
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
  MessageBox MB_ICONSTOP "$(CloseRayKoi)" /SD IDOK
  Goto abort_uninstall
invalid_location:
  MessageBox MB_ICONSTOP "$(un.Invalid)" /SD IDOK
  Goto abort_uninstall
purge_failed:
  MessageBox MB_ICONSTOP "$(un.PurgeFailed)" /SD IDOK
abort_uninstall:
  SetErrorLevel 1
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
    number = r"(?:0|[1-9][0-9]*)"
    version_pattern = rf"{number}\.{number}\.{number}(?:-(?:alpha|beta)(?:\.{number})?)?"
    if not re.fullmatch(version_pattern, args.version):
        parser.error("expected a version such as 0.4.1, 0.4.1-alpha or 0.4.1-beta.2")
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
