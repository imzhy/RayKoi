//! KDE Plasma uses KIO's kioslaverc. Only manage the three proxy endpoints
//! and proxy mode. Do not change exclusions, PAC URLs or unrelated groups.
use super::Backend;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    path::Path,
    process::{Command, Stdio},
};

const TOOLS: &str = "请安装同一版本的 kreadconfig 和 kwriteconfig 工具（KConfig 6 或 5）";
type ToolPair = (&'static str, &'static str);
const KF6: ToolPair = ("/usr/bin/kreadconfig6", "/usr/bin/kwriteconfig6");
const KF5: ToolPair = ("/usr/bin/kreadconfig5", "/usr/bin/kwriteconfig5");

fn select_tools(version: &str, exists: impl Fn(&str) -> bool) -> Option<ToolPair> {
    let pairs = if version == "5" {
        [KF5, KF6]
    } else {
        [KF6, KF5]
    };
    pairs
        .into_iter()
        .find(|(reader, writer)| exists(reader) && exists(writer))
}

fn tools() -> Result<ToolPair> {
    let version = env::var("KDE_SESSION_VERSION").unwrap_or_default();
    select_tools(&version, |path| Path::new(path).is_file()).context(TOOLS)
}

const KEYS: [&str; 4] = ["httpProxy", "httpsProxy", "socksProxy", "ProxyType"];
const ABSENT: &str = "__raykoi_kde_key_unset_091f92__";
type Values = [Option<String>; KEYS.len()];

pub(super) struct Plasma {
    #[cfg(test)]
    home: Option<tempfile::TempDir>,
}

pub(super) const DESKTOP: Plasma = Plasma {
    #[cfg(test)]
    home: None,
};

pub(super) fn https_proxy() -> Option<String> {
    DESKTOP.manual_proxy()
}

fn proxy_url(value: &str, fallback: &str) -> Option<String> {
    validate(value).ok()?;
    let value = value.trim();
    let (scheme, address) = value.split_once("://").unwrap_or((fallback, value));
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        "socks" | "socks5" | "socks5h" => "socks5h",
        _ => return None,
    };
    // KIO normally stores the port after a space. Also accept a URL
    // written directly into kioslaverc with a colon before the port.
    let address = address.strip_suffix('/').unwrap_or(address);
    let (host, port) = address.rsplit_once([' ', ':'])?;
    let host = host
        .parse::<std::net::Ipv6Addr>()
        .map(url::Host::Ipv6)
        .or_else(|_| url::Host::parse(host))
        .ok()?;
    let port = port.parse::<std::num::NonZeroU16>().ok()?;
    Some(format!("{scheme}://{host}:{port}"))
}

impl Plasma {
    fn manual_proxy(&self) -> Option<String> {
        if self.read_key("ProxyType").ok()?? != "1" {
            return None;
        }
        [
            ("httpsProxy", "http"),
            ("httpProxy", "http"),
            ("socksProxy", "socks5h"),
        ]
        .into_iter()
        .find_map(|(key, fallback)| proxy_url(&self.read_key(key).ok()??, fallback))
    }

    fn tool(&self, binary: &str) -> Result<Command> {
        let mut cmd = Command::new(binary);
        cmd.stdin(Stdio::null()).stderr(Stdio::null());
        #[cfg(test)]
        {
            // Never run KConfig commands against the user's home in a test.
            let path = self.home.as_ref().context("需要隔离的测试目录")?.path();
            ensure!(path.is_absolute(), "测试目录必须是绝对路径");
            for key in ["HOME", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS"] {
                cmd.env(key, path);
            }
            cmd.env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
        }
        Ok(cmd)
    }

    fn command(&self, binary: &str, key: &str) -> Result<Command> {
        let mut cmd = self.tool(binary)?;
        cmd.args([
            "--file",
            "kioslaverc",
            "--group",
            "Proxy Settings",
            "--key",
            key,
        ]);
        Ok(cmd)
    }

    fn read_key(&self, key: &str) -> Result<Option<String>> {
        let output = self
            .command(tools()?.0, key)?
            .args(["--default", ABSENT])
            .output()
            .context(TOOLS)?;
        ensure!(output.status.success(), "无法读取 KDE 系统代理");
        let text = String::from_utf8(output.stdout)
            .map_err(|_| anyhow::anyhow!("KDE 系统代理编码无效"))?;
        let value = text.strip_suffix('\n').context("KDE 配置工具输出无效")?;
        if value == ABSENT {
            return Ok(None);
        }
        Ok(Some(value.to_owned()))
    }

    fn write_key(&self, key: &str, value: Option<&str>) -> Result<()> {
        let mut cmd = self.command(tools()?.1, key)?;
        match value {
            Some(text) => {
                validate(text)?;
                cmd.args(["--", text]);
            }
            None => {
                cmd.arg("--delete");
            }
        }
        let status = cmd.stdout(Stdio::null()).status().context(TOOLS)?;
        ensure!(
            status.success(),
            "无法写入 KDE 代理，请检查 kioslaverc 权限及策略"
        );
        Ok(())
    }
}

// Restoring a proxy URL with embedded credentials would expose them in argv
// and in the journal. Preserve such setups by declining automatic switching.
fn validate(value: &str) -> Result<()> {
    ensure!(
        !value.contains('@'),
        "原 KDE 代理地址包含用户信息，请手动设置代理"
    );
    ensure!(
        value.len() <= 4096 && !value.contains(char::is_control),
        "KDE 系统代理设置无效"
    );
    Ok(())
}

#[cfg(not(test))]
fn notify() {
    // KIO clients cache proxy settings. A missing or closed session bus must
    // not prevent restoration of the on-disk settings during logout.
    let _ = Command::new("/usr/bin/dbus-send")
        .args([
            "--session",
            "--type=signal",
            "/KIO/Scheduler",
            "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
            "string:",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

impl Backend for Plasma {
    const JOURNAL: &'static str = "system-proxy-kde.json";
    type Settings = Values;

    fn local(http: u16, socks: u16) -> Values {
        // KProtocolManager stores a space between the proxy URL and port.
        let proxy = format!("http://127.0.0.1 {http}");
        [
            proxy.clone(),
            proxy,
            format!("socks://127.0.0.1 {socks}"),
            "1".into(),
        ]
        .map(Some)
    }

    fn read(&self) -> Result<Values> {
        let mut values = Values::default();
        for (value, key) in values.iter_mut().zip(KEYS) {
            *value = self.read_key(key)?;
        }
        Ok(values)
    }

    fn snapshot(&self) -> Result<Values> {
        let values = self.read()?;
        // Only back up values safe to restore. Later edits containing user
        // information must not block restoration of the other endpoints.
        for value in values.iter().flatten() {
            validate(value)?;
        }
        Ok(values)
    }

    fn write(&self, from: &Values, to: &Values) -> Result<()> {
        // Do not enable manual mode until all the endpoints are set.
        // Older tools without --delete cannot restore absent keys.
        if from.iter().any(Option::is_none) {
            let help = self
                .tool(tools()?.1)?
                .arg("--help")
                .output()
                .context(TOOLS)?;
            ensure!(
                help.status.success() && String::from_utf8_lossy(&help.stdout).contains("--delete"),
                "请安装支持 --delete 的 kwriteconfig"
            );
        }
        for (i, key) in KEYS.iter().enumerate() {
            if from[i] != to[i] {
                ensure!(
                    self.read_key(key)? == from[i],
                    "KDE 系统代理已被外部修改，请重试"
                );
                self.write_key(key, to[i].as_deref())?;
            }
        }
        #[cfg(not(test))]
        notify();
        Ok(())
    }

    fn restore_plan(before: &Values, local: &Values, current: &Values) -> Values {
        // KIO stores host and port as one string per protocol.
        std::array::from_fn(|i| {
            if current[i] == local[i] {
                before[i].clone()
            } else {
                current[i].clone()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_proxy::{FILE, enable, recover_with};

    #[test]
    fn read_kio_endpoints_and_plain_urls() {
        for (value, expected) in [
            ("http://proxy.example 8080", "http://proxy.example:8080"),
            ("https://proxy.example:8443/", "https://proxy.example:8443"),
            ("[::1]:3128", "http://[::1]:3128"),
            ("socks://::1 1080", "socks5h://[::1]:1080"),
        ] {
            assert_eq!(proxy_url(value, "http").as_deref(), Some(expected));
        }
        for value in [
            "http://user:pass@proxy.example 8080",
            "file://proxy.example 8080",
            "proxy.example/path 8080",
            "proxy.example 65536",
            "proxy.example 0",
            "",
        ] {
            assert_eq!(proxy_url(value, "http"), None);
        }
    }

    #[test]
    fn prefer_matching_config_tools_and_never_mix_versions() {
        assert_eq!(select_tools("5", |_| true), Some(KF5));
        assert_eq!(select_tools("6", |_| true), Some(KF6));
        assert_eq!(select_tools("", |_| true), Some(KF6));
        assert_eq!(select_tools("5", |p| p != KF5.0), Some(KF6));
        assert_eq!(select_tools("6", |p| p != KF6.1), Some(KF5));
        assert_eq!(select_tools("6", |p| p == KF5.0 || p == KF6.1), None);
        assert!(DESKTOP.tool("/usr/bin/kwriteconfig6").is_err());
    }

    #[test]
    fn kde_restores_only_owned_values() {
        let before = [
            None,
            Some("".into()),
            Some("socks://old.example 9000".into()),
            Some("2".into()),
        ];
        let local = Plasma::local(10809, 10808);
        assert_eq!(local[1].as_deref(), Some("http://127.0.0.1 10809"));
        assert_eq!(local[2].as_deref(), Some("socks://127.0.0.1 10808"));
        let mut current = local.clone();
        current[0] = Some("http://user:pass@manual.example 8000".into());
        current[3] = Some("0".into());
        let mut expected = before.clone();
        expected[0] = current[0].clone();
        expected[3] = current[3].clone();
        assert_eq!(Plasma::restore_plan(&before, &local, &current), expected);
        assert!(validate("http://user:pass@example.org 8080").is_err());
    }

    #[test]
    fn isolated_kioslaverc_restores_absent_and_empty_values_after_crash() -> Result<()> {
        if tools().is_err() {
            eprintln!(
                "Install matching kreadconfig and kwriteconfig tools for the isolated KConfig test"
            );
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let plasma = Plasma {
            home: Some(tempfile::tempdir()?),
        };
        let path = plasma.home.as_ref().unwrap().path().join("kioslaverc");
        std::fs::write(
            &path,
            "[Proxy Settings]\nProxyType=2\nsocksProxy=\nNoProxyFor=localhost\n",
        )?;
        let mut before = plasma.read()?;
        assert_eq!(before[0], None);
        assert_eq!(before[2], Some(String::new()));
        assert_eq!(before[3].as_deref(), Some("2"));
        assert_eq!(plasma.manual_proxy(), None);
        enable(&plasma, dir.path(), 10809, 10808)?;
        assert!(!dir.path().join(FILE).exists());
        assert!(dir.path().join(Plasma::JOURNAL).exists());
        assert_eq!(plasma.read()?, Plasma::local(10809, 10808));
        before[0] = Some("http://manual.example 8000".into());
        plasma.write_key("httpProxy", before[0].as_deref())?;
        assert_eq!(
            plasma.manual_proxy().as_deref(),
            Some("http://127.0.0.1:10809")
        );
        recover_with(&plasma, dir.path())?;
        assert_eq!(plasma.read()?, before);
        assert!(!dir.path().join(Plasma::JOURNAL).exists());
        assert!(std::fs::read_to_string(path)?.contains("NoProxyFor=localhost"));
        Ok(())
    }
}
