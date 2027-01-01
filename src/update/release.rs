//! Select only the official artifact for this build. URLs are constructed by
//! the caller from the validated tag and locally generated file names.
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;

pub(crate) const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
pub(crate) const MANIFEST_LIMIT: usize = 64 * 1024;

pub(crate) fn preview_label(pre: &str) -> Option<&'static str> {
    let channel = pre.split('.').next()?;
    ["Alpha", "Beta"]
        .into_iter()
        .find(|label| channel.eq_ignore_ascii_case(label))
}

// Recheck the downloaded artifact in the updater process before installation.
pub(super) fn package_version(name: &str, suffix: &str, current: &Version) -> Result<Version> {
    let version = name
        .strip_prefix("RayKoi-")
        .and_then(|s| s.strip_suffix(suffix))
        .and_then(|s| s.strip_suffix('-'))
        .filter(|s| s.len() <= 128)
        .and_then(|s| Version::parse(s).ok())
        .filter(|v| v.pre.is_empty() || preview_label(&v.pre).is_some())
        .context("安装包名称、版本或安装格式无效")?;
    ensure!(
        version.cmp_precedence(current).is_gt(),
        "安装包版本未高于当前版本"
    );
    Ok(version)
}

#[derive(Debug, Clone)]
pub(crate) struct Release {
    pub version: Version,
    pub tag: String,
    pub package: Option<Package>,
}

#[derive(Debug, Clone)]
pub(crate) struct Package {
    pub name: String,
    pub size: u64,
    pub digest: Option<[u8; 32]>,
    pub manifest: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

impl Metadata {
    fn version(&self) -> Result<Version> {
        let tag = &self.tag_name;
        ensure!(tag.len() <= 128, "版本标签过长");
        // SemVer's ASCII syntax also keeps the tag within one URL path segment.
        Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag)).context("无法识别版本标签")
    }

    fn release(self, version: Version, suffix: Option<&str>) -> Result<Release> {
        let package = match suffix {
            Some(suffix) => select(&self.assets, &version, suffix)?,
            None => None,
        };
        Ok(Release {
            version,
            tag: self.tag_name,
            package,
        })
    }
}

pub(crate) fn parse(body: &[u8], current: &str, suffix: Option<&str>) -> Result<Option<Release>> {
    let data: Metadata = serde_json::from_slice(body).context("无法解析 GitHub 发布信息")?;
    if data.draft || data.prerelease {
        return Ok(None);
    }
    let version = data.version()?;
    if !version.pre.is_empty() || !version.cmp_precedence(&Version::parse(current)?).is_gt() {
        return Ok(None);
    }
    data.release(version, suffix).map(Some)
}

pub(crate) fn parse_list(
    body: &[u8],
    current: &str,
    suffix: Option<&str>,
) -> Result<Option<Release>> {
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(body).context("无法解析 GitHub 发布列表")?;
    let current = Version::parse(current)?;
    // A stable patch may be published after the next minor version's beta.
    // Rank versions before validating the selected release's assets.
    entries
        .into_iter()
        .filter_map(|entry| {
            let data: Metadata = serde_json::from_value(entry).ok()?;
            let version = data.version().ok()?;
            let eligible = if version.pre.is_empty() {
                !data.prerelease
            } else {
                preview_label(&version.pre).is_some()
            };
            (!data.draft && eligible && version.cmp_precedence(&current).is_gt())
                .then_some((version, data))
        })
        .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
        .map(|(version, data)| data.release(version, suffix))
        .transpose()
}

fn select(assets: &[Asset], version: &Version, suffix: &str) -> Result<Option<Package>> {
    let find = |name: &str, limit: u64| -> Result<Option<&Asset>> {
        let mut matching = assets.iter().filter(|a| a.name == name);
        let asset = matching.next();
        ensure!(matching.next().is_none(), "发布文件重复");
        let uploaded = asset.filter(|a| a.state == "uploaded");
        if let Some(a) = uploaded {
            ensure!((1..=limit).contains(&a.size), "发布文件大小异常");
        }
        Ok(uploaded)
    };
    let name = format!("RayKoi-{version}-{suffix}");
    let Some(asset) = find(&name, PACKAGE_LIMIT)? else {
        return Ok(None);
    };
    let digest = asset
        .digest
        .as_deref()
        .map(|s| sha256(s.strip_prefix("sha256:").context("安装包摘要格式无效")?))
        .transpose()?;
    let sums = format!("RayKoi-SHA256SUMS-{version}");
    let manifest = find(&sums, MANIFEST_LIMIT as u64)?.map(|_| sums);
    if digest.is_none() && manifest.is_none() {
        return Ok(None);
    }
    Ok(Some(Package {
        name,
        size: asset.size,
        digest,
        manifest,
    }))
}

fn sha256(hex: &str) -> Result<[u8; 32]> {
    ensure!(
        hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "SHA-256 校验值无效"
    );
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
    }
    Ok(bytes)
}

pub(crate) fn checksum(body: &[u8], name: &str) -> Result<[u8; 32]> {
    ensure!(body.len() <= MANIFEST_LIMIT, "校验清单过大");
    let text = std::str::from_utf8(body).context("校验清单编码无效")?;
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split_ascii_whitespace();
        let (Some(hex), Some(file), None) = (fields.next(), fields.next(), fields.next()) else {
            anyhow::bail!("校验清单格式无效");
        };
        if file.strip_prefix('*').unwrap_or(file) == name {
            ensure!(found.is_none(), "校验清单包含重复的安装包");
            found = Some(sha256(hex)?);
        }
    }
    found.context("校验清单缺少对应的安装包")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SUFFIX: &str = "windows-x64-setup.exe";
    const NAME: &str = "RayKoi-0.10.0-windows-x64-setup.exe";
    const SUMS: &str = "RayKoi-SHA256SUMS-0.10.0";

    fn metadata(tag: &str, assets: &[Value]) -> Value {
        json!({"tag_name":tag, "draft":false, "prerelease":false, "assets":assets})
    }

    fn asset(name: &str) -> Value {
        json!({"name":name, "state":"uploaded", "size":123, "digest":null,
               "browser_download_url":"https://example.invalid/evil.exe"})
    }

    fn check(data: Value) -> Result<Option<Release>> {
        parse(data.to_string().as_bytes(), "0.9.9+local", Some(SUFFIX))
    }

    fn preview(tag: &str) -> Value {
        let mut entry = metadata(tag, &[]);
        entry["prerelease"] = true.into();
        entry
    }

    fn check_list(entries: Vec<Value>, current: &str) -> Result<Option<Release>> {
        parse_list(&serde_json::to_vec(&entries)?, current, Some(SUFFIX))
    }

    #[test]
    fn handoff_requires_a_newer_supported_version_and_exact_package_type() -> Result<()> {
        const ZIP: &str = "windows-x64.zip";
        let current = Version::parse("1.2.3-beta.1")?;
        for version in ["1.2.3-beta.2", "1.2.3", "1.3.0-alpha"] {
            let name = format!("RayKoi-{version}-{ZIP}");
            assert_eq!(
                package_version(&name, ZIP, &current)?,
                Version::parse(version)?
            );
        }
        for suffix in [
            SUFFIX,
            "linux-x64.tar.gz",
            "linux-x64.AppImage",
            "linux-x64.deb",
        ] {
            let name = format!("RayKoi-1.2.3-{suffix}");
            assert_eq!(
                package_version(&name, suffix, &current)?,
                Version::new(1, 2, 3)
            );
            assert!(package_version(&name, ZIP, &current).is_err());
        }
        for name in [
            "RayKoi-1.2.3-alpha-windows-x64.zip",
            "RayKoi-1.2.3-beta.1+build-windows-x64.zip",
            "RayKoi-1.2.3-rc.1-windows-x64.zip",
            "RayKoi-v1.2.3-windows-x64.zip",
            "RayKoi-1.2.3-windows-x64.zip.bak",
            "other-1.2.3-windows-x64.zip",
        ] {
            assert!(package_version(name, ZIP, &current).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn preview_labels_match_only_the_channel_identifier() {
        for pre in ["alpha", "Alpha.1", "ALPHA.2.3"] {
            assert_eq!(preview_label(pre), Some("Alpha"));
        }
        for pre in ["beta", "Beta.12", "BETA.4"] {
            assert_eq!(preview_label(pre), Some("Beta"));
        }
        for pre in ["", "alphabet", "beta2", "rc.beta", "nightly"] {
            assert_eq!(preview_label(pre), None);
        }
    }

    #[test]
    fn inclusive_checks_use_semver_precedence_across_channels() -> Result<()> {
        for (current, next) in [
            ("1.0.0", preview("v1.1.0-alpha")),
            ("1.1.0-alpha", preview("v1.1.0-beta")),
            ("1.1.0-beta", metadata("v1.1.0", &[])),
            ("1.1.0-beta", preview("v1.1.1-alpha.1")),
        ] {
            let tag = next["tag_name"].as_str().unwrap().to_owned();
            let release = check_list(vec![next], current)?.unwrap();
            assert_eq!(release.tag, tag);
        }
        let mut entries = vec![
            metadata("v1.0.1", &[]),
            preview("v1.1.0-beta.10"),
            preview("v1.1.0-beta.2"),
            preview("v1.1.0-alpha.15"),
        ];
        let best = check_list(entries.clone(), "1.0.0")?.unwrap();
        assert_eq!(best.tag, "v1.1.0-beta.10");
        entries.insert(0, metadata("v1.1.0", &[]));
        assert_eq!(check_list(entries, "1.0.0")?.unwrap().tag, "v1.1.0");
        Ok(())
    }

    #[test]
    fn inclusive_checks_ignore_unrelated_and_ineligible_entries() -> Result<()> {
        let mut draft = preview("v3.0.0-beta");
        draft["draft"] = true.into();
        let mut entries = vec![
            draft,
            preview("v2.0.0"),
            preview("v2.0.0-rc.1"),
            metadata("v2.0.0-nightly", &[]),
            metadata("v2.0.0/..", &[]),
            metadata("nightly", &[]),
            json!({"tag_name": "v3.0.0"}),
            metadata("v1.0.0", &[]),
            preview("v1.1.0-alpha"),
            preview("v1.1.0-beta.1+build"),
        ];
        assert!(check_list(entries.clone(), "1.1.0-beta.1")?.is_none());
        entries.push(metadata("v1.1.0-beta.2", &[]));
        let release = check_list(entries, "1.1.0-beta.1")?.unwrap();
        assert_eq!(release.tag, "v1.1.0-beta.2");
        assert!(release.package.is_none());
        assert!(parse_list(b"{}", "1.0.0", None).is_err());
        Ok(())
    }

    #[test]
    fn preview_assets_use_the_full_version_and_require_verification() -> Result<()> {
        let name = "RayKoi-1.0.0-beta.2-windows-x64-setup.exe";
        let sums = "RayKoi-SHA256SUMS-1.0.0-beta.2";
        let mut entry = preview("v1.0.0-beta.2");
        entry["assets"] = json!([asset(name), asset(sums)]);
        let release = check_list(vec![entry.clone()], "1.0.0-alpha")?.unwrap();
        let package = release.package.unwrap();
        assert_eq!(package.name, name);
        assert_eq!(package.manifest.as_deref(), Some(sums));
        entry["assets"][0]["digest"] = "sha256:ff".into();
        assert!(check_list(vec![entry], "1.0.0-alpha").is_err());
        Ok(())
    }

    #[test]
    fn only_newer_stable_releases_are_offered() -> Result<()> {
        for tag in ["0.10.0", "v0.10.0", "V0.10.0"] {
            let release = check(metadata(tag, &[]))?.unwrap();
            assert_eq!(release.version, Version::new(0, 10, 0));
            assert_eq!(release.tag, tag);
        }
        for tag in ["v0.9.9", "0.9.9+new", "0.9.7", "v2.0.0-beta.1"] {
            assert!(check(metadata(tag, &[]))?.is_none());
        }
        for flag in ["draft", "prerelease"] {
            let mut data = metadata("v2.0.0", &[]);
            data[flag] = true.into();
            assert!(check(data)?.is_none());
        }
        for bad in [
            "v1",
            "v01.0.0",
            "v1.2.3/..",
            "1.2.3%2F",
            "1.2.3?x",
            "1.2.3#x",
        ] {
            assert!(check(metadata(bad, &[])).is_err());
        }
        Ok(())
    }

    #[test]
    fn exact_package_with_one_or_both_verification_sources() -> Result<()> {
        let mut file = asset(NAME);
        for extras in [
            vec![asset("RayKoi-0.10.0-windows-x64.zip"), asset(SUMS)],
            vec![
                asset("RayKoi-0.10.0-windows-x64-setup.exe.bak"),
                asset(SUMS),
            ],
            vec![file.clone(), asset("RayKoi-SHA256SUMS-0.9.9")],
        ] {
            assert!(
                check(metadata("v0.10.0", &extras))?
                    .unwrap()
                    .package
                    .is_none()
            );
        }
        for (api, sums) in [(false, true), (true, false), (true, true)] {
            let mut files = vec![file.clone()];
            if api {
                files[0]["digest"] = format!("sha256:{}", "aB".repeat(32)).into();
            }
            if sums {
                files.push(asset(SUMS));
            }
            let data = metadata("v0.10.0", &files);
            let unsupported = parse(data.to_string().as_bytes(), "0.9.9", None)?.unwrap();
            assert!(unsupported.package.is_none());
            let package = check(data)?.unwrap().package.unwrap();
            assert_eq!(package.name, NAME);
            assert_eq!(package.size, 123);
            assert_eq!(package.digest, api.then_some([0xab; 32]));
            assert_eq!(package.manifest.as_deref(), sums.then_some(SUMS));
        }
        file["state"] = "starter".into();
        let unfinished = metadata("v0.10.0", &[file, asset(SUMS)]);
        assert!(check(unfinished)?.unwrap().package.is_none());
        Ok(())
    }

    #[test]
    fn rejects_invalid_digests_sizes_and_duplicate_assets() {
        for invalid in [
            "md5:1234",
            "sha256:ff",
            &format!("sha256:{}", "+1".repeat(32)),
        ] {
            let mut file = asset(NAME);
            file["digest"] = invalid.into();
            assert!(check(metadata("v0.10.0", &[file, asset(SUMS)])).is_err());
        }
        for (name, size) in [(NAME, 0), (NAME, 256 * 1024 * 1024 + 1), (SUMS, 65537)] {
            let mut files = [asset(NAME), asset(SUMS)];
            files[usize::from(name == SUMS)]["size"] = size.into();
            assert!(check(metadata("v0.10.0", &files)).is_err());
        }
        for name in [NAME, SUMS] {
            let files = [asset(NAME), asset(SUMS), asset(name)];
            assert!(check(metadata("v0.10.0", &files)).is_err());
        }
    }

    #[test]
    fn manifest_requires_a_unique_exact_match() -> Result<()> {
        let hash = "aB".repeat(32);
        let lines = format!("\u{feff}{hash}  {NAME}.bak\r\n{hash} *{NAME}\r\n");
        assert_eq!(checksum(lines.as_bytes(), NAME)?, [0xab; 32]);
        let row = format!("{hash}  {NAME}");
        assert_eq!(checksum(row.as_bytes(), NAME)?, [0xab; 32]);
        for bad in [
            format!("{row}.bak"),
            format!("{row}\n{row}"),
            format!("{row}\n{}  {NAME}", "01".repeat(32)),
            format!("{row} extra"),
            format!("abc  {NAME}"),
        ] {
            assert!(checksum(bad.as_bytes(), NAME).is_err());
        }
        assert!(checksum(&[0; 65537], NAME).is_err());
        Ok(())
    }
}
