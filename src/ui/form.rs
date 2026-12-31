//! The dialog and link builder share the same list of active fields. Switching
//! transports can leave drafts in hidden inputs, which must never be submitted.
use crate::{
    i18n::{Language, current, tr},
    node,
};
use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::{collections::HashMap, net::Ipv6Addr};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum Protocol {
    #[default]
    Vless,
    Vmess,
    Trojan,
    Shadowsocks,
    Tuic,
    Hysteria2,
}

impl Protocol {
    pub(super) const ALL: [Self; 6] = [
        Self::Vless,
        Self::Vmess,
        Self::Trojan,
        Self::Shadowsocks,
        Self::Tuic,
        Self::Hysteria2,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Vless => "VLESS",
            Self::Vmess => "VMess",
            Self::Trojan => "Trojan",
            Self::Shadowsocks => "Shadowsocks",
            Self::Tuic => "TUIC v5",
            Self::Hysteria2 => "Hysteria2",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Field {
    Name,
    Address,
    Port,
    Uuid,
    Password,
    Transport,
    VlessSecurity,
    VmessSecurity,
    Flow,
    Host,
    Path,
    Sni,
    Alpn,
    Fingerprint,
    RealitySni,
    PublicKey,
    ShortId,
    SpiderX,
    Cipher,
    Method,
    QuicAlpn,
    Congestion,
    Relay,
    DisableSni,
    ZeroRtt,
    HoppingPorts,
    Obfs,
    ObfsPassword,
}

use Field::*;

impl Field {
    pub(super) fn label(self) -> &'static str {
        match self {
            Name => tr("名称", "Name", "名前", "이름"),
            Address => tr("服务器地址", "Server", "サーバー", "서버 주소"),
            Port => tr("端口", "Port", "ポート", "포트"),
            Uuid => "UUID",
            Password => tr("密码", "Password", "パスワード", "비밀번호"),
            Transport => tr("传输方式", "Transport", "転送方式", "전송 방식"),
            VlessSecurity | VmessSecurity => tr("传输安全", "Security", "セキュリティ", "보안"),
            Flow => "Flow",
            Host => "WebSocket Host",
            Path => tr(
                "WebSocket 路径",
                "WebSocket path",
                "WebSocket パス",
                "WebSocket 경로",
            ),
            Sni | RealitySni => "SNI",
            Alpn | QuicAlpn => "ALPN",
            Fingerprint => tr("指纹", "Fingerprint", "フィンガープリント", "지문"),
            PublicKey => tr("公钥", "Public key", "公開鍵", "공개 키"),
            ShortId => "Short ID",
            SpiderX => "SpiderX",
            Cipher | Method => tr("加密方式", "Cipher", "暗号方式", "암호화 방식"),
            Congestion => tr("拥塞控制", "Congestion control", "輻輳制御", "혼잡 제어"),
            Relay => tr(
                "UDP 转发模式",
                "UDP relay mode",
                "UDP 転送モード",
                "UDP 릴레이 모드",
            ),
            DisableSni => tr("禁用 SNI", "Disable SNI", "SNI を無効化", "SNI 사용 안 함"),
            ZeroRtt => "0-RTT",
            HoppingPorts => tr("跳跃端口", "Port hopping", "ポートホッピング", "포트 호핑"),
            Obfs => tr("混淆方式", "Obfuscation", "難読化", "난독화"),
            ObfsPassword => tr(
                "混淆密码",
                "Obfs password",
                "難読化パスワード",
                "난독화 비밀번호",
            ),
        }
    }

    pub(super) fn choices(self) -> &'static [&'static str] {
        match self {
            Transport => &["TCP", "WebSocket"],
            VlessSecurity => &["TLS", "REALITY"],
            VmessSecurity => &["TLS", "none"],
            Flow => &["none", "xtls-rprx-vision", "xtls-rprx-vision-udp443"],
            Cipher => &["auto", "aes-128-gcm", "chacha20-poly1305"],
            Method => &[
                "aes-256-gcm",
                "aes-128-gcm",
                "chacha20-ietf-poly1305",
                "xchacha20-ietf-poly1305",
                "2022-blake3-aes-128-gcm",
                "2022-blake3-aes-256-gcm",
                "2022-blake3-chacha20-poly1305",
            ],
            Congestion => &["cubic", "bbr", "new_reno"],
            Relay => &["native", "quic"],
            ZeroRtt | DisableSni => &["false", "true"],
            Obfs => &["none", "salamander", "gecko"],
            _ => &[],
        }
    }

    pub(super) fn default_value(self) -> &'static str {
        match self {
            Port => "443",
            _ => self.choices().first().copied().unwrap_or_default(),
        }
    }

    pub(super) fn placeholder(self) -> &'static str {
        match self {
            Name => tr(
                "默认使用服务器地址",
                "Defaults to server",
                "既定はサーバー名",
                "기본값은 서버 주소",
            ),
            Address | Sni | RealitySni => "example.com",
            Port => "1–65535",
            Uuid => "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx",
            Host => "example.com:443",
            Path | SpiderX => "/",
            Alpn => "h2,http/1.1",
            QuicAlpn => "h3",
            Fingerprint => "chrome",
            PublicKey => "Base64URL",
            ShortId => "0123456789abcdef",
            HoppingPorts => "443,10000-20000",
            _ => "",
        }
    }

    pub(super) fn required(self) -> bool {
        matches!(
            self,
            Address | Port | Uuid | Password | RealitySni | PublicKey | ObfsPassword
        )
    }

    pub(super) fn secret(self) -> bool {
        matches!(self, Uuid | Password | ObfsPassword)
    }

    fn invalid(self) -> anyhow::Error {
        let label = self.label();
        match current() {
            Language::Chinese => anyhow!("请检查{label}"),
            Language::English => anyhow!("Check {label}."),
            Language::Japanese => anyhow!("{label}の入力を確認してください。"),
            Language::Korean => anyhow!("{label} 입력값을 확인하세요."),
        }
    }
}

pub(super) fn fields(protocol: Protocol, get: impl Fn(Field) -> String) -> Vec<Field> {
    use Protocol::*;
    let mut fields = vec![Name, Address, Port];
    match protocol {
        Vless | Vmess | Trojan => {
            match protocol {
                Vless => fields.extend([Uuid, VlessSecurity]),
                Vmess => fields.extend([Uuid, Cipher, VmessSecurity]),
                _ => fields.push(Password),
            }
            let reality = protocol == Vless && get(VlessSecurity) == "REALITY";
            if !reality {
                fields.push(Transport);
            }
            if !reality && get(Transport) == "WebSocket" {
                fields.extend([Host, Path]);
            } else if protocol == Vless {
                fields.push(Flow);
            }
            if reality {
                fields.extend([RealitySni, ShortId, PublicKey, Fingerprint, SpiderX]);
            } else if protocol != Vmess || get(VmessSecurity) == "TLS" {
                fields.extend([Sni, Alpn, Fingerprint]);
            }
        }
        Shadowsocks => fields.extend([Method, Password]),
        Tuic => fields.extend([
            Uuid, Password, Sni, QuicAlpn, Congestion, Relay, DisableSni, ZeroRtt,
        ]),
        Hysteria2 => {
            fields.extend([Password, Sni, QuicAlpn, HoppingPorts, Obfs]);
            if get(Obfs) != "none" {
                fields.push(ObfsPassword);
            }
        }
    }
    fields
}

fn escape(raw: &str) -> String {
    // Share links preserve literal '+', unlike form-urlencoded query strings.
    const ESCAPE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(raw, ESCAPE).to_string()
}

pub(super) fn link(protocol: Protocol, get: impl Fn(Field) -> String) -> Result<String> {
    use Protocol::*;
    let mut active = HashMap::new();
    for field in fields(protocol, &get) {
        let mut value = get(field);
        if !matches!(field, Password | ObfsPassword) {
            value = value.trim().to_owned();
        }
        ensure!(
            (!field.required() || !value.is_empty())
                && !value.contains(char::is_control)
                && (field.choices().is_empty() || field.choices().contains(&value.as_str())),
            field.invalid()
        );
        active.insert(field, value);
    }
    let value = |field| active.get(&field).map_or("", String::as_str);
    let address = value(Address);
    ensure!(!address.contains('%'), Address.invalid());
    let host = if let Ok(ip) = address.parse::<Ipv6Addr>() {
        format!("[{ip}]")
    } else {
        url::Host::parse(address)
            .map_err(|_| Address.invalid())?
            .to_string()
    };
    let port = value(Port)
        .parse::<std::num::NonZeroU16>()
        .map_err(|_| Port.invalid())?;
    if active.contains_key(&Uuid) {
        uuid::Uuid::parse_str(value(Uuid)).map_err(|_| Uuid.invalid())?;
    }
    let transport = if value(Transport) == "WebSocket" {
        "ws"
    } else {
        "tcp"
    };
    let mut link = match protocol {
        Vmess => {
            let data = serde_json::json!({
                "v": "2", "add": host, "port": port.get(), "id": value(Uuid),
                "net": transport, "tls": value(VmessSecurity).to_ascii_lowercase(),
                "scy": value(Cipher), "host": value(Host), "path": value(Path),
                "sni": value(Sni), "alpn": value(Alpn), "fp": value(Fingerprint),
            });
            format!("vmess://{}", STANDARD.encode(data.to_string()))
        }
        Shadowsocks => {
            let auth = format!("{}:{}", value(Method), value(Password));
            format!("ss://{}@{host}:{port}", escape(&auth))
        }
        Vless | Trojan | Tuic | Hysteria2 => {
            let mut query = vec![];
            let password = escape(value(Password));
            let (scheme, user) = match protocol {
                Vless => {
                    query.push(format!("type={transport}"));
                    query.push(format!(
                        "security={}",
                        value(VlessSecurity).to_ascii_lowercase()
                    ));
                    if value(Flow) != "none" && !value(Flow).is_empty() {
                        query.push(format!("flow={}", value(Flow)));
                    }
                    ("vless", escape(value(Uuid)))
                }
                Trojan => {
                    query.push(format!("type={transport}"));
                    ("trojan", password)
                }
                Tuic => ("tuic", format!("{}:{password}", escape(value(Uuid)))),
                Hysteria2 => ("hysteria2", password),
                _ => unreachable!(),
            };
            for (field, key) in [
                (Sni, "sni"),
                (RealitySni, "sni"),
                (Alpn, "alpn"),
                (QuicAlpn, "alpn"),
                (Fingerprint, "fp"),
                (Host, "host"),
                (Path, "path"),
                (PublicKey, "pbk"),
                (ShortId, "sid"),
                (SpiderX, "spx"),
                (Congestion, "congestion_control"),
                (Relay, "udp_relay_mode"),
                (DisableSni, "disable_sni"),
                (ZeroRtt, "zero_rtt_handshake"),
                (HoppingPorts, "mport"),
                (Obfs, "obfs"),
                (ObfsPassword, "obfs-password"),
            ] {
                if !value(field).is_empty() {
                    query.push(format!("{key}={}", escape(value(field))));
                }
            }
            format!("{scheme}://{user}@{host}:{port}?{}", query.join("&"))
        }
    };
    // Keep the name out of the catalog identity, including for VMess.
    if !value(Name).is_empty() {
        link.push('#');
        link.push_str(&escape(value(Name)));
    }
    node::parse(&link).map_err(|error| {
        anyhow!(
            "{}",
            tr(
                &error.to_string(),
                "Check the protocol settings and field formats.",
                "プロトコルの設定と入力形式を確認してください。",
                "프로토콜 설정과 입력 형식을 확인하세요.",
            )
        )
    })?;
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::{Protocol::*, *};

    const ID: &str = "00112233-4455-4677-8899-aabbccddeeff";
    const PASSWORD: &str = " ?/#@+%:&=密 ";

    fn submit(protocol: Protocol, overrides: &[(Field, &str)]) -> Result<node::Node> {
        let link = link(protocol, |field| {
            let fallback = match field {
                Address => "2001:db8::1",
                Name => "节点 A+#1",
                Uuid => ID,
                Password => PASSWORD,
                _ => field.default_value(),
            };
            overrides
                .iter()
                .find(|(key, _)| *key == field)
                .map_or(fallback, |(_, value)| *value)
                .to_owned()
        })?;
        node::parse(&link)
    }

    #[test]
    fn all_protocols_preserve_ipv6_names_and_credentials() -> Result<()> {
        assert_eq!(Protocol::default(), Vless);
        for protocol in Protocol::ALL {
            let node = submit(protocol, &[])?;
            assert_eq!(node.name, "节点 A+#1");
            assert_eq!(node.address, "2001:db8::1");
            assert_eq!(node.port, 443);
            assert!(node.label().starts_with(protocol.name()));
            let out = node.outbound();
            match protocol {
                Vless | Vmess => assert_eq!(out["settings"]["id"], ID),
                Trojan | Shadowsocks => assert_eq!(out["settings"]["password"], PASSWORD),
                Tuic => {
                    assert_eq!(out["uuid"], ID);
                    assert_eq!(out["password"], PASSWORD);
                }
                Hysteria2 => {
                    assert_eq!(out["streamSettings"]["hysteriaSettings"]["auth"], PASSWORD)
                }
            }
        }
        Ok(())
    }

    #[test]
    fn switching_transport_and_security_excludes_hidden_values() -> Result<()> {
        for protocol in [Vless, Vmess, Trojan] {
            let ws = submit(
                protocol,
                &[
                    (Transport, "WebSocket"),
                    (Path, "/a+b c?ed=1&x=%"),
                    (Host, "ws.example:8443"),
                    (Flow, "xtls-rprx-vision"),
                    (VmessSecurity, "none"),
                    (PublicKey, "invalid"),
                ],
            )?;
            assert_eq!(ws.host, "ws.example:8443");
            assert_eq!(ws.path, "/a+b c?ed=1&x=%");
            assert_eq!(ws.label().contains("TLS"), protocol != Vmess);
        }
        let reality = submit(
            Vless,
            &[
                (Transport, "WebSocket"),
                (Path, "invalid"),
                (Alpn, "h2"),
                (VlessSecurity, "REALITY"),
                (Flow, "xtls-rprx-vision"),
                (RealitySni, "edge.example"),
                (PublicKey, &"A".repeat(43)),
            ],
        )?;
        assert_eq!(reality.label(), "VLESS / TCP / REALITY / Vision");
        assert_eq!(reality.sni, "edge.example");
        Ok(())
    }

    #[test]
    fn obfuscation_password_is_only_required_and_used_when_enabled() -> Result<()> {
        assert!(submit(Hysteria2, &[(Obfs, "gecko")]).is_err());
        let obfs = submit(Hysteria2, &[(Obfs, "gecko"), (ObfsPassword, PASSWORD)])?;
        let stream = &obfs.outbound()["streamSettings"];
        assert_eq!(
            stream["finalmask"]["udp"][0]["settings"]["password"],
            PASSWORD
        );
        let plain = submit(Hysteria2, &[(ObfsPassword, PASSWORD)])?;
        assert!(
            plain.outbound()["streamSettings"]
                .get("finalmask")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn malformed_fields_cannot_change_the_authority_or_leak_secrets() {
        for invalid in [
            (Address, ""),
            (Address, "host@elsewhere"),
            (Address, "host:8443"),
            (Address, "host#name"),
            (Address, "host%23name"),
            (Port, "0"),
            (Port, "65536"),
            (Uuid, "bad"),
            (Alpn, "invalid,"),
        ] {
            let error = submit(Vless, &[invalid])
                .err()
                .expect("invalid input accepted");
            assert!(!format!("{error:#}").contains(ID));
        }
        assert!(submit(Trojan, &[(Password, "")]).is_err());
        assert!(submit(Shadowsocks, &[(Method, "2022-blake3-aes-128-gcm")]).is_err());
    }
}
