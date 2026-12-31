//! Only editable preferences belong in this file. Node links and feed URLs
//! remain in the profile.
use super::{Store, stage};
use crate::{
    catalog::{Catalog, ThemeChoice, UpdateChannel},
    i18n::{LanguageChoice, tr},
    routing::{Mode, Rules},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const LIMIT: usize = 1024 * 1024;

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    language: LanguageChoice,
    theme: ThemeChoice,
    minimize: bool,
    auto_refresh: bool,
    auto_check_updates: bool,
    update_channel: UpdateChannel,
    #[serde(deserialize_with = "EditableRules::deserialize")]
    rules: Rules,
}

impl Default for Settings {
    fn default() -> Self {
        Self::from_catalog(&Catalog::default())
    }
}

// Only hand-edited settings allow partial rules. TUN requests stay strict.
#[derive(Deserialize)]
#[serde(remote = "Rules", default = "Rules::default", deny_unknown_fields)]
struct EditableRules {
    mode: Mode,
    direct: String,
    proxy: String,
    blocked: String,
    lan: bool,
    dns: String,
    internal_dns: String,
}

impl Settings {
    fn from_catalog(data: &Catalog) -> Self {
        Self {
            language: data.language,
            theme: data.theme,
            minimize: data.minimize,
            auto_refresh: data.auto_refresh,
            auto_check_updates: data.auto_check_updates,
            update_channel: data.update_channel,
            rules: data.rules.clone(),
        }
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

pub(super) fn default_settings() -> Result<Vec<u8>> {
    Settings::default().encode()
}

pub(super) fn apply_settings(data: &mut Catalog, bytes: &[u8], path: &Path) -> Result<()> {
    ensure!(bytes.len() <= LIMIT, "{} 超过 1 MiB", path.display());
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let settings: Settings =
        serde_json::from_slice(json).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    settings
        .rules
        .verify()
        .map_err(|e| anyhow::anyhow!("{} (rules): {e}", path.display()))?;
    data.language = settings.language;
    data.theme = settings.theme;
    data.minimize = settings.minimize;
    data.auto_refresh = settings.auto_refresh;
    data.auto_check_updates = settings.auto_check_updates;
    data.update_channel = settings.update_channel;
    data.rules = settings.rules;
    Ok(())
}

#[derive(Debug)]
pub struct SettingsConflict;

impl std::error::Error for SettingsConflict {}

impl fmt::Display for SettingsConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(tr(
            "settings.json 已在外部修改，请重新加载设置后再试。",
            "settings.json was edited externally. Reload settings and try again.",
            "settings.json が外部で変更されました。設定を再読み込みしてからやり直してください。",
            "settings.json이 외부에서 변경되었습니다. 설정을 다시 불러온 후 다시 시도하세요.",
        ))
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(LIMIT as u64 + 1).read_to_end(&mut bytes))
        .with_context(|| format!("无法读取 {}", path.display()))?;
    Ok(bytes)
}

impl Store {
    pub fn settings_path(&self) -> PathBuf {
        self.file.with_file_name("settings.json")
    }

    pub fn reload_settings(&mut self, validate: impl FnOnce(&Catalog) -> Result<()>) -> Result<()> {
        let path = self.settings_path();
        let bytes = read(&path)?;
        let mut next = self.data.clone();
        apply_settings(&mut next, &bytes, &path)?;
        validate(&next)?;
        self.data = next;
        self.settings_bytes = bytes;
        Ok(())
    }

    pub(super) fn save_settings(&self, next: &Catalog) -> Result<Option<Vec<u8>>> {
        let settings = Settings::from_catalog(next);
        if settings == Settings::from_catalog(&self.data) {
            return Ok(None);
        }
        let bytes = settings.encode()?;
        self.replace_settings(&self.settings_bytes, &bytes)?;
        Ok(Some(bytes))
    }

    pub(super) fn replace_settings(&self, expected: &[u8], bytes: &[u8]) -> Result<()> {
        let path = self.settings_path();
        let staged = stage(&path, bytes).context("无法写入 settings.json")?;
        ensure!(read(&path)? == expected, SettingsConflict);
        staged.persist(&path).context("无法保存 settings.json")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;
    use std::fs;

    #[test]
    fn preferences_are_readable_and_separate_from_secrets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = dir.path().join("settings.json");
        let initial = fs::read_to_string(&path)?;
        assert!(initial.contains("\n  \"language\": \"system\""));
        assert!(initial.contains("\n  \"theme\": \"system\""));
        assert_eq!(initial.as_bytes(), default_settings()?);
        let mut next = store.data.clone();
        next.replace_feed(
            "https://feed.example/list?token=secret".into(),
            vec!["trojan://secret@node.example:443?security=tls#Private".into()],
        )?;
        next.language = LanguageChoice::Fixed(Language::Japanese);
        next.theme = ThemeChoice::Light;
        next.auto_refresh = true;
        next.minimize = true;
        next.rules.mode = Mode::Direct;
        store.commit(next)?;
        let saved = fs::read_to_string(&path)?;
        assert!(!saved.contains("secret") && !saved.contains("Private"));
        let json: serde_json::Value = serde_json::from_str(&saved)?;
        assert_eq!(json.as_object().unwrap().len(), 7);
        assert_eq!(json["language"], "ja");
        assert_eq!(json["theme"], "light");
        assert_eq!(json["auto_refresh"], true);
        assert_eq!(json["auto_check_updates"], true);
        assert_eq!(json["update_channel"], "stable");
        assert_eq!(json["minimize"], true);
        assert_eq!(json["rules"]["mode"], "Direct");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
        }
        Ok(())
    }

    #[test]
    fn update_checks_default_on_and_respect_saved_and_reloaded_preferences() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = store.settings_path();
        assert!(store.data.auto_check_updates);
        assert!(fs::read_to_string(&path)?.contains("\"auto_check_updates\": true"));

        let mut next = store.data.clone();
        next.auto_check_updates = false;
        store.commit(next)?;
        drop(store);
        assert!(fs::read_to_string(&path)?.contains("\"auto_check_updates\": false"));
        let mut store = Store::open(dir.path())?;
        assert!(!store.data.auto_check_updates);

        fs::write(&path, r#"{"auto_refresh":true}"#)?;
        store.reload_settings(|_| Ok(()))?;
        assert!(store.data.auto_check_updates && store.data.auto_refresh);
        fs::write(&path, r#"{"auto_check_updates":false}"#)?;
        store.reload_settings(|_| Ok(()))?;
        assert!(!store.data.auto_check_updates && !store.data.auto_refresh);
        Ok(())
    }

    #[test]
    fn update_channel_defaults_to_stable_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = store.settings_path();
        assert_eq!(store.data.update_channel, UpdateChannel::Stable);
        assert!(fs::read_to_string(&path)?.contains("\"update_channel\": \"stable\""));
        let mut next = store.data.clone();
        next.update_channel = UpdateChannel::Preview;
        store.commit(next)?;
        drop(store);
        assert!(fs::read_to_string(&path)?.contains("\"update_channel\": \"preview\""));
        let mut store = Store::open(dir.path())?;
        assert_eq!(store.data.update_channel, UpdateChannel::Preview);
        fs::write(&path, r#"{"update_channel":"nightly"}"#)?;
        assert!(store.reload_settings(|_| Ok(())).is_err());
        assert_eq!(store.data.update_channel, UpdateChannel::Preview);
        fs::write(&path, "{}")?;
        store.reload_settings(|_| Ok(()))?;
        assert_eq!(store.data.update_channel, UpdateChannel::Stable);
        Ok(())
    }

    #[test]
    fn settings_validation_is_in_memory_and_applies_only_after_success() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let mut data = Catalog::default();
        let edited = br#"{"theme":"light","rules":{"mode":"Direct"}}"#;
        apply_settings(&mut data, edited, &path)?;
        assert_eq!(data.theme, ThemeChoice::Light);
        assert!(data.rules.mode == Mode::Direct && data.rules.lan);
        let mut oversized = b"{}".to_vec();
        oversized.resize(LIMIT + 1, b' ');
        for invalid in [
            br#"{"theme":"dark","rules":{"dms":"127.0.0.1"}}"#.as_slice(),
            br#"{"theme":"dark","rules":{"dns":"invalid"}}"#,
            &oversized,
        ] {
            let error = apply_settings(&mut data, invalid, &path).unwrap_err();
            assert!(error.to_string().contains(&path.display().to_string()));
            assert_eq!(data.theme, ThemeChoice::Light);
            assert!(data.rules.mode == Mode::Direct && data.rules.lan);
        }
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn external_edits_survive_node_updates_and_conflict_until_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = store.settings_path();
        let edited = "\u{feff}{\"language\":\"ko\", \"rules\":{\"mode\":\"Direct\"}}";
        fs::write(&path, edited)?;
        let mut next = store.data.clone();
        next.manual(vec![
            "trojan://pass@node.example:443?security=tls#Home".into(),
        ]);
        store.commit(next)?;
        assert_eq!(fs::read_to_string(&path)?, edited);
        let previous = fs::read(&store.file)?;
        let mut next = store.data.clone();
        next.theme = ThemeChoice::Dark;
        assert!(store.commit(next).unwrap_err().is::<SettingsConflict>());
        assert_eq!(fs::read(&store.file)?, previous);
        assert_eq!(fs::read_to_string(&path)?, edited);
        assert_eq!(store.data.theme, ThemeChoice::System);
        assert!(
            store
                .reload_settings(|next| {
                    ensure!(next.rules.mode != Mode::Direct, "proxy active");
                    Ok(())
                })
                .is_err()
        );
        assert!(store.data.rules.mode == Mode::Proxy);
        assert_eq!(store.data.language, LanguageChoice::System);
        store.reload_settings(|_| Ok(()))?;
        assert_eq!(store.data.language, LanguageChoice::Fixed(Language::Korean));
        assert!(store.data.rules.mode == Mode::Direct && store.data.rules.lan);
        assert_eq!(store.data.current().unwrap().node().name, "Home");
        drop(store);
        let mut store = Store::open(dir.path())?;
        assert_eq!(store.data.language, LanguageChoice::Fixed(Language::Korean));
        let mut next = store.data.clone();
        next.theme = ThemeChoice::Dark;
        store.commit(next)?;
        assert!(fs::read_to_string(path)?.contains("\"theme\": \"dark\""));
        drop(store);
        assert_eq!(Store::open(dir.path())?.data.theme, ThemeChoice::Dark);
        Ok(())
    }

    #[test]
    fn malformed_and_invalid_settings_do_not_replace_live_preferences() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = store.settings_path();
        for bad in [
            r#"{"theme":"unknown"}"#,
            r#"{"theme":"dark","language":"unknown"}"#,
            r#"{"theme":"dark","rules":{"dns":"not-an-ip"}}"#,
            r#"{"theme":"dark","auto_refrsh":true}"#,
            r#"{"auto_check_updates":"false"}"#,
        ] {
            fs::write(&path, bad)?;
            assert!(store.reload_settings(|_| Ok(())).is_err());
            assert_eq!(store.data.theme, ThemeChoice::System);
            assert_eq!(fs::read_to_string(&path)?, bad);
        }
        drop(store);
        let malformed = "{\n  \"theme\": not-json\n}";
        fs::write(&path, malformed)?;
        let error = Store::open(dir.path()).err().unwrap().to_string();
        assert!(error.contains("settings.json") && error.contains("line 2 column"));
        assert_eq!(fs::read_to_string(path)?, malformed);
        Ok(())
    }

    #[test]
    fn profile_write_failure_restores_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let path = store.settings_path();
        let initial = fs::read(&path)?;
        fs::create_dir(&store.file)?;
        let mut next = store.data.clone();
        next.theme = ThemeChoice::Dark;
        assert!(store.commit(next).is_err());
        assert_eq!(store.data.theme, ThemeChoice::System);
        assert_eq!(fs::read(path)?, initial);
        Ok(())
    }
}
