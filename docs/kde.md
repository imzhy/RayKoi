# Linux 桌面系统代理

RayKoi 按当前桌面会话选择系统代理接口。同一发行版可以安装多个桌面，自动切换是否可用取决于登录的会话和对应工具。

| 桌面会话 | 自动切换方式 |
| --- | --- |
| GNOME（包括 `ubuntu:GNOME`） | 使用 GSettings，要求系统提供可写的 `org.gnome.system.proxy` 配置及其子项。 |
| KDE Plasma 5 / 6 | 通过 KConfig 工具读写 KIO 的代理配置，详见下文。 |
| 其他桌面或无法识别的会话 | 保留原有偏好，本次仅使用本地端口。RayKoi 不会自动启用 GNOME 或 KDE 代理。 |

RayKoi 按顺序检查 `XDG_CURRENT_DESKTOP` 中用冒号分隔的名称，识别 `GNOME`、`KDE` 和 `Plasma`，忽略大小写。只有该变量为空或未设置时，才用 `KDE_FULL_SESSION=true` 或 `1` 判断是否为 Plasma。

**手动配置**　启动代理后，在需要联网的应用中填写 RayKoi 首页显示的地址和端口。默认 HTTP 代理为 `127.0.0.1:10809`，SOCKS5 为 `127.0.0.1:10808`。如果应用忽略桌面设置，或系统代理工具不可用，可以关闭自动切换并使用这种方式。

## KDE Plasma 的工具要求

请用发行版的软件包管理器安装提供以下工具的 KConfig 软件包，工具必须位于 `/usr/bin/`。

| 工具版本 | 读取 | 写入 |
| --- | --- | --- |
| KConfig 6 | `kreadconfig6` | `kwriteconfig6` |
| KConfig 5 | `kreadconfig5` | `kwriteconfig5` |

当 `KDE_SESSION_VERSION=5` 时优先选择第 5 版，其他情况优先选择第 6 版。缺少其中一个工具时，RayKoi 会寻找另一版本的完整组合。若原配置有未设置的键，写入工具还需要支持 `--delete`，以便停止代理后移除临时添加的键。工具缺失时不会改用 GNOME 设置。

## 切换和恢复

启用时，RayKoi 先在配置目录写入 `system-proxy-kde.json`，再修改 `kioslaverc` 中 `Proxy Settings` 组的 `httpProxy`、`httpsProxy`、`socksProxy` 和 `ProxyType`。原有的例外列表、PAC 地址和其他设置保持不变。原代理地址中含有用户信息时，RayKoi 会拒绝切换，避免将凭据写入命令行或恢复记录。

RayKoi 尝试经会话 D-Bus 通知 KIO 重新读取配置。部分已运行的应用可能需要重启。相关实现可参见 KDE 上游的 [KProtocolManager](https://github.com/KDE/kio/blob/kf5/src/core/kprotocolmanager.cpp) 和 [KIO Scheduler](https://github.com/KDE/kio/blob/master/src/core/scheduler.cpp)。

关闭自动切换或断开连接时，RayKoi 只还原仍由本次连接控制的设置，保留中途手动修改的项目。GNOME 的 `system-proxy.json` 与 KDE 的恢复记录各自独立。异常退出后，即使已切换桌面，下次启动仍会尝试恢复上次的设置。恢复失败时请保留对应记录，检查原桌面的工具和配置文件写权限后重试。

## 开发验证

在 Linux 上运行 `cargo test --locked system_proxy` 检查会话识别、工具组合和恢复逻辑。GNOME 测试使用内存后端，KConfig 测试使用临时 HOME 和独立 XDG 配置目录，并禁用会话总线通知。缺少相应的 GSettings 配置或 KConfig 工具时，对应的集成测试会跳过。
