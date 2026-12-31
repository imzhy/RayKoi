//! Forward-only, ordered migrations for the whole configuration directory.
//! Store::open holds instance.lock until after validation and publication.
#[cfg(test)]
mod tests;
mod v001_initial;
mod v002_node_batches;

use super::{LIMIT, settings, stage};
use crate::catalog::Catalog;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
};

const PROFILE: &str = "profiles.v1";
const SETTINGS: &str = "settings.json";
const HISTORY: &str = "schema-history.json";
const PENDING: &str = "schema-pending.json";
const META_LIMIT: u64 = 1024 * 1024;
const JOURNAL_LIMIT: u64 = 2 * LIMIT;

// Migrations operate only on in-memory JSON bytes. In particular a migration
// must never write a decrypted Windows profile to a staging file.
struct Documents {
    profile: Option<Vec<u8>>,
    settings: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Migration {
    version: u32,
    description: &'static str,
    source: &'static str,
    apply: fn(&mut Documents) -> Result<()>,
}

// Append only. Each immutable source file owns its schema defaults.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "initial",
        source: include_str!("migrations/v001_initial.rs"),
        apply: v001_initial::apply,
    },
    Migration {
        version: 2,
        description: "node batches",
        source: include_str!("migrations/v002_node_batches.rs"),
        apply: v002_node_batches::apply,
    },
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    version: u32,
    description: String,
    checksum: String,
    applied_at: u64,
}

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

impl Migration {
    fn checksum(&self) -> String {
        digest(self.source.replace("\r\n", "\n").as_bytes())
    }
}

fn validate(history: &[Applied], steps: &[Migration]) -> Result<()> {
    ensure!(!steps.is_empty(), "缺少配置迁移基线");
    ensure!(
        history.len() <= steps.len(),
        "配置版本高于此客户端，请使用新版 RayKoi"
    );
    for (i, step) in steps.iter().enumerate() {
        ensure!(step.version as usize == i + 1, "迁移版本重复或不连续");
        if let Some(done) = history.get(i) {
            ensure!(
                step.version == done.version
                    && step.description == done.description
                    && step.checksum() == done.checksum,
                "配置迁移 V{} 的历史记录不匹配，已停止加载",
                step.version
            );
        }
    }
    Ok(())
}

fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        result => result.with_context(|| format!("无法读取 {}", path.display()))?,
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "{} 过大", path.display());
    Ok(Some(bytes))
}

pub(super) fn profile_bytes(bytes: Vec<u8>, save: bool) -> Result<Vec<u8>> {
    ensure!(bytes.len() as u64 <= LIMIT, "节点数据超过 24 MiB");
    #[cfg(windows)]
    let bytes = super::protect(bytes, save)?;
    #[cfg(not(windows))]
    let _ = save;
    ensure!(bytes.len() as u64 <= LIMIT, "节点数据超过 24 MiB");
    Ok(bytes)
}

// A redo record contains only fixed destinations. Every write may be replayed
// after a power loss, but an intervening manual edit must never be overwritten.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    before: Option<String>,
    after: String,
    contents: String,
}

impl Change {
    fn new(before: Option<&[u8]>, after: &[u8]) -> Self {
        Self {
            before: before.map(digest),
            after: digest(after),
            contents: STANDARD.encode(after),
        }
    }

    fn bytes(&self, limit: u64) -> Result<Vec<u8>> {
        let bytes = STANDARD.decode(&self.contents)?;
        ensure!(
            bytes.len() as u64 <= limit && digest(&bytes) == self.after,
            "配置迁移日志损坏"
        );
        Ok(bytes)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    profile: Option<Change>,
    settings: Option<Change>,
    history: Change,
}

impl Pending {
    fn finish(&self, dir: &Path, steps: &[Migration]) -> Result<()> {
        let history: Vec<Applied> = serde_json::from_slice(&self.history.bytes(META_LIMIT)?)?;
        ensure!(!history.is_empty(), "配置迁移记录为空");
        validate(&history, steps)?;
        let mut writes = Vec::new();
        // Prepare every replacement before publishing any. History goes last.
        for (name, limit, change) in [
            (PROFILE, LIMIT, self.profile.as_ref()),
            (SETTINGS, META_LIMIT, self.settings.as_ref()),
            (HISTORY, META_LIMIT, Some(&self.history)),
        ] {
            let Some(change) = change else { continue };
            let path = dir.join(name);
            let current = read(&path, limit)?.as_deref().map(digest);
            if current.as_ref() == Some(&change.after) {
                continue;
            }
            ensure!(
                current == change.before,
                "{name} 在迁移期间被修改，已保留现场"
            );
            let tmp = stage(&path, &change.bytes(limit)?)?;
            writes.push((path, tmp));
        }
        for (path, tmp) in writes {
            tmp.persist(path)?;
        }
        fs::remove_file(dir.join(PENDING))?;
        Ok(())
    }
}

pub(super) fn open(dir: &Path) -> Result<(Catalog, Vec<u8>)> {
    run(dir, MIGRATIONS)
}

fn run(dir: &Path, steps: &[Migration]) -> Result<(Catalog, Vec<u8>)> {
    let journal = dir.join(PENDING);
    if let Some(bytes) = read(&journal, JOURNAL_LIMIT)? {
        let pending: Pending =
            serde_json::from_slice(&bytes).context("无法读取待完成的配置迁移")?;
        pending.finish(dir, steps)?;
    }
    let log = read(&dir.join(HISTORY), META_LIMIT)?;
    let mut history: Vec<Applied> = match &log {
        None => Vec::new(),
        Some(bytes) => {
            let entries: Vec<Applied> =
                serde_json::from_slice(bytes).context("配置迁移历史损坏")?;
            ensure!(!entries.is_empty(), "配置迁移历史为空");
            entries
        }
    };
    validate(&history, steps)?;
    let done = history.len();
    let mut raw = read(&dir.join(PROFILE), LIMIT)?;
    let path = dir.join(SETTINGS);
    let profile = if done < steps.len() {
        raw.clone()
    } else {
        raw.take()
    };
    let mut files = Documents {
        profile: profile
            .map(|bytes| profile_bytes(bytes, false))
            .transpose()?,
        settings: read(&path, META_LIMIT)?,
    };
    let previous = (done < steps.len()).then(|| (files.profile.clone(), files.settings.clone()));
    for step in &steps[done..] {
        (step.apply)(&mut files).with_context(|| format!("配置迁移 V{} 失败", step.version))?;
        history.push(Applied {
            version: step.version,
            description: step.description.into(),
            checksum: step.checksum(),
            applied_at: crate::catalog::now(),
        });
    }
    let mut data = match files.profile.as_deref() {
        Some(bytes) => serde_json::from_slice::<Catalog>(bytes).map_err(|_| {
            anyhow::anyhow!(
                "节点库格式无效，请备份并检查 {}，原文件已保留",
                dir.join(PROFILE).display()
            )
        })?,
        None => Catalog::default(),
    };
    let reset = files.settings.is_none();
    let bytes = match files.settings {
        Some(bytes) => bytes,
        None => settings::default_settings()?,
    };
    settings::apply_settings(&mut data, &bytes, &path)?;
    data.verify().context("本地节点记录无效，原文件已保留")?;

    if let Some((profile, settings)) = previous {
        let profile = if profile == files.profile {
            None
        } else {
            let updated = profile_bytes(files.profile.context("迁移不能移除节点库")?, true)?;
            Some(Change::new(raw.as_deref(), &updated))
        };
        let pending = Pending {
            profile,
            settings: (settings.as_ref() != Some(&bytes))
                .then(|| Change::new(settings.as_deref(), &bytes)),
            history: Change::new(log.as_deref(), &serde_json::to_vec_pretty(&history)?),
        };
        let journal_bytes = serde_json::to_vec(&pending)?;
        ensure!(
            journal_bytes.len() as u64 <= JOURNAL_LIMIT,
            "配置迁移日志过大"
        );
        stage(&journal, &journal_bytes)?.persist_noclobber(&journal)?;
        pending.finish(dir, steps)?;
    } else if reset {
        stage(&path, &bytes)?.persist_noclobber(&path)?;
    }
    Ok((data, bytes))
}
