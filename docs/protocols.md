# 节点分享链接

RayKoi 使用同一个解析器处理单条链接和订阅中的节点。每条链接最多 16 KiB。地址支持域名、IPv4 和 IPv6。URI 中的 IPv6 地址需要方括号，例如 `[2001:db8::1]:443`。

| 协议 | 分享格式与限制 | 传输 |
| --- | --- | --- |
| VLESS | `vless://UUID@地址:端口`，`encryption` 省略或为 `none` | TCP + TLS、WebSocket + TLS、TCP + REALITY。Vision 仅限 TCP |
| VMess | `vmess://` 后接 Base64 编码的 v2 JSON，`aid` 省略或为 0 | TCP、WebSocket，可加 TLS。使用 VMess AEAD |
| Trojan | `trojan://密码@地址:端口`，密码中的特殊字符需要百分号编码 | TCP + TLS、WebSocket + TLS。默认使用 TLS |
| Shadowsocks | `ss://`，支持 SIP002 的明文或 Base64 用户信息，以及整个地址段使用 Base64 的旧格式 | TCP 和 UDP，不支持插件 |
| TUIC v5 | `tuic://UUID:密码@地址:端口` | QUIC + TLS，由 sing-box 处理 |
| Hysteria2 | `hysteria2://密码@地址:端口` 或 `hy2://密码@地址:端口`，默认端口 443 | QUIC + TLS，优先使用 Xray |

## 常用参数

- VLESS 和 Trojan 默认使用 TCP。WebSocket 设为 `type=ws`，`path` 默认是 `/`，`host` 指定 HTTP Host，可以包含端口。链接中的加号按原字符处理。查询参数不允许重复。
- 部分订阅会在 VLESS WebSocket 链接中附带 `mode=multi`。RayKoi 忽略这个多余参数，仍按 WebSocket 连接。暂不支持 gRPC。
- TLS 使用系统信任的证书，拒绝跳过验证。VLESS 需显式指定 `security=tls` 或 `security=reality`。TLS 的 `sni` 默认取服务器地址。VMess 的 WebSocket 节点在省略 SNI 时优先取 Host 的主机名。
- REALITY 需要显式的 `sni` 和 `pbk`。公钥应为无填充的 URL 安全 Base64，解码后 32 字节。可选的 `sid` 为偶数长度的十六进制串，最多 16 位。`fp` 默认 `chrome`，`spx` 默认 `/`。Vision 用 `flow=xtls-rprx-vision` 或 `flow=xtls-rprx-vision-udp443`。
- VMess v2 用 `add`、`port`、`id` 指定服务器和 UUID，用 `net` 指定传输，用 `tls` 指定 TLS，用 `ps` 指定名称。`scy` 支持 `auto`、`aes-128-gcm`、`chacha20-poly1305`。
- Shadowsocks 支持 AES-128/256-GCM、ChaCha20-Poly1305、XChaCha20-Poly1305 及 2022 系列的 BLAKE3-AES-128/256-GCM、BLAKE3-ChaCha20-Poly1305。2022 需要标准 Base64 密钥，AES-128 使用 16 字节，其他两种使用 32 字节。明文格式的密码中应转义 `@`、`/`、`?`、`#` 和 `%`。

## QUIC 节点

支持分享链接、二维码和订阅中的 TUIC v5 与 Hysteria2。两种协议默认使用 `alpn=h3`，均校验 TLS 证书。请用百分号编码转义密码中的 `@`、`/`、`#`、`?` 等字符。以下示例仅展示格式。

```text
tuic://00112233-4455-4677-8899-aabbccddeeff:demo%40pass@edge.example:443?congestion_control=bbr&udp_relay_mode=native&alpn=h3&sni=edge.example#TUIC
hy2://demo%40pass@edge.example:443?sni=edge.example&obfs=salamander&obfs-password=example#HY2
```

- TUIC 支持 `congestion_control`、`udp_relay_mode`、`disable_sni` 和 `zero_rtt_handshake`。不允许 `allow_insecure=1`。
- Hysteria2 支持 `obfs=salamander` 或 `obfs=gecko`，启用时需设置 `obfs-password`。可在地址中填写端口列表或范围，也可单独指定 `mport`。
- 项目随包的 Xray 使用 `hysteria` 出站及 `version=2`。参见 [Xray 的 Hysteria 配置](https://xtls.github.io/en/config/outbounds/hysteria.html) 和 [sing-box 的 TUIC 配置](https://github.com/SagerNet/sing-box/blob/v1.14.12/docs/configuration/outbound/tuic.md)。

## 开发验证

链接中的密码、UUID 和订阅内容应保密。以下测试仅使用合成数据，让 Xray 通过标准输入检查生成的配置。它不验证远端服务是否可用。

```sh
RAYKOI_TEST_XRAY="$PWD/.runtime/linux/xray" cargo test --locked --no-default-features xray_accepts_generated_outbounds -- --ignored
```

```powershell
$env:RAYKOI_TEST_XRAY = (Resolve-Path .runtime/windows/xray.exe).Path
cargo test --locked --no-default-features xray_accepts_generated_outbounds -- --ignored
```

在 Linux 上使用 `bash scripts/build-linux.sh` 构建后，可从项目根目录运行本机转发测试。以下命令使用默认输出目录，测试需要 Python 3.8+、OpenSSL 和 curl。

```sh
python3 tests/e2e.py target/linux/raykoi target/linux/xray
python3 tests/protocols.py target/linux/raykoi target/linux/xray
```

`e2e.py` 验证 VLESS + WS + TLS 转发和证书拒绝行为。`protocols.py` 验证其他协议的 SOCKS5 和 HTTP 代理转发，并单独检查 Shadowsocks 的 UDP 转发。两个脚本都使用回环地址，临时 CA 只交给测试进程，REALITY 的握手目标也在本机。

配置生成针对项目固定的 Xray-core 26.12.22，字段可对照上游 [VLESS](https://github.com/XTLS/Xray-core/blob/v26.12.22/infra/conf/vless.go)、[VMess](https://github.com/XTLS/Xray-core/blob/v26.12.22/infra/conf/vmess.go)、[Trojan](https://github.com/XTLS/Xray-core/blob/v26.12.22/infra/conf/trojan.go) 和 [Shadowsocks](https://github.com/XTLS/Xray-core/blob/v26.12.22/infra/conf/shadowsocks.go) 的配置解析代码。
