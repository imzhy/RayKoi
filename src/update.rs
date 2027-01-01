//! Only release metadata is fetched automatically. Package URLs are built
//! from the fixed repository, a parsed version tag and a known artifact name.
mod handoff;
mod portable;
mod release;
pub(crate) use handoff::apply_update;
pub(crate) use release::Release;

use crate::{
    Ports,
    catalog::UpdateChannel,
    http_client::{self, Route},
    store,
};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, Response, StatusCode, redirect};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;
use tokio::sync::oneshot;

pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const API: &str = "https://api.github.com/repos/imzhy/RayKoi/releases";
const USER_AGENT: &str = concat!("RayKoi/", env!("CARGO_PKG_VERSION"));

pub fn preview_label() -> Option<&'static str> {
    release::preview_label(env!("CARGO_PKG_VERSION_PRE"))
}

impl UpdateChannel {
    pub fn effective(self) -> Self {
        self.for_build(env!("CARGO_PKG_VERSION_PRE"))
    }

    fn for_build(self, pre: &str) -> Self {
        if release::preview_label(pre).is_some() {
            Self::Preview
        } else {
            self
        }
    }

    fn endpoint(self, page: usize) -> String {
        match self {
            Self::Stable => format!("{API}/latest"),
            Self::Preview => format!("{API}?per_page=100&page={page}"),
        }
    }
}

#[cfg(any(windows, test))]
fn installed(exe: &Path, dir: &Path) -> bool {
    // Canonicalization can add a verbatim path prefix on Windows. Compare
    // both resolved paths, and never classify a nested portable copy as setup.
    dir.join("Uninstall.exe").is_file()
        && matches!(
            (exe.canonicalize(), dir.join("raykoi.exe").canonicalize()),
            (Ok(current), Ok(expected)) if current == expected
        )
}

#[cfg(windows)]
pub(crate) fn installed_copy(exe: &Path) -> bool {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join(r"Programs\RayKoi"))
        .is_some_and(|dir| installed(exe, &dir))
}

#[cfg(target_os = "linux")]
fn app_image(exe: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDIR")?);
    let image = PathBuf::from(std::env::var_os("APPIMAGE")?);
    (dir.is_absolute()
        && exe == dir.join("usr/lib/raykoi/raykoi")
        && image.is_absolute()
        && image.is_file())
    .then_some(image)
}

fn suffix() -> Option<&'static str> {
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    suffix_for(&std::env::current_exe().ok()?)
}

fn suffix_for(exe: &Path) -> Option<&'static str> {
    #[cfg(windows)]
    {
        Some(if installed_copy(exe) {
            "windows-x64-setup.exe"
        } else {
            "windows-x64.zip"
        })
    }
    #[cfg(target_os = "linux")]
    {
        Some(if app_image(exe).is_some() {
            "linux-x64.AppImage"
        } else if exe == Path::new("/usr/lib/raykoi/raykoi") {
            "linux-x64.deb"
        } else {
            "linux-x64.tar.gz"
        })
    }
}

fn asset_host(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

fn client(route: Route, assets: bool) -> Result<Client> {
    route.client(10, if assets { 600 } else { 20 }, |b| {
        let mut b = b.https_only(true).user_agent(USER_AGENT);
        if assets {
            b = b
                .no_gzip()
                .read_timeout(std::time::Duration::from_secs(30))
                .redirect(redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() <= 3 && asset_host(attempt.url()) {
                        attempt.follow()
                    } else {
                        attempt.stop()
                    }
                }));
        }
        b
    })
}

fn require_ok(response: &Response, limit: u64) -> Result<()> {
    if response.status() != StatusCode::OK {
        return Err(http_client::network_error(format!(
            "GitHub HTTP {}",
            response.status().as_u16()
        )));
    }
    ensure!(
        response.content_length().unwrap_or(0) <= limit,
        "GitHub 响应过大"
    );
    Ok(())
}

async fn read_small(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    require_ok(&response, limit as u64)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_client::request_error)? {
        ensure!(chunk.len() <= limit - body.len(), "GitHub 响应过大");
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub enum Check {
    Unpublished,
    Current,
    New(Release),
}

pub fn check(node: Option<Ports>, preference: UpdateChannel) -> Result<Check> {
    http_client::run(http_client::with_fallback(node, async |route| {
        let channel = preference.effective();
        let client = client(route, false)?;
        let suffix = suffix();
        let current = env!("CARGO_PKG_VERSION");
        let mut newest: Option<Release> = None;
        for page in 1..=10 {
            let response = client
                .get(channel.endpoint(page))
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .send()
                .await
                .map_err(http_client::request_error)?;
            if page == 1 && response.status() == StatusCode::NOT_FOUND {
                return Ok(Check::Unpublished);
            }
            if channel.is_stable() {
                let body = read_small(response, 1024 * 1024).await?;
                newest = release::parse(&body, current, suffix)?;
                break;
            }
            // Only use Link to detect another page. Never follow a supplied URL.
            let more = response
                .headers()
                .get_all(reqwest::header::LINK)
                .iter()
                .any(|link| link.to_str().is_ok_and(|s| s.contains("rel=\"next\"")));
            let body = read_small(response, 8 * 1024 * 1024).await?;
            if let Some(candidate) = release::parse_list(&body, current, suffix)?
                && newest
                    .as_ref()
                    .is_none_or(|r| candidate.version.cmp_precedence(&r.version).is_gt())
            {
                newest = Some(candidate);
            }
            if !more {
                break;
            }
        }
        Ok(newest.map_or(Check::Current, Check::New))
    }))
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Verified {
    pub path: PathBuf,
    digest: [u8; 32],
}

async fn save(
    mut response: Response,
    path: PathBuf,
    size: u64,
    expected: [u8; 32],
    mut progress: impl FnMut(u8),
) -> Result<Verified> {
    require_ok(&response, size)?;
    let mut file = NamedTempFile::new_in(path.parent().context("无法定位更新目录")?)?;
    let mut hash = Sha256::new();
    let mut received = 0;
    let mut percent = 0;
    while let Some(chunk) = response.chunk().await.map_err(http_client::request_error)? {
        received += chunk.len() as u64;
        ensure!(received <= size, "安装包过大");
        hash.update(&chunk);
        file.write_all(&chunk)?;
        let next = (received * 100 / size).min(99) as u8;
        if next != percent {
            percent = next;
            progress(percent);
        }
    }
    if received != size {
        return Err(http_client::network_error("安装包不完整"));
    }
    let digest: [u8; 32] = hash.finalize().into();
    ensure!(digest == expected, "安装包 SHA-256 校验失败");
    file.as_file().sync_all()?;
    file.persist(&path).context("无法保存安装包")?;
    progress(100);
    Ok(Verified { path, digest })
}

pub fn download(
    release: &Release,
    node: Option<Ports>,
    mut progress: impl FnMut(u8),
    cancel: oneshot::Receiver<()>,
) -> Result<Option<Verified>> {
    let mut verified_digest = None;
    let fetch = http_client::with_fallback(node, async |route| {
        let package = release.package.as_ref().context("缺少适用的安装包")?;
        let client = client(route, true)?;
        let get = |name: &str| {
            client
                .get(format!("{RELEASES}/download/{}/{name}", release.tag))
                .send()
        };
        let digest = if let Some(hash) = verified_digest {
            // Restart with a fresh temporary file, keeping the original checksum.
            progress(0);
            hash
        } else if let Some(manifest) = &package.manifest {
            let response = get(manifest).await.map_err(http_client::request_error)?;
            let bytes = read_small(response, release::MANIFEST_LIMIT).await?;
            let hash = release::checksum(&bytes, &package.name)?;
            ensure!(
                package.digest.is_none_or(|d| d == hash),
                "GitHub 与清单的 SHA-256 不符"
            );
            hash
        } else {
            package.digest.context("安装包缺少 SHA-256")?
        };
        verified_digest = Some(digest);
        let dir = store::directory()?.join("updates");
        fs::create_dir_all(&dir)?;
        let response = get(&package.name)
            .await
            .map_err(http_client::request_error)?;
        save(
            response,
            dir.join(&package.name),
            package.size,
            digest,
            &mut progress,
        )
        .await
    });
    http_client::run(async {
        tokio::select! {
            biased;
            _ = cancel => Ok(None),
            result = fetch => result.map(Some),
        }
    })
}

fn copy_and_hash(path: &Path, mut dest: impl Write) -> Result<(fs::File, [u8; 32])> {
    use std::io::Read;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && (1..=release::PACKAGE_LIMIT).contains(&meta.len()),
        "安装包已更改，请重新下载"
    );
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        options.share_mode(FILE_SHARE_READ);
    }
    let mut file = options.open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    let mut total = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= meta.len(), "安装包大小已更改");
        hash.update(&buf[..n]);
        dest.write_all(&buf[..n])?;
    }
    let digest: [u8; 32] = hash.finalize().into();
    ensure!(total == meta.len(), "安装包大小已更改");
    Ok((file, digest))
}

impl Verified {
    // A package can sit on disk while the user decides when to upgrade.
    fn verify(&self, dest: impl Write) -> Result<fs::File> {
        let (file, digest) = copy_and_hash(&self.path, dest)?;
        ensure!(digest == self.digest, "安装包已更改，请重新下载");
        Ok(file)
    }

    // Only unpack into a fresh directory on the installation filesystem.
    fn unpack(&self, parent: &Path) -> Result<tempfile::TempDir> {
        let _guard = self.verify(std::io::sink())?;
        let name = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .context("安装包名称无效")?;
        let base = name
            .strip_suffix(".zip")
            .or_else(|| name.strip_suffix(".tar.gz"))
            .context("安装包格式无效")?;
        let dir = tempfile::Builder::new()
            .prefix(&format!("{base}-"))
            .tempdir_in(parent)?;
        #[cfg(windows)]
        let mut tar = {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            let mut cmd =
                Command::new(crate::engine::windows_directory()?.join(r"System32\tar.exe"));
            cmd.creation_flags(CREATE_NO_WINDOW);
            cmd
        };
        #[cfg(target_os = "linux")]
        let mut tar = Command::new("/usr/bin/tar");
        let status = tar
            .env_remove("TAR_OPTIONS")
            .arg("-xf")
            .arg(&self.path)
            .arg("-C")
            .arg(dir.path())
            .arg("--strip-components=1")
            .arg(format!("{base}/"))
            .status()?;
        ensure!(status.success(), "无法解压安装包");
        for name in ["raykoi", "xray", "sing-box"] {
            let file = dir
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            ensure!(file.symlink_metadata()?.is_file(), "安装包内容不完整");
        }
        Ok(dir)
    }

    #[cfg(target_os = "linux")]
    fn replace_image(&self, image: &Path) -> Result<()> {
        use std::{
            io::Read,
            os::unix::fs::{MetadataExt, PermissionsExt},
        };
        let original = image.symlink_metadata()?;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            original.is_file() && original.uid() == unsafe { libc::geteuid() },
            "无法确认当前 AppImage 所有者"
        );
        // Do not assume that the user kept the original filename.
        let check_header = |path: &Path| -> Result<()> {
            let mut header = [0; 20];
            fs::File::open(path)?.read_exact(&mut header)?;
            ensure!(
                header.starts_with(b"\x7fELF\x02\x01")
                    && &header[8..11] == b"AI\x02"
                    && u16::from_le_bytes([header[18], header[19]]) == 62,
                "不是有效的 x86-64 AppImage"
            );
            Ok(())
        };
        check_header(image)?;
        let mut staged = NamedTempFile::new_in(image.parent().context("AppImage 路径无效")?)?;
        self.verify(&mut staged)?;
        check_header(staged.path())?;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(original.mode() & 0o777))?;
        staged.as_file().sync_all()?;
        let current = image.symlink_metadata()?;
        ensure!(
            (current.dev(), current.ino()) == (original.dev(), original.ino()),
            "AppImage 已被替换"
        );
        staged.persist(image)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    #[test]
    fn builds_choose_the_expected_release_feed() {
        use UpdateChannel::*;
        for pre in ["alpha", "beta", "alpha.2", "beta.3"] {
            assert_eq!(Stable.for_build(pre), Preview);
            assert_eq!(Preview.for_build(pre), Preview);
        }
        assert_eq!(Stable.for_build("").endpoint(1), format!("{API}/latest"));
        assert_eq!(
            Preview.for_build("").endpoint(2),
            format!("{API}?per_page=100&page=2")
        );
    }

    #[test]
    fn only_the_installed_executable_uses_setup() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let exe = dir.join("raykoi.exe");
        fs::write(&exe, b"installed")?;
        assert!(!installed(&exe, dir));
        fs::write(dir.join("Uninstall.exe"), b"uninstall")?;
        assert!(installed(&exe, &dir.canonicalize()?));
        fs::create_dir(dir.join("portable"))?;
        let portable = dir.join("portable/raykoi.exe");
        fs::write(&portable, b"portable")?;
        assert!(!installed(&portable, dir));
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn image_upgrade_requires_a_valid_package_and_preserves_executable_mode() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("custom-name");
        let path = dir.path().join("update.AppImage");
        let old = b"\x7fELF\x02\x01\x01\x00AI\x02\0\0\0\0\0\x03\0\x3e\0old";
        let new = b"\x7fELF\x02\x01\x01\x00AI\x02\0\0\0\0\0\x03\0\x3e\0new";
        fs::write(&image, old)?;
        fs::set_permissions(&image, fs::Permissions::from_mode(0o750))?;
        fs::write(&path, b"invalid")?;
        let mut file = Verified {
            path,
            digest: Sha256::digest(b"invalid").into(),
        };
        assert!(file.replace_image(&image).is_err());
        fs::write(&file.path, new)?;
        assert!(file.replace_image(&image).is_err());
        assert_eq!(fs::read(&image)?, old);
        file.digest = Sha256::digest(new).into();
        file.replace_image(&image)?;
        assert_eq!(fs::read(&image)?, new);
        assert_eq!(image.metadata()?.permissions().mode() & 0o777, 0o750);
        Ok(())
    }

    #[test]
    fn portable_upgrade_keeps_the_old_folder_and_rejects_incomplete_payloads() -> Result<()> {
        let root = tempfile::tempdir()?;
        #[cfg(windows)]
        let (base, extension, tool) = (
            "RayKoi-1.2.3-windows-x64",
            "zip",
            crate::engine::windows_directory()?.join(r"System32\tar.exe"),
        );
        #[cfg(target_os = "linux")]
        let (base, extension, tool) = (
            "RayKoi-1.2.3-linux-x64",
            "tar.gz",
            PathBuf::from("/usr/bin/tar"),
        );
        let old = root.path().join(base);
        fs::create_dir(&old)?;
        let path = root.path().join(format!("{base}.{extension}"));
        let app = format!("raykoi{}", std::env::consts::EXE_SUFFIX);
        let package = |files: &[&str]| -> Result<Verified> {
            let mut tar = Command::new(&tool);
            tar.current_dir(root.path()).arg("-caf").arg(&path);
            for name in files {
                let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
                fs::write(old.join(&name), b"fixture")?;
                tar.arg(format!("{base}/{name}"));
            }
            ensure!(tar.status()?.success());
            Ok(Verified {
                path: path.clone(),
                digest: Sha256::digest(fs::read(&path)?).into(),
            })
        };
        assert!(package(&["raykoi"])?.unpack(root.path()).is_err());
        assert_eq!(fs::read_dir(root.path())?.count(), 2);
        let file = package(&["raykoi", "xray", "sing-box"])?;
        fs::write(old.join(&app), b"keep")?;
        let next = file.unpack(root.path())?;
        assert_eq!(fs::read(next.path().join(&app))?, b"fixture");
        assert_eq!(fs::read(old.join(&app))?, b"keep");
        Ok(())
    }

    #[test]
    fn redirects_only_follow_github_asset_hosts() {
        for url in [
            "https://release-assets.githubusercontent.com/blob?token=x",
            "https://objects.githubusercontent.com/file",
        ] {
            assert!(asset_host(&url.parse().unwrap()));
        }
        for url in [
            "http://release-assets.githubusercontent.com/file",
            "https://example.com/",
            "https://release-assets.githubusercontent.com.evil.example/file",
            "https://user@objects.githubusercontent.com/file",
            "https://objects.githubusercontent.com:444/file",
            "https://127.0.0.1/file",
        ] {
            assert!(!asset_host(&url.parse().unwrap()));
        }
    }

    async fn response(wire: &'static [u8]) -> Result<Response> {
        use std::io::Read;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/package", listener.local_addr()?);
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let _ = socket.read(&mut request);
            let _ = socket.write_all(wire);
        });
        Ok(http_client::client(2, 4, |b| b.no_proxy())?
            .get(url)
            .send()
            .await?)
    }

    const PACKAGE: &[u8] =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n";

    #[test]
    fn cancellation_precedes_the_request() -> Result<()> {
        let release = Release {
            tag: "v1.2.3".to_owned(),
            version: semver::Version::new(1, 2, 3),
            package: None,
        };
        let (tx, rx) = oneshot::channel();
        tx.send(()).unwrap();
        assert!(download(&release, None, |_| panic!("cancelled"), rx)?.is_none());
        Ok(())
    }

    #[test]
    fn validated_download_is_rechecked_before_handoff() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("release.zip");
        let mut progress = Vec::new();
        let downloaded = http_client::run(async {
            save(
                response(PACKAGE).await?,
                path.clone(),
                3,
                Sha256::digest(b"abc").into(),
                |n| progress.push(n),
            )
            .await
        })?;
        assert_eq!(progress.last(), Some(&100));
        assert_eq!(fs::read(&path)?, b"abc");
        downloaded.verify(std::io::sink())?;
        fs::write(&path, b"abd")?;
        assert!(downloaded.verify(std::io::sink()).is_err());
        Ok(())
    }

    #[test]
    fn interrupted_transfer_restarts_without_exposing_partial_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("release.zip");
        fs::write(&path, b"previous")?;
        let mut attempts = 0;
        let mut progress = Vec::new();
        let node = Ports {
            http: 10809,
            socks: 10808,
        };
        http_client::run(http_client::try_routes(
            Some(node),
            || None,
            async |route| {
                attempts += 1;
                assert_eq!(fs::read(&path)?, b"previous");
                assert_eq!(fs::read_dir(dir.path())?.count(), 1);
                let wire: &[u8] = match route {
                    Route::Node(_) => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nab",
                    Route::Direct => PACKAGE,
                    _ => unreachable!(),
                };
                save(
                    response(wire).await?,
                    path.clone(),
                    3,
                    Sha256::digest(b"abc").into(),
                    |percent| progress.push(percent),
                )
                .await
            },
        ))?;
        assert_eq!(attempts, 2);
        assert_eq!(progress.iter().filter(|&&n| n == 100).count(), 1);
        assert_eq!(fs::read(path)?, b"abc");
        Ok(())
    }

    #[test]
    fn rejects_bad_downloads_without_replacing_a_previous_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("release.zip");
        fs::write(&path, b"previous")?;
        http_client::run(async {
            let correct: [u8; 32] = Sha256::digest(b"abc").into();
            for (wire, size, digest) in [
                (PACKAGE, 2, correct),
                (PACKAGE, 4, correct),
                (PACKAGE, 3, [0; 32]),
                (
                    &b"HTTP/1.1 403 Forbidden\r\nContent-Length: 3\r\n\r\nabc"[..],
                    3,
                    correct,
                ),
                (
                    &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab"[..],
                    3,
                    correct,
                ),
            ] {
                assert!(
                    save(
                        response(wire).await?,
                        path.clone(),
                        size,
                        digest,
                        |n| assert!(n < 100)
                    )
                    .await
                    .is_err()
                );
                assert_eq!(fs::read(&path)?, b"previous");
                assert_eq!(fs::read_dir(dir.path())?.count(), 1);
            }
            Ok(())
        })
    }
}
