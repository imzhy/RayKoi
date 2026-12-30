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

#[test]
fn tuic_subscription_link_selects_sing_box_and_preserves_tls() {
    let link = format!(
        "tuic://{ID}:demo%40%3A+%2F@[2001:db8::2]:8443/?allow_insecure=0&alpn=h3\
         &congestion_control=bbr&disable_sni=0&sni=server.example&udp_relay_mode=native#TUIC%205"
    );
    let node = parse(&link).unwrap();
    assert!(node.uses_sing_box());
    assert_eq!(node.protocol(), "tuic");
    assert_eq!(node.name, "TUIC 5");
    assert_eq!(node.label(), "TUIC v5 / QUIC / TLS");
    let cfg = config(&node, 1080, 8080);
    assert_eq!(cfg["log"]["disabled"], true);
    for (i, protocol, port) in [(0, "socks", 1080), (1, "http", 8080)] {
        assert_eq!(cfg["inbounds"][i]["listen"], "127.0.0.1");
        assert_eq!(cfg["inbounds"][i]["type"], protocol);
        assert_eq!(cfg["inbounds"][i]["listen_port"], port);
    }
    assert_eq!(
        cfg["outbounds"],
        json!([{
            "tag":"proxy","type":"tuic","server":"2001:db8::2","server_port":8443,
            "uuid":ID,"password":"demo@:+/","congestion_control":"bbr","udp_relay_mode":"native",
            "zero_rtt_handshake":false,
            "tls":{"enabled":true,"insecure":false,"server_name":"server.example","alpn":["h3"],"disable_sni":false}
        }])
    );
    let link = format!("tuic://{ID}%3Ademo@server.example:443?udp-relay-mode=quic&reduce_rtt=1");
    let out = parse(&link).unwrap().outbound();
    assert_eq!(out["tls"]["alpn"], json!(["h3"]));
    assert_eq!(out["tls"]["server_name"], "server.example");
    assert_eq!(out["udp_relay_mode"], "quic");
    assert_eq!(out["zero_rtt_handshake"], true);
}

#[test]
fn hysteria2_aliases_prefer_xray_and_keep_auth_on_the_transport() {
    let link = "hy2://user:p%40ss+%3A%2F@example.org/?sni=tls.example&insecure=0#Demo";
    let node = parse(link).unwrap();
    assert_eq!(node.protocol(), "hysteria2");
    assert_eq!(node.label(), "Hysteria2 / QUIC / TLS");
    assert!(!node.uses_sing_box());
    let cfg = config(&node, 1080, 8080);
    let out = &cfg["outbounds"][0];
    assert_eq!(
        out,
        &parse(&link.replace("hy2:", "hysteria2:"))
            .unwrap()
            .outbound()
    );
    assert_eq!(out["protocol"], "hysteria");
    assert_eq!(
        out["settings"],
        json!({"version":2,"address":"example.org","port":443})
    );
    assert_eq!(
        out["streamSettings"],
        json!({
            "network":"hysteria","security":"tls",
            "hysteriaSettings":{"version":2,"auth":"user:p@ss+:/"},
            "tlsSettings":{"serverName":"tls.example","alpn":["h3"],"useSystemCA":true}
        })
    );
}

#[test]
fn hysteria2_hopping_and_obfuscation_use_xray_finalmask() {
    let link = "hysteria2://demo@[::1]:443,4000-5050?obfs=salamander&obfs-password=p%26q";
    let node = parse(link).unwrap();
    assert!(!node.uses_sing_box());
    assert_eq!(node.address, "::1");
    assert_eq!(node.port, 443);
    let out = node.outbound();
    let mask = &out["streamSettings"]["finalmask"];
    assert_eq!(
        mask["udp"][0],
        json!({"type":"salamander","settings":{"password":"p&q"}})
    );
    assert_eq!(mask["udp"][1]["type"], "udphop");
    assert_eq!(mask["udp"][1]["settings"]["remotePorts"], "443,4000-5050");
    let gecko =
        parse("hy2://demo@host.example:443?mport=5000-6000&obfs=gecko&obfs-password=test").unwrap();
    let mask = &gecko.outbound()["streamSettings"]["finalmask"];
    assert_eq!(mask["udp"][0]["settings"]["packetSize"], "512-1200");
    assert_eq!(mask["udp"][1]["settings"]["remotePorts"], "5000-6000");
}

#[test]
fn quic_rejects_invalid_credentials_and_unsafe_options_without_echoing_links() {
    let tuic = format!("tuic://{ID}:secret@server.example:443");
    for link in [
        "tuic://secret@server.example:443".into(),
        "tuic://invalid:secret@server.example:443".into(),
        format!("tuic://{ID}:@server.example:443"),
        format!("{tuic}?version=4"),
        format!("{tuic}?allow_insecure=1"),
        format!("{tuic}?skip-cert-verify=true"),
        format!("{tuic}?congestion_control=unknown"),
        format!("{tuic}?udp_relay_mode=invalid"),
        format!("{tuic}?sni=one&server_name=two"),
        format!("{tuic}?disable_sni=yes"),
        format!("{tuic}?alpn=h3,%0D"),
        format!("{tuic}?obfs=salamander"),
        "hy2://secret@server.example:0".into(),
        "hy2://secret@server.example:443,65536".into(),
        "hy2://secret@server.example:5000-4000".into(),
        "hy2://secret@server.example:4000-5000?mport=443".into(),
        "hy2://secret@server.example:443/?obfs=salamander".into(),
        "hy2://secret@server.example:443?insecure=true".into(),
        "hy2://secret@server.example:443?security=none".into(),
        "hy2://secret@server.example:443?congestion_control=bbr".into(),
        "hy2://secret@server.example/path".into(),
    ] {
        let error = parse(&link).err().expect("invalid QUIC link accepted");
        let error = format!("{error:#}");
        assert!(!error.contains(ID) && !error.contains("secret"));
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
        "hysteria2://user:example@example.org:443?sni=tls.example".into(),
        "hy2://demo@example.org:443,5000-6000?obfs=salamander&obfs-password=test".into(),
        "hy2://demo@example.org:443?obfs=gecko&obfs-password=test".into(),
        "ss://aes-128-gcm:example@example.org:443".into(),
        format!(
            "ss://2022-blake3-aes-256-gcm:{}@example.org:443",
            general_purpose::STANDARD.encode([7; 32])
        ),
    ] {
        let node = parse(&link).unwrap();
        assert!(!node.uses_sing_box());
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
