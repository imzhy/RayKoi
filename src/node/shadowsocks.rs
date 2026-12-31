//! SIP002 userinfo (plain or Base64) and legacy Base64 of the entire authority.
use super::*;

pub(super) fn parse(body: &str) -> Result<Node> {
    let (body, fragment) = body.split_once('#').unwrap_or((body, ""));
    ensure!(!body.contains('?'), "暂不支持 Shadowsocks 插件或查询参数");
    let legacy;
    let (auth, endpoint) = if let Some((raw, endpoint)) = body.rsplit_once('@') {
        let auth = decode(raw)?;
        let auth = if auth.contains(':') {
            auth
        } else {
            b64(&auth)?
        };
        (auth, endpoint)
    } else {
        legacy = b64(&decode(body)?)?;
        let (auth, endpoint) = legacy
            .rsplit_once('@')
            .context("Shadowsocks 地址格式无效")?;
        (auth.to_owned(), endpoint)
    };
    ensure!(
        !auth.contains(char::is_control) && !endpoint.contains(char::is_control),
        "Shadowsocks 节点包含控制字符"
    );
    let url = Url::parse(&format!("ss://{endpoint}")).context("Shadowsocks 地址格式无效")?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && matches!(url.path(), "" | "/"),
        "Shadowsocks 地址格式无效"
    );
    let address = server_name(&decode(url.host_str().context("缺少服务器地址")?)?)?;
    let port = url
        .port()
        .filter(|p| *p != 0)
        .context("Shadowsocks 端口无效")?;
    let (method, password) = auth
        .split_once(':')
        .context("缺少 Shadowsocks 加密方式或密码")?;
    ensure!(!password.is_empty(), "缺少 Shadowsocks 密码");
    let method = method.to_ascii_lowercase();
    match method.as_str() {
        "aes-128-gcm"
        | "aes-256-gcm"
        | "chacha20-ietf-poly1305"
        | "chacha20-poly1305"
        | "xchacha20-ietf-poly1305"
        | "xchacha20-poly1305" => {}
        "2022-blake3-aes-128-gcm" => check_keys(password, 16)?,
        "2022-blake3-aes-256-gcm" | "2022-blake3-chacha20-poly1305" => check_keys(password, 32)?,
        _ => bail!("不支持该 Shadowsocks 加密方式，请使用 AEAD 或 2022 系列"),
    }
    build(
        Auth::Shadowsocks {
            method,
            password: password.to_owned(),
        },
        address,
        port,
        decode(fragment)?,
        Params::new(),
    )
}

fn check_keys(password: &str, length: usize) -> Result<()> {
    ensure!(
        password.split(':').all(|key| general_purpose::STANDARD
            .decode(key)
            .is_ok_and(|bytes| bytes.len() == length)),
        "Shadowsocks 2022 密钥格式或长度无效"
    );
    Ok(())
}
