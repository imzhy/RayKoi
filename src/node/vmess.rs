//! VMess v2 Base64 JSON sharing format. "type" here means the header, not the transport.
use super::*;

fn field(value: &Value, key: &str) -> Result<String> {
    match &value[key] {
        Value::Null => Ok(String::new()),
        Value::Number(n) => Ok(n.to_string()),
        Value::String(s) if !s.contains(char::is_control) => Ok(s.clone()),
        _ => bail!("VMess 节点字段格式无效"),
    }
}

pub(super) fn parse(body: &str) -> Result<Node> {
    let (raw, fragment) = body.split_once('#').unwrap_or((body, ""));
    let json = b64(&decode(raw)?)?;
    let value: Value =
        serde_json::from_str(&json).map_err(|_| anyhow::anyhow!("VMess JSON 格式无效"))?;
    let fields = value.as_object().context("VMess 节点必须是 JSON 对象")?;
    ensure!(
        matches!(field(&value, "v")?.as_str(), "" | "2"),
        "仅支持 VMess v2 分享格式"
    );
    for (key, option) in fields {
        match key.to_ascii_lowercase().as_str() {
            "allowinsecure" | "insecure" | "skipcertverify" | "skip-cert-verify" => {
                ensure!(
                    option.as_bool() == Some(false)
                        || matches!(
                            field(&value, key)?.to_ascii_lowercase().as_str(),
                            "0" | "false"
                        ),
                    "不支持跳过 TLS 证书验证"
                );
            }
            "aid" | "alterid" => ensure!(
                matches!(field(&value, key)?.as_str(), "" | "0"),
                "仅支持 VMess AEAD（alterId=0）"
            ),
            "security" => ensure!(
                field(&value, key)?.is_empty(),
                "VMess v2 使用 scy 指定加密方式，tls 指定传输安全"
            ),
            _ => {}
        }
    }
    let address = server_name(&field(&value, "add")?)?;
    let port = field(&value, "port")?
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .context("VMess 服务器端口无效")?;
    let id = uuid(&field(&value, "id")?)?;
    let cipher = match field(&value, "scy")?.as_str() {
        "" | "auto" => "auto",
        "aes-128-gcm" => "aes-128-gcm",
        "chacha20-poly1305" => "chacha20-poly1305",
        _ => bail!("不支持该 VMess 加密方式"),
    }
    .to_owned();
    let name = if fragment.is_empty() {
        field(&value, "ps")?
    } else {
        decode(fragment)?
    };
    let mut params = Params::new();
    for (key, param) in [
        ("net", "type"),
        ("type", "header"),
        ("tls", "security"),
        ("sni", "sni"),
        ("fp", "fp"),
        ("alpn", "alpn"),
        ("host", "host"),
        ("path", "path"),
    ] {
        let text = field(&value, key)?;
        if !text.is_empty() {
            params.insert(param, text);
        }
    }
    if params
        .get("security")
        .is_some_and(|v| v.eq_ignore_ascii_case("tls"))
        && !params.contains_key("sni")
        && let Some(host) = params.get("host")
    {
        let authority = ws_host(host)?;
        let url =
            Url::parse(&format!("http://{authority}")).context("VMess WebSocket Host 无效")?;
        params.insert(
            "sni",
            url.host_str()
                .context("VMess WebSocket Host 无效")?
                .to_owned(),
        );
    }
    build(Auth::Vmess { id, cipher }, address, port, name, params)
}
