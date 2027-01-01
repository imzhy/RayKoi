//! Prepare the upgrade in a separate process. The GUI stays open on a failed
//! preflight and shuts down normally (including TUN and proxy restoration)
//! before any locked Windows files or portable executables are replaced.
use super::{Verified, portable, release, suffix_for};
use crate::{Ports, store};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
};
#[cfg(windows)]
use std::{fs, path::Path};

#[derive(serde::Serialize, serde::Deserialize)]
struct Request {
    pid: u32,
    package: Verified,
    socks: u16,
    http: u16,
}

#[cfg(windows)]
fn helper() -> Result<PathBuf> {
    // The running helper must not lock the file NSIS is about to replace.
    let dir = store::directory()?.join("updates");
    let path = dir.join("raykoi-updater.exe");
    let mut copy = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut fs::File::open(env::current_exe()?)?, &mut copy)?;
    copy.as_file().sync_all()?;
    copy.persist(&path)?;
    Ok(path)
}

impl Verified {
    pub fn install(&self, ports: Ports) -> Result<()> {
        #[cfg(windows)]
        let program = helper()?;
        #[cfg(target_os = "linux")]
        let program = env::current_exe()?;
        let mut child = Command::new(program)
            .arg("--apply-update")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("无法启动升级程序")?;
        let request = Request {
            pid: std::process::id(),
            package: Verified {
                path: self.path.clone(),
                digest: self.digest,
            },
            socks: ports.socks,
            http: ports.http,
        };
        serde_json::to_writer(child.stdin.take().unwrap(), &request)?;
        let mut response = String::new();
        io::BufReader::new(child.stdout.take().unwrap())
            .take(8192)
            .read_line(&mut response)?;
        if response.trim() != "READY" {
            let _ = child.wait();
            anyhow::bail!("更新准备失败 {}", response.trim());
        }
        Ok(())
    }
}

#[cfg(windows)]
struct Parent(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Parent {
    fn open(pid: u32) -> Result<(Self, PathBuf)> {
        use std::os::windows::{ffi::OsStringExt, io::FromRawHandle};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            QueryFullProcessImageNameW,
        };
        // SAFETY: no inherited handles, the process is only queried and waited on.
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        ensure!(!handle.is_null(), "无法等待 RayKoi 退出");
        // SAFETY: the non-null handle is newly owned and kept alive by Parent.
        let parent = Self(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) });
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        // SAFETY: len is the capacity in UTF-16 units of the live output buffer.
        ensure!(
            unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } != 0,
            "无法定位 RayKoi"
        );
        Ok((
            parent,
            std::ffi::OsString::from_wide(&buf[..len as usize]).into(),
        ))
    }

    fn wait(&self) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
        };
        // SAFETY: the handle remains owned until the wait has completed.
        ensure!(
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), 60000) } == WAIT_OBJECT_0,
            "等待 RayKoi 退出超时"
        );
        Ok(())
    }
}

#[cfg(target_os = "linux")]
struct Parent(u32);

#[cfg(target_os = "linux")]
impl Parent {
    fn open(pid: u32) -> Result<(Self, PathBuf)> {
        // SAFETY: getppid has no preconditions.
        ensure!(pid == unsafe { libc::getppid() } as u32, "升级请求已过期");
        Ok((Self(pid), env::current_exe()?))
    }

    fn wait(&self) -> Result<()> {
        for _ in 0..600 {
            // SAFETY: getppid has no preconditions. Reparenting follows exit.
            if unsafe { libc::getppid() } as u32 != self.0 {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        anyhow::bail!("等待 RayKoi 退出超时")
    }
}

enum Install {
    Portable(tempfile::TempDir),
    #[cfg(windows)]
    Setup(fs::File),
    #[cfg(target_os = "linux")]
    Installed,
}

// NSIS writes these English Unicode string resources for every installer,
// including the full prerelease suffix. A renamed executable is not enough.
#[cfg(windows)]
fn check_setup(path: &Path, version: &semver::Version) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: path is NUL terminated and lives through both calls.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
    ensure!((1..=1024 * 1024).contains(&size), "安装程序版本信息无效");
    let mut info = vec![0u8; size as usize];
    // SAFETY: the destination holds exactly size bytes.
    ensure!(
        unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, info.as_mut_ptr().cast()) } != 0,
        "无法读取安装程序版本"
    );
    let version = version.to_string();
    for (key, value) in [
        ("ProductName", "RayKoi"),
        ("FileDescription", "RayKoi Setup"),
        ("FileVersion", version.as_str()),
    ] {
        let field: Vec<_> = format!(r"\StringFileInfo\040904b0\{key}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut start = ptr::null_mut();
        let mut len = 0;
        // SAFETY: info is the live version block. Both out parameters are writable.
        ensure!(
            unsafe { VerQueryValueW(info.as_ptr().cast(), field.as_ptr(), &mut start, &mut len) }
                != 0,
            "缺少安装程序字段 {key}"
        );
        let bytes: Vec<_> = value
            .encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let offset = (start as usize).wrapping_sub(info.as_ptr() as usize);
        ensure!(
            len as usize * 2 == bytes.len()
                && info.get(offset..).is_some_and(|s| s.starts_with(&bytes)),
            "安装程序名称或版本不匹配"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_deb(file: &Verified, version: &semver::Version) -> Result<()> {
    use std::os::fd::AsRawFd;
    // Both dpkg processes must read the same verified bytes, even if the
    // downloaded file is replaced while the authorization dialog is open.
    let mut copy = tempfile::tempfile_in(file.path.parent().context("安装包目录无效")?)?;
    file.verify(&mut copy)?;
    let archive = format!("/proc/{}/fd/{}", std::process::id(), copy.as_raw_fd());
    let info = Command::new("/usr/bin/dpkg-deb")
        .arg("--field")
        .arg(&archive)
        .args(["Package", "Architecture", "Version"])
        .output()?;
    let fields = std::str::from_utf8(&info.stdout)?;
    let expected = format!("Version: {}", version.to_string().replacen('-', "~", 1));
    ensure!(
        info.status.success()
            && ["Package: raykoi", "Architecture: amd64", expected.as_str()]
                .iter()
                .all(|field| fields.lines().any(|line| line == *field)),
        "DEB 软件包名称、架构或版本不匹配"
    );
    // Keep RayKoi running if the user declines the desktop authorization prompt.
    let status = Command::new("/usr/bin/pkexec")
        .args(["/usr/bin/dpkg", "--install"])
        .arg(&archive)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .context("无法启动 pkexec")?;
    ensure!(status.success(), "安装 DEB 失败或授权已取消");
    Ok(())
}

fn prepare(request: &Request) -> Result<(Parent, PathBuf, Install)> {
    let (parent, exe) = Parent::open(request.pid)?;
    let package = &request.package;
    let dir = store::directory()?.join("updates").canonicalize()?;
    ensure!(
        package.path.canonicalize()?.parent() == Some(dir.as_path()),
        "安装包路径无效"
    );
    let suffix = suffix_for(&exe).context("不支持当前平台")?;
    let name = package
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .context("安装包名称无效")?;
    let version = release::package_version(
        name,
        suffix,
        &semver::Version::parse(env!("CARGO_PKG_VERSION"))?,
    )?;
    match suffix {
        #[cfg(windows)]
        "windows-x64-setup.exe" => {
            let guard = package.verify(io::sink())?;
            check_setup(&package.path, &version)?;
            Ok((parent, exe, Install::Setup(guard)))
        }
        #[cfg(target_os = "linux")]
        "linux-x64.deb" => {
            install_deb(package, &version)?;
            Ok((parent, exe, Install::Installed))
        }
        #[cfg(target_os = "linux")]
        "linux-x64.AppImage" => {
            let image = super::app_image(&exe).context("找不到 AppImage")?;
            package.replace_image(&image)?;
            Ok((parent, image, Install::Installed))
        }
        "windows-x64.zip" | "linux-x64.tar.gz" => {
            let target = exe.parent().context("无法定位便携版目录")?;
            ensure!(
                exe.file_name()
                    == Some(std::ffi::OsStr::new(if cfg!(windows) {
                        "raykoi.exe"
                    } else {
                        "raykoi"
                    })),
                "请保留 RayKoi 原始程序名"
            );
            let staged = package.unpack(target)?;
            portable::validate(staged.path(), target)?;
            Ok((parent, exe, Install::Portable(staged)))
        }
        _ => anyhow::bail!("不支持的安装包"),
    }
}

pub(crate) fn apply_update() -> Result<()> {
    let request: Request = serde_json::from_reader(io::stdin().lock().take(64 * 1024))?;
    let (parent, exe, action) = match prepare(&request) {
        Ok(plan) => plan,
        Err(error) => {
            writeln!(io::stdout(), "{error:#}")?;
            return Ok(());
        }
    };
    writeln!(io::stdout(), "READY")?;
    io::stdout().flush()?;
    parent.wait()?;
    let mut lock = Some(store::lock(&store::directory()?.join("instance.lock"))?);
    let target = exe.parent().context("无法定位 RayKoi 目录")?;
    let mut restart = Command::new(&exe);
    restart
        .current_dir(target)
        .env_remove("RAYKOI_UPDATE_ERROR")
        .arg("--socks-port")
        .arg(request.socks.to_string())
        .arg("--http-port")
        .arg(request.http.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let result = match action {
        Install::Portable(staged) => {
            let result = portable::replace(staged.path(), target, || {
                drop(lock.take());
                restart.spawn().context("无法启动新版 RayKoi")?;
                Ok(())
            });
            if result.is_ok() {
                return Ok(());
            }
            result
        }
        #[cfg(windows)]
        Install::Setup(_guard) => Command::new(&request.package.path)
            .arg("/S")
            .current_dir(request.package.path.parent().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .context("无法启动安装程序")
            .and_then(|status| {
                ensure!(status.success(), "安装程序退出 {status}");
                Ok(())
            }),
        #[cfg(target_os = "linux")]
        Install::Installed => Ok(()),
    };
    // Also reopen the previous version if the portable swap rolled back.
    drop(lock);
    if let Err(error) = result {
        restart.env("RAYKOI_UPDATE_ERROR", format!("{error:#}"));
    }
    restart.spawn().context("更新后无法启动 RayKoi")?;
    Ok(())
}
