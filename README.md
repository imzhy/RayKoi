# RayKoi

**[0.4.3 Alpha](https://github.com/imzhy/RayKoi/releases/tag/v0.4.3-alpha)** 是预发布版。Alpha 和 Beta 用户会收到这两类预发布版及正式版的更新提示。正式版用户可在设置中选择是否接收预发布版更新。

RayKoi 是面向 Windows 和 Linux 的开源双内核桌面客户端，集成 [Xray-core](https://github.com/XTLS/Xray-core) 和 [sing-box](https://github.com/SagerNet/sing-box)，使用 Rust 和 GPUI Kit 开发。界面默认跟随系统，支持简体中文、英语、日语和韩语。可在设置页切换语言，或直接编辑 [settings.json](docs/usage.md#编辑配置文件)。

- 支持 VLESS、VMess、Trojan、Shadowsocks、TUIC v5 和 Hysteria2 节点，可分组测速和切换节点。粘贴分享链接即可自动填充配置，也可手动填写或从文本文件、二维码图片和订阅导入。
- 根据节点自动选择内核。两者都支持的协议优先使用 Xray，包括 Hysteria2。TUIC 使用 sing-box。
- 提供本地 SOCKS5、HTTP 代理，可选系统代理和 TUN 模式。
- 按域名、IP 或网段分流，可单独指定直连域名使用的 DNS。
- 查看当前节点最近 3 分钟的实时速度，以及最近一个月按日期、应用和目标站点汇总的代理流量。普通代理和 TUN 都排除直连流量。
- 在 **节点** 页管理订阅，可单独更新、全部更新或每 6 小时自动更新。
- 在 **设置 → 软件更新** 在线检查更新或选择本地安装包。确认升级后，RayKoi 会自动安装并重启。[升级说明](docs/usage.md#软件更新)

[使用指南](docs/usage.md) · [协议支持](docs/protocols.md) · [Linux 桌面代理](docs/kde.md) · [TUN](docs/tun.md) · [构建与测试](docs/development.md)

## 平台与安装

当前构建面向 **x86-64**。[Releases](https://github.com/imzhy/RayKoi/releases) 中的同一份发行包可用于首次安装和离线升级。升级时请选择与当前安装方式相同的格式，保留原文件名。没有对应安装包时，可按[开发指南](docs/development.md)从源码构建。

| 系统 | 推荐格式 | 支持范围 |
| --- | --- | --- |
| Windows 11、Windows 10 | 安装程序或免安装 ZIP | 以 Windows 11 为主要测试环境，Windows 10 22H2 为兼容目标 |
| Ubuntu | DEB | 以 20.04 为最低构建基线，覆盖 22.04、24.04、26.04 的兼容测试计划 |
| Debian 及其他使用 glibc 的 Linux 发行版 | 通用 tar.gz，可选 AppImage | 优先在 Debian 上验证。Fedora、Arch Linux 等可试用通用包，桌面集成仍需逐项验证 |

Linux 发布包以 glibc 2.31 为基线，还需要系统提供桌面运行库和可用的 X11 或 Wayland 会话。ARM64 和仅使用 musl 的系统暂不提供预编译包。手动安装前请退出正在运行的 RayKoi，并用版本对应的 SHA-256 清单核对下载文件。

**Windows**　运行 `RayKoi-<版本>-windows-x64-setup.exe`，或把 ZIP 完整解压后打开 `raykoi.exe`。两种方式共用当前用户的配置。

**Ubuntu**　以下命令以 0.4.3-alpha 为例，请按实际版本替换文件名。

```bash
sudo apt install ./RayKoi-0.4.3-alpha-linux-x64.deb
raykoi
```

**其他 Linux 发行版**　将通用包完整解压到自己有写入权限的目录，以普通用户运行，无需安装 DEB。

```bash
tar -xzf RayKoi-0.4.3-alpha-linux-x64.tar.gz
cd RayKoi-0.4.3-alpha-linux-x64
./raykoi
```

如提供 AppImage，先执行 `chmod +x RayKoi-0.4.3-alpha-linux-x64.AppImage`，再运行该文件。遇到挂载问题可改用 tar.gz。请保留与主程序同目录的 Xray、sing-box、分流数据和运行库。

Windows 卸载向导和 DEB 版的 **卸载 RayKoi** 操作默认勾选 **保留本地数据**。取消勾选并再次确认会清除当前用户的节点、订阅、流量和配置等，便携版也会受影响。详见[卸载与本地数据](docs/usage.md#卸载与本地数据)。

**Alpha 配置变更**　本版会将 V1 配置升级到 V2，旧版客户端无法读取升级后的配置。更早的无版本记录 Alpha 配置不提供自动转换。升级前请备份[配置目录](docs/usage.md#本地数据与命令行)，并单独保留节点和订阅链接。

## 第一次连接

1. 点击首页中央的 **选择节点** 进入 **节点** 页，将鼠标移到右上角的 **+**。选择 **添加节点** 粘贴分享链接，或直接点击内核分组下的协议名称手动配置。也可以选择 **导入** 打开文本文件或二维码图片，或选择 **订阅** 输入 HTTPS 订阅地址。RayKoi 不提供节点或订阅服务。
2. 首次添加后，RayKoi 会选中第一个节点并自动启动本地代理。需要换节点时，点击目标节点旁的 **切换**。下次打开 RayKoi 时会自动使用上次选中的节点。
3. 回到 **首页** 查看连接状态和上传、下载速度。如需让支持系统代理的应用使用 RayKoi，在首页打开 **系统代理**。关闭此开关后，本地代理仍会运行。也可以点击底栏地址复制，在应用中单独设置 SOCKS5 `127.0.0.1:10808` 或 HTTP `127.0.0.1:10809`。
4. 点击首页底部的 **流量详情** 查看[流量统计](docs/usage.md#流量统计)和活动连接。点击日期行可查看当天各应用和目标站点的用量。

正常退出时，RayKoi 会还原系统代理设置并清理 TUN 网卡和路由。下次启动会尝试[恢复退出前的代理模式](docs/usage.md#退出和重新启动)。若只想使用本地端口，请在退出前关闭系统代理和 TUN。

请先阅读 [TUN 说明](docs/tun.md)再启用虚拟网卡。Linux 的[节点库](docs/usage.md#本地数据与命令行)包含明文凭据，请勿分享。

## 参与开发

欢迎提交缺陷报告、发行版测试结果和代码改进。请注明 RayKoi 版本、操作系统及版本、CPU 架构、安装格式和复现步骤。Linux 桌面问题请附桌面环境和 X11 或 Wayland 会话类型。提交日志或截图前，请移除节点链接、订阅地址、二维码、凭据、应用名、目标站点和个人信息。

[开发指南](docs/development.md)介绍依赖、构建、打包和回归测试。新增平台支持时，请注明实际验证过的环境和仍需测试的功能。

## 许可证

RayKoi 使用 [Apache License 2.0](LICENSE)。Xray-core、Wintun 和其他随包组件各自使用其原有许可证，详见[第三方组件](docs/development.md#第三方组件)。
