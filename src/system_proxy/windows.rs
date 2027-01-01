//! WinINet's per-user default LAN connection. Do not edit registry values,
//! connection blobs, WinHTTP machine settings, PAC URL or bypass lists.
use super::Backend;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{mem::size_of, ptr};
use windows_sys::Win32::{Foundation::GlobalFree, Networking::WinInet::*};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Lan {
    flags: u32,
    server: Vec<u16>,
}

pub(super) struct Desktop;

pub(super) fn https_proxy() -> Option<String> {
    manual_proxy(&Desktop.read().ok()?)
}

fn manual_proxy(lan: &Lan) -> Option<String> {
    if lan.flags & PROXY_TYPE_PROXY == 0 {
        return None;
    }
    let servers = String::from_utf16(&lan.server).ok()?;
    servers
        .split(';')
        .filter_map(|entry| {
            // Keys name destinations. HTTPS uses HTTP CONNECT unless the
            // proxy itself has an explicit scheme.
            let (priority, scheme, server) = match entry.split_once('=') {
                Some((k, v)) if k.trim().eq_ignore_ascii_case("https") => (0, "http", v),
                None => (1, "http", entry),
                Some((k, v)) if k.trim().eq_ignore_ascii_case("socks") => (2, "socks5h", v),
                _ => return None,
            };
            let server = server.trim();
            let endpoint = if server.contains("://") {
                server.to_owned()
            } else {
                format!("{scheme}://{server}")
            };
            let url = url::Url::parse(&endpoint).ok()?;
            (url.has_host() && url.port() != Some(0)).then_some((priority, endpoint))
        })
        .min_by_key(|(priority, _)| *priority)
        .map(|(_, endpoint)| endpoint)
}

#[cfg(test)]
#[test]
fn manual_https_proxy_respects_wininet_destinations_and_mode() {
    let parse = |server: &str| {
        manual_proxy(&Lan {
            flags: PROXY_TYPE_PROXY | PROXY_TYPE_DIRECT,
            server: server.encode_utf16().collect(),
        })
    };
    assert_eq!(
        parse("127.0.0.1:8080").as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(
        parse("http=other:80; socks=host:1080; HTTPS = [::1]:8080").as_deref(),
        Some("http://[::1]:8080")
    );
    assert_eq!(
        parse("https=https://proxy:443").as_deref(),
        Some("https://proxy:443")
    );
    assert_eq!(
        parse("socks=host:1080;").as_deref(),
        Some("socks5h://host:1080")
    );
    for invalid in ["", "http=other:80", "https=", "https=proxy:99999"] {
        assert!(parse(invalid).is_none());
    }
    let mut disabled = Desktop::local(10809, 10808);
    disabled.flags = PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT;
    assert!(manual_proxy(&disabled).is_none());
}

#[cfg(test)]
#[test]
fn restore_plan_preserves_other_proxy_owners_and_manual_mode_edits() {
    // Pure planning only. Never touch the user's WinINet settings in tests.
    let before = Lan {
        flags: PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT,
        server: vec![],
    };
    let active = Desktop::local(10809, 10808);
    assert!(Desktop::restore_plan(&before, &active, &active) == before);
    let edited = Desktop::local(11809, 11808);
    assert!(Desktop::restore_plan(&before, &active, &edited) == edited);
    let disabled = Lan {
        flags: PROXY_TYPE_DIRECT,
        ..active.clone()
    };
    let plan = Desktop::restore_plan(&before, &active, &disabled);
    assert_eq!(plan.flags, PROXY_TYPE_DIRECT);
    assert!(plan.server.is_empty());
}

type OptionList = INTERNET_PER_CONN_OPTION_LISTW;
type OptionEntry = INTERNET_PER_CONN_OPTIONW;

fn list(options: &mut [OptionEntry]) -> OptionList {
    OptionList {
        dwSize: size_of::<OptionList>() as u32,
        // Null connection means the default LAN connection, not a dialup VPN.
        pszConnection: ptr::null_mut(),
        dwOptionCount: options.len() as u32,
        dwOptionError: 0,
        pOptions: options.as_mut_ptr(),
    }
}

impl Backend for Desktop {
    type Settings = Lan;

    fn local(http: u16, _socks: u16) -> Lan {
        // A single HTTP proxy in WinINet also handles HTTPS via CONNECT.
        Lan {
            flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
            server: format!("127.0.0.1:{http}").encode_utf16().collect(),
        }
    }

    fn read(&self) -> Result<Lan> {
        let mut items = [OptionEntry::default(); 2];
        items[0].dwOption = INTERNET_PER_CONN_FLAGS_UI;
        items[1].dwOption = INTERNET_PER_CONN_PROXY_SERVER;
        let mut options = list(&mut items);
        let mut size = options.dwSize;
        // SAFETY: both entries and the outer buffer are live through the call.
        // WinINet returns an allocated NUL-terminated UTF-16 string or null.
        unsafe {
            let ok = InternetQueryOptionW(
                ptr::null_mut(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                ptr::from_mut(&mut options).cast(),
                &mut size,
            );
            let address = items[1].Value.pszValue;
            let mut server = Vec::new();
            if !address.is_null() {
                if ok != 0 {
                    while *address.add(server.len()) != 0 {
                        server.push(*address.add(server.len()));
                    }
                }
                GlobalFree(address.cast());
            }
            ensure!(ok != 0, "无法读取 Windows 用户代理设置");
            Ok(Lan {
                flags: items[0].Value.dwValue,
                server,
            })
        }
    }

    fn write(&self, _from: &Lan, to: &Lan) -> Result<()> {
        ensure!(!to.server.contains(&0), "Windows 代理恢复记录无效");
        let mut address = to.server.clone();
        address.push(0);
        let mut items = [OptionEntry::default(); 2];
        // Microsoft recommends reading FLAGS_UI and writing FLAGS.
        items[0].dwOption = INTERNET_PER_CONN_FLAGS;
        items[0].Value.dwValue = to.flags;
        items[1].dwOption = INTERNET_PER_CONN_PROXY_SERVER;
        items[1].Value.pszValue = address.as_mut_ptr();
        let mut options = list(&mut items);
        // SAFETY: options points to the live items array and the server string
        // stays NUL-terminated for the synchronous call. Refresh accepts no data.
        unsafe {
            let ok = InternetSetOptionW(
                ptr::null_mut(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                ptr::from_mut(&mut options).cast(),
                options.dwSize,
            );
            ensure!(ok != 0, "无法写入 Windows 代理设置，请检查组策略");
            for flag in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
                InternetSetOptionW(ptr::null_mut(), flag, ptr::null_mut(), 0);
            }
        }
        Ok(())
    }

    fn restore_plan(before: &Lan, local: &Lan, current: &Lan) -> Lan {
        if current.server != local.server {
            // A new server takes ownership of this connection's mode as well.
            return current.clone();
        }
        Lan {
            flags: if current.flags == local.flags {
                before.flags
            } else {
                current.flags
            },
            server: before.server.clone(),
        }
    }
}
