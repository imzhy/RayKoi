# RayKoi TUN 模式

TUN 通过虚拟网卡接收应用的 TCP 和 UDP 流量。只需为浏览器等应用配置代理时，可直接使用 RayKoi 的 HTTP 或 SOCKS 端口，无需创建网卡或请求管理员权限。

## 使用前检查

- **Windows x64** 需要随包提供的 `wintun.dll`。连接时会出现系统授权提示，首次使用可能安装驱动。
- **Linux x64** 需要 `/dev/net/tun`、`/usr/bin/pkexec` 和桌面会话中的 polkit 授权代理。辅助进程通过 `/sys/class/net` 检查网卡，在 `/var/tmp` 的私有临时目录中运行选中的内核。若系统禁止从该目录执行程序，TUN 将无法启动。
- **不同 Linux 发行版** 的软件包名称和授权策略可能不同。例如，Ubuntu 20.04 的 `pkexec` 由 `policykit-1` 提供。其他发行版请按文件路径查找对应软件包。测试结果以实际使用的发行版、桌面和安装方式为准。

首次连接建议在本机操作。远程桌面、其他 VPN 或策略路由可能与临时路由冲突。

## 开启和关闭 TUN

1. 安装或完整解压可信的发行包。保留与 RayKoi 同目录的 Xray、sing-box 和平台运行文件。国内直连模式还需要同版的分流文件。Xray 使用 `geoip.dat` 和 `geosite.dat`，sing-box 使用 `geoip-cn.json` 和 `geosite-cn.json`。
2. 以普通用户身份启动 RayKoi。确认 SOCKS 和 HTTP 使用两个不同的端口，范围为 `1024–65535`。
3. 确认已选中目标节点并关闭 **系统代理**。在 **设置 → 网络** 中开启 **TUN 虚拟网卡**，RayKoi 会用当前节点重新连接。请核对授权提示中的程序路径后再确认。每次建立 TUN 连接都会启动独立的辅助进程并请求授权。
4. 在同一位置关闭 TUN，RayKoi 会自动切回普通代理模式。关闭 TUN 或退出客户端时，辅助进程请求当前内核关闭并释放网卡和路由。即使界面进程崩溃，控制管道关闭也会触发清理。强制结束内核或系统突然断电可能中断清理。

切换节点、替换或删除当前节点、修改分流规则前，请先关闭 TUN。若取消授权或 TUN 连接失败，RayKoi 会尝试恢复普通本地代理，系统代理保持关闭。

## 流量范围

- 两个内核的 TUN 入站均接收公网 IPv4 和 IPv6 全球单播地址段 `2000::/3` 的流量。私网、共享地址段、回环、链路本地、组播等留给系统。在系统中已有的更具体路由仍可能优先。虚拟网卡使用 `198.18.0.1/30` 和 `fd73:6c69:6e6b::1/126`，请避免地址冲突。
- Xray 使用 `autoOutboundsInterface=auto`，sing-box 使用 `auto_detect_interface=true`，将出站绑定到默认网络接口，避免流量回到虚拟网卡。转发规则和直连规则由同一个内核执行。域名规则需要应用流量中可识别的域名，纯 IP 连接可设置 IP 或 CIDR 规则。
- 不修改系统 DNS，不启用全机防泄漏防火墙。系统 DNS、局域网和已有更具体路由可能直连。断开后应用恢复原有网络路径。
- 统计来自虚拟网卡收发字节，包含协议开销。直接连到本地 HTTP 或 SOCKS 端口的流量不经过虚拟网卡。TUN 模式可以整体停止，不支持逐条断开连接。

## 安全和验证

辅助进程接收不超过 1 MiB 的本地请求，验证节点、端口和分流规则后生成配置。不会执行用户指定的 `XRAY_PATH`、`SING_BOX_PATH`、脚本、原始配置或自定义证书。程序只在受保护的临时目录启动核验过 SHA-256 的随包内核和运行文件。请勿授权可被其他账户修改的客户端程序。

Windows 使用本机命名管道并核对双方进程 ID。Linux 使用 `/usr/bin/pkexec` 和匿名管道。节点内容经管道传输，不放入命令行或临时配置文件。

开发环境设置 `RAYKOI_TEST_XRAY` 为对应版本内核的绝对路径后，可运行 `cargo test --locked tun::tests -- --include-ignored`。另可设置 `RAYKOI_TEST_SING_BOX` 后运行 `cargo test --locked sing_box_checks_split_and_tun -- --ignored`。两项检查分别调用 `xray run -test` 和 `sing-box check`，不创建网卡、不请求授权。实机验收需另在获准的本地测试环境验证授权取消、正常连接、局域网访问、切换节点、停止、界面异常退出以及网卡和路由回收。

参考 [Xray-core 26.12.22 TUN 说明](https://github.com/XTLS/Xray-core/blob/v26.12.22/proxy/tun/README.md) 和 [Wintun 官网](https://www.wintun.net/)。Windows 打包前运行 `python scripts/tun-fetch.py` 可获取并校验 Wintun 0.14.1 x64 和发行许可文件。
