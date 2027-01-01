//! The desktop instance holds an exclusive lock on its profile directory.
//! Write a recovery record before applying any changes. On stop (or the next
//! launch after a crash), only revert settings still owned by this session.

#[cfg(target_os = "linux")]
mod kde;
#[cfg(target_os = "linux")]
#[path = "system_proxy/gnome.rs"]
mod platform;
#[cfg(windows)]
#[path = "system_proxy/windows.rs"]
mod platform;

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use platform::Desktop;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "system-proxy.json";
const MAX_RECORD: usize = 1024 * 1024;

trait Backend {
    const JOURNAL: &'static str = FILE;
    type Settings: PartialEq + Serialize + DeserializeOwned;

    fn local(http: u16, socks: u16) -> Self::Settings;
    fn read(&self) -> Result<Self::Settings>;
    fn snapshot(&self) -> Result<Self::Settings> {
        self.read()
    }
    fn write(&self, from: &Self::Settings, to: &Self::Settings) -> Result<()>;

    fn restore_plan(
        before: &Self::Settings,
        local: &Self::Settings,
        current: &Self::Settings,
    ) -> Self::Settings;
}

#[derive(Deserialize, Serialize)]
struct Record<T> {
    version: u8,
    http: u16,
    socks: u16,
    before: T,
}

impl<T: Serialize> Record<T> {
    fn save(&self, dir: &Path, journal: &str) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        #[cfg(windows)]
        let bytes = crate::store::protect(bytes, true)?;
        ensure!(bytes.len() <= MAX_RECORD, "系统代理设置过长");
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(dir.join(journal))?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn apply<B: Backend>(backend: &B, from: &B::Settings, to: &B::Settings) -> Result<()> {
    if from != to {
        ensure!(&backend.read()? == from, "系统代理已被外部修改，请重试");
        backend.write(from, to)?;
        ensure!(&backend.read()? == to, "系统代理设置未生效，请检查权限");
    }
    Ok(())
}

fn undo<B: Backend>(backend: &B, dir: &Path, record: &Record<B::Settings>) -> Result<()> {
    let local = B::local(record.http, record.socks);
    let current = backend.read()?;
    let plan = B::restore_plan(&record.before, &local, &current);
    apply(backend, &current, &plan)?;
    remove(&dir.join(B::JOURNAL))
}

fn recover_with<B: Backend>(backend: &B, dir: &Path) -> Result<()> {
    let file = match File::open(dir.join(B::JOURNAL)) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    file.take((MAX_RECORD + 1) as u64).read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_RECORD, "代理恢复记录过长");
    #[cfg(windows)]
    let data = crate::store::protect(data, false)?;
    let record: Record<B::Settings> = serde_json::from_slice(&data)?;
    ensure!(
        record.version == 1 && record.http != 0 && record.socks != 0,
        "代理恢复记录无效"
    );
    undo(backend, dir, &record)
}

fn enable<B: Backend>(
    backend: &B,
    dir: &Path,
    http: u16,
    socks: u16,
) -> Result<Record<B::Settings>> {
    ensure!(http != 0 && socks != 0 && http != socks, "系统代理端口无效");
    recover_with(backend, dir).context("未能恢复上次的系统代理，请检查桌面设置")?;
    let before = backend.snapshot()?;
    let record = Record {
        version: 1,
        http,
        socks,
        before,
    };
    record
        .save(dir, B::JOURNAL)
        .context("无法保存原有系统代理设置")?;
    if let Err(err) = apply(backend, &record.before, &B::local(http, socks)) {
        if undo(backend, dir, &record).is_err() {
            bail!("切换及恢复系统代理失败，已保留恢复记录，请检查桌面设置");
        }
        return Err(err);
    }
    Ok(record)
}

pub fn recover(dir: &Path) -> Result<()> {
    // The previous run may have been in a different desktop session.
    #[cfg(target_os = "linux")]
    recover_with(&kde::DESKTOP, dir).context("未能恢复上次的 KDE 系统代理，请检查桌面设置")?;
    recover_with(&Desktop, dir).context("未能恢复上次的系统代理，请检查桌面设置")
}

enum Pending {
    Native(Record<<Desktop as Backend>::Settings>),
    #[cfg(target_os = "linux")]
    Kde(Record<<kde::Plasma as Backend>::Settings>),
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
enum LinuxDesktop {
    Gnome,
    Plasma,
}

#[cfg(target_os = "linux")]
impl LinuxDesktop {
    fn detect(desktops: &str, kde_session: &str) -> Option<Self> {
        if desktops.is_empty() && (kde_session.eq_ignore_ascii_case("true") || kde_session == "1") {
            return Some(Self::Plasma);
        }
        desktops.split(':').find_map(|name| {
            if name.eq_ignore_ascii_case("GNOME") {
                Some(Self::Gnome)
            } else if name.eq_ignore_ascii_case("KDE") || name.eq_ignore_ascii_case("Plasma") {
                Some(Self::Plasma)
            } else {
                None
            }
        })
    }

    fn current() -> Option<Self> {
        use std::env;
        Self::detect(
            &env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            &env::var("KDE_FULL_SESSION").unwrap_or_default(),
        )
    }
}

#[cfg(target_os = "linux")]
pub fn supports_auto_proxy() -> bool {
    LinuxDesktop::current().is_some()
}

/// Read only the active manual proxy. Never switch modes or consult the
/// recovery journal while making a background HTTP request.
pub(crate) fn https_proxy() -> Option<String> {
    #[cfg(windows)]
    return platform::https_proxy();
    #[cfg(target_os = "linux")]
    match LinuxDesktop::current()? {
        LinuxDesktop::Gnome => platform::https_proxy(),
        LinuxDesktop::Plasma => kde::https_proxy(),
    }
}

pub struct Guard {
    dir: PathBuf,
    pending: Option<Pending>,
}

impl Guard {
    pub fn enable(dir: &Path, http: u16, socks: u16) -> Result<Self> {
        #[cfg(target_os = "linux")]
        let pending = Self::pending_for(LinuxDesktop::current(), dir, http, socks)?;
        #[cfg(windows)]
        let pending = Pending::Native(enable(&Desktop, dir, http, socks)?);
        Ok(Self {
            dir: dir.to_owned(),
            pending: Some(pending),
        })
    }

    #[cfg(target_os = "linux")]
    fn pending_for(
        desktop: Option<LinuxDesktop>,
        dir: &Path,
        http: u16,
        socks: u16,
    ) -> Result<Pending> {
        match desktop {
            Some(LinuxDesktop::Plasma) => {
                recover_with(&Desktop, dir).context("未能恢复上次的 GNOME 系统代理")?;
                Ok(Pending::Kde(enable(&kde::DESKTOP, dir, http, socks)?))
            }
            Some(LinuxDesktop::Gnome) => {
                recover_with(&kde::DESKTOP, dir).context("未能恢复上次的 KDE 系统代理")?;
                Ok(Pending::Native(enable(&Desktop, dir, http, socks)?))
            }
            None => bail!("当前桌面不支持自动切换系统代理，请手动设置本地代理端口"),
        }
    }

    pub fn restore(&mut self) -> Result<()> {
        if let Some(pending) = &self.pending {
            match pending {
                Pending::Native(record) => undo(&Desktop, &self.dir, record),
                #[cfg(target_os = "linux")]
                Pending::Kde(record) => undo(&kde::DESKTOP, &self.dir, record),
            }
            .context("恢复系统代理失败，下次启动时将重试")?;
            self.pending = None;
        }
        Ok(())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
