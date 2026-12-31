//! A standalone package gets a local digest for the installer to recheck.
//! When a release checksum file is present, the package must also match it.
use super::{Verified, release, suffix};
use crate::{i18n::tr, store};
use anyhow::{Context, Result, ensure};
use semver::Version;
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

/// The last value reports whether the user also supplied a checksum file.
pub fn import_offline(path: &Path) -> Result<(Version, Verified, bool)> {
    let suffix = suffix().context(tr(
        "当前平台不支持离线升级。",
        "Offline updates are unavailable on this platform.",
        "この環境ではオフライン更新を利用できません。",
        "이 환경에서는 오프라인 업데이트를 사용할 수 없습니다.",
    ))?;
    stage(
        path,
        suffix,
        &Version::parse(env!("CARGO_PKG_VERSION"))?,
        &store::directory()?.join("updates"),
    )
}

pub(super) fn package_version(name: &str, suffix: &str, current: &Version) -> Result<Version> {
    let version = name
        .strip_prefix("RayKoi-")
        .and_then(|s| s.strip_suffix(suffix))
        .and_then(|s| s.strip_suffix('-'))
        .filter(|s| s.len() <= 128)
        .and_then(|s| Version::parse(s).ok())
        .filter(|v| v.pre.is_empty() || release::preview_label(v.pre.as_str()).is_some())
        .with_context(|| {
            let prompt = tr(
                "请选择与当前安装方式匹配、保留原文件名的安装包",
                "Select the original package for this installation",
                "現在のインストール形式に合う元のファイル名のパッケージを選択してください",
                "현재 설치 형식에 맞는 원래 이름의 패키지를 선택하세요",
            );
            format!("{prompt}  RayKoi-…-{suffix}")
        })?;
    ensure!(
        version.cmp_precedence(current).is_gt(),
        tr(
            "请选择高于当前版本的安装包。",
            "Choose a package newer than the installed version.",
            "現在のバージョンより新しいパッケージを選択してください。",
            "현재 버전보다 최신 패키지를 선택하세요.",
        )
    );
    Ok(version)
}

fn adjacent_checksum(sums: &Path, name: &str) -> Result<Option<[u8; 32]>> {
    match sums.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) => ensure!(meta.is_file(), "校验清单不是普通文件"),
    }
    let mut bytes = Vec::new();
    fs::File::open(sums)?
        .take(release::MANIFEST_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    release::checksum(&bytes, name).map(Some)
}

fn stage(
    path: &Path,
    suffix: &str,
    current: &Version,
    dir: &Path,
) -> Result<(Version, Verified, bool)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let version = package_version(name, suffix, current)?;
    let sums = path.with_file_name(format!("RayKoi-SHA256SUMS-{version}"));
    let expected = adjacent_checksum(&sums, name).context(tr(
        "校验清单无效或缺少对应的安装包。",
        "The checksum file is invalid or missing the selected package.",
        "チェックサムファイルが無効か、対象パッケージの記載がありません。",
        "체크섬 파일이 잘못되었거나 해당 패키지 항목이 없습니다.",
    ))?;

    // Keep the official basename for extraction. A fresh directory also isolates
    // installers from other files in the source folder, even on a removable drive.
    fs::create_dir_all(dir)?;
    let staged = tempfile::Builder::new()
        .prefix("offline-")
        .tempdir_in(dir)?;
    let mut output = fs::File::create_new(staged.path().join(name))?;
    let (_, digest) = super::copy_and_hash(path, &mut output).context(tr(
        "无法读取或复制离线安装包。",
        "Could not read or copy the package.",
        "パッケージを読み取るかコピーすることができません。",
        "패키지를 읽거나 복사할 수 없습니다.",
    ))?;
    ensure!(
        expected.is_none_or(|hash| hash == digest),
        tr(
            "离线安装包与校验清单中的 SHA-256 不符。",
            "The package does not match the supplied SHA-256 checksum.",
            "パッケージの SHA-256 がチェックサムファイルと一致しません。",
            "패키지의 SHA-256 값이 체크섬 파일과 일치하지 않습니다.",
        )
    );
    output.sync_all()?;
    let path = staged.keep().join(name);
    Ok((version, Verified { path, digest }, expected.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUFFIX: &str = "windows-x64.zip";
    const NAME: &str = "RayKoi-1.2.3-beta.2-windows-x64.zip";
    const SUMS: &str = "RayKoi-SHA256SUMS-1.2.3-beta.2";
    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn requires_a_newer_supported_version_and_exact_package_type() -> Result<()> {
        let current = Version::parse("1.2.3-beta.1")?;
        for version in ["1.2.3-beta.2", "1.2.3", "1.3.0-alpha"] {
            let name = format!("RayKoi-{version}-{SUFFIX}");
            assert_eq!(
                package_version(&name, SUFFIX, &current)?,
                Version::parse(version)?
            );
        }
        for suffix in [
            "windows-x64-setup.exe",
            "linux-x64.tar.gz",
            "linux-x64.AppImage",
            "linux-x64.deb",
        ] {
            let name = format!("RayKoi-1.2.3-{suffix}");
            assert_eq!(
                package_version(&name, suffix, &current)?,
                Version::new(1, 2, 3)
            );
            assert!(package_version(&name, SUFFIX, &current).is_err());
        }
        for name in [
            "RayKoi-1.2.3-alpha-windows-x64.zip",
            "RayKoi-1.2.3-beta.1+build-windows-x64.zip",
            "RayKoi-1.2.3-rc.1-windows-x64.zip",
            "RayKoi-v1.2.3-windows-x64.zip",
            "RayKoi-1.2.3-windows-x64.zip.bak",
            "other-1.2.3-windows-x64.zip",
        ] {
            assert!(package_version(name, SUFFIX, &current).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn stages_an_independent_copy_even_when_selected_from_updates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(NAME);
        fs::write(&source, b"abc")?;
        fs::write(dir.path().join(SUMS), format!("{ABC_SHA256}  {NAME}"))?;
        let (version, file, checked) = stage(&source, SUFFIX, &Version::new(1, 2, 2), dir.path())?;
        assert!(checked);
        assert_eq!(version, Version::parse("1.2.3-beta.2")?);
        assert_ne!(file.path, source);
        assert_eq!(file.path.file_name(), source.file_name());
        assert_eq!(fs::read(&source)?, b"abc");
        fs::write(&source, b"changed")?;
        file.verify(std::io::sink())?;
        fs::write(&file.path, b"tampered")?;
        assert!(file.verify(std::io::sink()).is_err());
        Ok(())
    }

    #[test]
    fn standalone_installer_gets_a_digest_but_no_manifest_claim() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let suffix = "windows-x64-setup.exe";
        let source = dir.path().join(format!("RayKoi-1.2.3-{suffix}"));
        fs::write(&source, b"abc")?;
        let (version, file, checked) = stage(&source, suffix, &Version::new(1, 2, 2), dir.path())?;
        assert!(!checked);
        assert_eq!(version, Version::new(1, 2, 3));
        assert_eq!(file.path.file_name(), source.file_name());
        file.verify(std::io::sink())?;
        fs::write(&file.path, b"xyz")?;
        assert!(file.verify(std::io::sink()).is_err());
        Ok(())
    }

    #[test]
    fn rejects_invalid_or_mismatched_checksums_without_leaving_a_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(NAME);
        let sums = dir.path().join(SUMS);
        fs::write(&source, b"abc")?;
        let import = || stage(&source, SUFFIX, &Version::new(1, 2, 2), dir.path());
        let row = format!("{ABC_SHA256}  {NAME}");
        for invalid in [
            "not a checksum".to_owned(),
            format!("{row}.bak"),
            format!("{row}\n{row}"),
            format!("{row}{}", " ".repeat(release::MANIFEST_LIMIT)),
            format!("{}  {NAME}", "0".repeat(64)),
        ] {
            fs::write(&sums, invalid)?;
            assert!(import().is_err());
            assert_eq!(fs::read_dir(dir.path())?.count(), 2);
            assert_eq!(fs::read(&source)?, b"abc");
        }
        Ok(())
    }
}
