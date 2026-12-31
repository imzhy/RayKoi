//! Select only the official artifact for this build. URLs are constructed by
//! the caller from the validated tag and locally generated file names.
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;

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

pub(crate) fn parse(body: &[u8], current: &str, suffix: Option<&str>) -> Result<Option<Release>> {
    let data: Metadata = serde_json::from_slice(body).context("无法解析 GitHub 发布信息")?;
    if data.draft || data.prerelease {
        return Ok(None);
    }
    let tag = data.tag_name;
    ensure!(tag.len() <= 128, "版本标签过长");
    // SemVer's ASCII syntax also keeps the tag within one URL path segment.
    let version =
        Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(&tag)).context("无法识别版本标签")?;
    if !version.pre.is_empty() || !version.cmp_precedence(&Version::parse(current)?).is_gt() {
        return Ok(None);
    }
    let package = match suffix {
        Some(suffix) => select(&data.assets, &version, suffix)?,
        None => None,
    };
    Ok(Some(Release {
        version,
        tag,
        package,
    }))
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
    let Some(asset) = find(&name, 256 * 1024 * 1024)? else {
        return Ok(None);
    };
    let digest = asset
        .digest
        .as_deref()
        .map(|s| sha256(s.strip_prefix("sha256:").context("更新包摘要格式无效")?))
        .transpose()?;
    let manifest =
        find(&format!("RayKoi-SHA256SUMS-{version}"), 64 * 1024)?.map(|a| a.name.clone());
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
    ensure!(body.len() <= 64 * 1024, "校验清单过大");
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
            ensure!(found.is_none(), "校验清单包含重复的更新包");
            found = Some(sha256(hex)?);
        }
    }
    found.context("校验清单缺少对应的更新包")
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
