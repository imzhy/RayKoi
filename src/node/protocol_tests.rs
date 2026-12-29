use super::*;

const ID: &str = "00112233-4455-4677-8899-aabbccddeeff";

fn reality() -> String {
    let key = general_purpose::URL_SAFE_NO_PAD.encode([7; 32]);
    format!(
        "vless://{ID}@[2001:db8::1]:443?type=tcp&security=reality&pbk={key}&sni=site.example&sid=aB12&spx=%2Fa%2Bb&flow=xtls-rprx-vision"
    )
}

fn vmess(value: Value) -> String {
    let payload = general_purpose::STANDARD.encode(value.to_string());
    format!("vmess://{payload}")
}

#[test]
fn vless_tls_and_reality_tcp() {
    let node = parse(&format!(
        "vless://{ID}@example.org:443?security=tls&type=raw"
    ))
    .unwrap();
    let out = &config(&node, 1080, 8080)["outbounds"][0];
    assert_eq!(out["streamSettings"]["network"], "tcp");
    assert!(out["streamSettings"].get("wsSettings").is_none());
    assert!(out["settings"].get("flow").is_none());

    let node = parse(&reality()).unwrap();
    assert_eq!(node.label(), "VLESS / TCP / REALITY / Vision");
    assert_eq!(node.address, "2001:db8::1");
    let out = &config(&node, 1080, 8080)["outbounds"][0];
    assert_eq!(out["settings"]["flow"], "xtls-rprx-vision");
    assert_eq!(out["streamSettings"]["security"], "reality");
    assert_eq!(
        out["streamSettings"]["realitySettings"],
        json!({
            "password": general_purpose::URL_SAFE_NO_PAD.encode([7; 32]),
            "serverName": "site.example", "fingerprint": "chrome", "shortId":"aB12","spiderX":"/a+b"
        })
    );
    for link in [
        reality().replace("type=tcp", "type=ws"),
        reality().replace("sid=aB12", "sid=bad"),
        reality().replace("sid=aB12", "sid=xy"),
        reality().replace("pbk=", "pbk=AAAA"),
        reality().replace("sni=site.example", "sni="),
        reality().replace("security=reality", "security=tls"),
    ] {
        assert!(parse(&link).is_err());
    }
}

#[test]
fn vmess_json_accepts_numeric_fields_and_ws_fallback() {
    let data = json!({
        "v":"2","ps":"节点","add":"::1","port":8443,"id":ID,"aid":"0",
        "net":"ws","type":"none","path":"/a+b","host":"site.example:8080","tls":"tls"
    });
    let node = parse(&vmess(data.clone())).unwrap();
    assert_eq!(node.sni, "site.example");
    assert_eq!(node.name, "节点");
    let out = &config(&node, 1080, 8080)["outbounds"][0];
    assert_eq!(out["protocol"], "vmess");
    assert_eq!(
        out["settings"],
        json!({"address":"::1","port":8443,"id":ID,"security":"auto"})
    );
    assert_eq!(out["streamSettings"]["wsSettings"]["path"], "/a+b");
    assert_eq!(
        out["streamSettings"]["wsSettings"]["host"],
        "site.example:8080"
    );

    for (key, value) in [
        ("allowInsecure", json!(true)),
        ("aid", json!(1)),
        ("host", json!("site.example\r\nX-Test: ok")),
        ("net", json!("kcp")),
        ("scy", json!("none")),
        ("tls", json!("reality")),
    ] {
        let mut invalid = data.clone();
        invalid[key] = value;
        assert!(parse(&vmess(invalid)).is_err());
    }
}

#[test]
fn trojan_preserves_password_and_requires_tls() {
    let link = "trojan://a%40%3A%2F+%25@example.org:443?type=ws&path=/api&sni=tls.example";
    let node = parse(link).unwrap();
    let out = &config(&node, 1080, 8080)["outbounds"][0];
    assert_eq!(out["protocol"], "trojan");
    assert_eq!(out["settings"]["password"], "a@:/+%");
    assert_eq!(
        out["streamSettings"]["tlsSettings"]["serverName"],
        "tls.example"
    );
    for query in [
        "security=none",
        "allowInsecure=true",
        "security=reality",
        "flow=xtls-rprx-vision",
    ] {
        assert!(parse(&format!("{link}&{query}")).is_err());
    }
}

#[test]
fn shadowsocks_sip002_legacy_and_2022() {
    let auth = "aes-256-gcm:demo:@+/%";
    let encoded = general_purpose::URL_SAFE_NO_PAD.encode(auth);
    let legacy = general_purpose::STANDARD.encode(format!("{auth}@[::1]:8080"));
    for link in [
        format!("ss://{encoded}@[::1]:8080/#%E6%B5%8B%E8%AF%95"),
        format!("ss://{legacy}#%E6%B5%8B%E8%AF%95"),
        "ss://aes-256-gcm:demo%3A%40%2B%2F%25@[::1]:8080#%E6%B5%8B%E8%AF%95".into(),
    ] {
        let node = parse(&link).unwrap();
        assert_eq!(node.name, "测试");
        assert!(node.sni.is_empty());
        let out = &config(&node, 1080, 8080)["outbounds"][0];
        assert_eq!(out["protocol"], "shadowsocks");
        assert_eq!(
            out["settings"],
            json!({
                "address":"::1","port":8080,"method":"aes-256-gcm","password":"demo:@+/%"
            })
        );
        assert_eq!(out["streamSettings"]["security"], "none");
    }
    let key = general_purpose::STANDARD
        .encode([255; 16])
        .replace('/', "%2F")
        .replace('=', "%3D");
    assert!(
        parse(&format!(
            "ss://2022-blake3-aes-128-gcm:{key}@test.example:443"
        ))
        .is_ok()
    );
    for link in [
        "ss://aes-256-gcm:secret@test.example:443/?plugin=abc",
        "ss://2022-blake3-aes-128-gcm:secret@test.example:443",
        "ss://unknown:secret@test.example:443",
        "ss://aes-256-gcm:secret%0D@test.example:443",
    ] {
        let error = parse(link)
            .err()
            .expect("invalid Shadowsocks link accepted");
        assert!(!format!("{error:#}").contains("secret"));
    }
}

// Explicit opt-in to launching the external binary. All links are artificial;
// run -test checks configuration only, without opening a connection.
#[test]
#[ignore = "requires the Xray 26.12 binary (RAYKOI_TEST_XRAY)"]
fn xray_accepts_generated_outbounds() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let binary = std::env::var_os("RAYKOI_TEST_XRAY").expect("set RAYKOI_TEST_XRAY");
    for link in [
        reality(),
        format!("vless://{ID}@example.org:443?security=tls&flow=xtls-rprx-vision"),
        format!("vless://{ID}@example.org:443?type=ws&security=tls&path=/ws"),
        vmess(json!({"add":"example.org","port":"443","id":ID,"aid":0})),
        vmess(json!({"add":"example.org","port":"443","id":ID,"net":"ws","tls":"tls"})),
        "trojan://example@example.org:443".into(),
        "trojan://example@example.org:443?type=ws&path=/api".into(),
        "ss://aes-128-gcm:example@example.org:443".into(),
        format!(
            "ss://2022-blake3-aes-256-gcm:{}@example.org:443",
            general_purpose::STANDARD.encode([7; 32])
        ),
    ] {
        let node = parse(&link).unwrap();
        let mut cmd = Command::new(&binary);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .args(["run", "-test", "-format", "json", "-c", "stdin:"])
            .env_remove("XRAY_LOCATION_CONFDIR")
            .env_remove("xray.location.confdir")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let bytes = serde_json::to_vec(&config(&node, 1080, 8080)).unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(
            child.wait().unwrap().success(),
            "Xray rejected {}",
            node.label()
        );
    }
}
