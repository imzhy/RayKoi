# RayKoi 开发指南

## 从源码构建

以下命令在项目根目录执行。使用支持 Rust 2024 的工具链，建议沿用项目开发环境的 Rust 1.101.0。Python 要求 3.8+。Rust 依赖版本见 `Cargo.lock`。`scripts/package.py` 通过离线 Cargo 元数据生成依赖声明，请先在相应目标上完成编译。

### Linux x64

**本机开发**　在 x86-64 的 glibc Linux 环境下编译。构建依赖包括 C/C++ 工具链、pkg-config、CMake、binutils、Python 3 和图形栈开发文件。根据发行版安装 Fontconfig、X11/XCB、Wayland、xkbcommon、GLib、OpenSSL 和 Zstandard 的开发包。运行开发构建需要可用的 Vulkan 实现。完整的虚拟桌面测试还需要 Xvfb、Weston、D-Bus、X11 工具、OpenSSL、curl、Python 的 GI、D-Bus、Xlib 和 Pillow 模块。

**发布构建**　跨发行版分发使用 Ubuntu 20.04 x64 构建环境，将 glibc 符号版本限制在 2.31，固定随包的 Vulkan 加载器和 Mesa 软件渲染栈。开发机的编译结果适合在本机测试，使用较新 glibc 编译的程序不一定能在旧系统上运行。

以下是基于 APT 的开发和桌面测试环境示例。KDE 工具按目标桌面选装第 5 或第 6 版，GNOME 测试需要 `gsettings` 命令和对应的 schemas。其他发行版请按上述库和工具名称查找对应软件包。

```bash
sudo apt-get install build-essential ca-certificates pkg-config cmake binutils \
  libfontconfig1-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libssl-dev \
  libzstd-dev libglib2.0-dev libvulkan1 libegl1 libgl1-mesa-dri mesa-vulkan-drivers \
  fonts-dejavu-core fonts-noto-cjk python3 curl openssl dbus-x11 xvfb xauth xdotool \
  xclip imagemagick weston gsettings-desktop-schemas dconf-gsettings-backend \
  python3-gi python3-dbus python3-xlib python3-pil openbox xcompmgr x11-utils \
  libglib2.0-bin libkf6config-bin xdg-desktop-portal
```

Ubuntu 20.04 分发构建和回归测试环境可安装以下依赖。

```bash
sudo apt-get install build-essential ca-certificates pkg-config cmake clang libclang-dev binutils \
  libfontconfig1-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libssl-dev \
  libzstd-dev libvulkan1 libegl1-mesa libgl1-mesa-dri libgl1-mesa-glx mesa-vulkan-drivers \
  fonts-dejavu-core fonts-noto-cjk python3 curl openssl dbus-x11 xvfb xauth xdotool xclip imagemagick \
  libglib2.0-dev gsettings-desktop-schemas dconf-gsettings-backend python3-gi python3-dbus \
  openbox xcompmgr python3-xlib python3-pil x11-utils weston \
  libglib2.0-bin libkf5config-bin xdg-desktop-portal
```

各发行版使用同一个构建入口。输出目录 `target/linux/` 包含 `raykoi`、`xray`、`sing-box` 和分流数据。

```bash
python3 scripts/fetch-xray.py --platform linux
python3 scripts/fetch-sing-box.py --platform linux
python3 scripts/fetch-assets.py
bash scripts/build-linux.sh
./target/linux/raykoi
```

`scripts/build-linux.sh` 在构建目录适配 `gpui_renderer_wgpu 0.3.0` 和 `gpui_platform_linux 0.3.0`。所有 Linux 构建使用同一组修改。渲染器按设备能力收窄资源请求，关闭旧 Vulkan 栈缺失的 DEBUG 调试标签，X11 优先选择不透明窗口。修改仅作用于构建副本，保留 Cargo 缓存、显卡驱动和桌面合成设置。直接运行 `cargo build` 不含这些适配。

使用 `bash scripts/build-linux.sh --probe` 可构建独立的渲染探针。复测步骤见源码目录 [渲染探针说明](https://github.com/imzhy/RayKoi/tree/dev/probes/gpui-focal)，另见 [GPUI 上游问题 #192](https://github.com/zed-industries/gpui/issues/192)。

在 Ubuntu 20.04 分发环境执行以下命令生成通用的 `dist/RayKoi-0.4.3-alpha-linux-x64.tar.gz`。归档可解压运行，也用于构建 DEB 和 AppImage。需要 `binutils`、`libvulkan1`、`mesa-vulkan-drivers` 及其依赖 `libllvm12`。脚本核对私有库的依赖顺序、版本、许可文件和校验值，保留原始 ELF 文件。打包脚本用 `readelf` 检查程序所需的 glibc 符号版本，拒绝要求高于 2.31 的程序。

```bash
python3 scripts/package.py linux target/linux/raykoi
```

### Windows x64

交叉编译建议使用完整的 MinGW-w64 12 工具链（可在 Debian 13 上交叉编译）。Ubuntu 20.04 自带的旧 MinGW 可能把同步函数错误地链接到 `kernel32.dll`，导致程序在进入主函数前退出。打包脚本会检查导入表。

Windows GNU 包使用 `x86_64-pc-windows-gnu` 调试构建并剥离符号。交叉编译需要 MinGW-w64 和匹配版本的 Direct3D 11 着色器。在 Windows 上准备 `gpui_renderer_d3d11-0.3.0/src/shaders.hlsl`，使用 PowerShell 7 运行 `./scripts/compile-shaders.ps1 -Shader <着色器源码路径>`。把生成的 16 个文件放到 Linux 构建机的 `.runtime/shaders`。缺失着色器的交叉调试构建即使命令行测试通过，也可能无法显示窗口。

```bash
rustup target add x86_64-pc-windows-gnu
python3 scripts/fetch-xray.py --platform windows
python3 scripts/fetch-sing-box.py --platform windows
python3 scripts/fetch-assets.py
python3 scripts/tun-fetch.py
export GPUI_SHADERS_DIR="$PWD/.runtime/shaders"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
bash scripts/build-windows.sh
bin=target/x86_64-pc-windows-gnu/debug
python3 scripts/package.py windows "$bin/raykoi-stripped.exe"
```

本机开发也可以使用 Rust MSVC、Visual Studio C++ 工具及含 `fxc.exe` 的 Windows SDK。以下命令使用 PowerShell 7。`--msvc` 用于选择原生 Windows 的依赖声明。

```powershell
python scripts/fetch-xray.py --platform windows
python scripts/fetch-sing-box.py --platform windows
python scripts/fetch-assets.py
python scripts/tun-fetch.py
python scripts/build-windows.py --msvc
Copy-Item .runtime/windows/xray.exe,.runtime/windows/sing-box.exe,.runtime/wintun/wintun.dll,.runtime/assets/*.dat,.runtime/assets/*-cn.json -Destination target/x86_64-pc-windows-msvc/debug/
python scripts/package.py windows target/x86_64-pc-windows-msvc/debug/raykoi.exe --msvc
```

### 生成安装包和校验清单

`scripts/fetch-xray.py` 校验官方内核归档的固定 SHA-256。已有原始 `Xray-linux-64.zip` 或 `Xray-windows-64.zip` 时可加 `--archive-dir <目录>`。`scripts/fetch-assets.py` 下载并核对两份分流数据及 AppImage 运行时，随后生成 sing-box 的中国大陆规则文件。已有两份经过校验的 .dat 文件时也可直接运行 `python3 scripts/singbox_geo.py`。`scripts/tun-fetch.py` 获取并校验 Windows Wintun 0.14.1 x64 和许可文件，获取阶段不安装驱动。

安装包脚本在 Linux 中运行。输入文件位于 `dist/`。Linux 使用同一个 tar.gz，Windows 使用同一个 ZIP。临时目录须支持 Unix 权限和符号链接。以下文件名以 0.4.3-alpha 为例。

| 产物 | 输入 | 环境与命令 |
| --- | --- | --- |
| 通用 Linux tar.gz | `target/linux/raykoi` | 在发布构建环境运行 `python3 scripts/package.py linux target/linux/raykoi` |
| DEB | Linux tar.gz | 安装 dpkg、binutils，运行 `python3 scripts/installers.py 0.4.3-alpha --only linux` |
| AppImage | Linux tar.gz | 安装 squashfs-tools、binutils，保留 `.runtime/assets/runtime-x86_64`，运行 `python3 scripts/installers.py 0.4.3-alpha --only appimage`，无需 dpkg |
| Windows 安装程序 | Windows ZIP | 安装 NSIS，运行 `python3 scripts/installers.py 0.4.3-alpha --only windows` |

`--only linux --appimage` 同时生成 DEB 与 AppImage。省略 `--only` 时需要两个平台的输入，默认生成 DEB 和 Windows 安装程序。脚本将本次输入归档和所生成安装包的 SHA-256 输出到标准输出。若打算同时发布全部格式，可用下面的命令生成并核对清单。

```bash
python3 scripts/installers.py 0.4.3-alpha --appimage > dist/RayKoi-SHA256SUMS-0.4.3-alpha
(cd dist && sha256sum --check RayKoi-SHA256SUMS-0.4.3-alpha)
```

### 发布可供客户端升级的版本

首次安装、在线升级和离线升级共用同一组发行包。`scripts/installers.py` 支持正式版 `X.Y.Z` 和带 `-alpha`、`-beta`、`-alpha.N`、`-beta.N` 后缀的版本。DEB 文件名保留原版本号，包内版本将 `-` 替换为 `~`，例如 `0.4.1~beta.2` 可升级到 `0.4.1`。

推送版本标签会触发 [Release 工作流](../.github/workflows/release.yml)。在 [Actions → Release](https://github.com/imzhy/RayKoi/actions/workflows/release.yml) 选择 **Run workflow** 可先试跑，手动运行只打包和校验，不创建或修改 Release。

1. 同步修改 `Cargo.toml` 和 `Cargo.lock` 中的 RayKoi 版本，更新文档后提交。标签可以有 `v` 前缀，其余部分必须与项目版本完全一致。例如 `v0.4.4-alpha`、`v0.4.4-beta.1` 和 `v0.4.4`。
2. 在包含工作流的待发布提交上创建并推送新标签。以 `0.4.4-alpha` 为例，执行 `git tag -a v0.4.4-alpha -m "RayKoi 0.4.4 Alpha"` 和 `git push origin v0.4.4-alpha`。普通分支推送不会启动发布。
3. 工作流并行构建 Windows MSVC 和 Ubuntu 20.04 x64 版本，运行启动测试，生成五个发行包和一份 SHA-256 清单。构建阶段只有读取权限，发布任务使用 GitHub 自动提供的 `GITHUB_TOKEN`，无需配置个人令牌。
4. 工作流先创建草稿并上传六个文件，核对 GitHub 的文件名、大小、摘要及标签指向后再公开。Alpha 和 Beta 标记为预发布，正式版标记为最新版本。失败时先检查工作流日志，若留下未公开的同名草稿，确认并删除该草稿后重新运行。修复代码时请使用新版本号和新标签。

CI 的版本检查和发布脚本使用 Python 3.11 以上版本。本地可运行 `python3 scripts/release.py check` 验证 `dist/` 下当前版本的文件。若上游清理了锁定的分流数据或替换了 AppImage 运行时，下载脚本会从 RayKoi 0.4.3 Alpha 的公开发行包恢复对应文件并核对原有 SHA-256。

正式版渠道只查询[最新正式版接口](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)。测试版渠道分页查询 `/releases`，按 SemVer 优先级从正式版、Alpha 和 Beta 中选出最高版本。仅当其高于当前版本时才提示更新，单独变更构建元数据不会触发升级。Alpha 和 Beta 构建始终使用测试版渠道。

在线升级只下载与当前安装格式匹配的 x64 包。若同时有 [GitHub 文件摘要](https://docs.github.com/en/rest/releases/assets#get-a-release-asset) 和清单，两者的 SHA-256 必须一致。缺少其中一项时使用另一项，两项都缺失时仅提供发布页入口。离线升级允许只选安装包，同目录存在对应清单时必须校验通过。校验可发现文件损坏，无法证明包和清单的来源可信。

验收时请在隔离环境中分别测试[在线和离线升级](usage.md#软件更新)，确认取消倒计时后可复用安装包，升级成功后从原路径重启。Windows 安装版使用 `/S` 静默安装，DEB 通过 `pkexec` 调用 `dpkg`，AppImage 替换原文件。便携包仅替换发行包中的文件，增减打包内容时请同步检查 `src/update/portable.rs` 中允许更新的文件列表。

### Windows 安装验收清单

Windows 安装验收还需要一份安装内容的校验清单。可在构建机用 7-Zip（`7z`）从本次生成的安装程序中提取，在项目根目录执行以下命令。

```bash
(
  set -e
  cd dist
  tmp=$(mktemp -d)
  trap 'rm -rf -- "$tmp"' EXIT
  mkdir -p RayKoi-verification-0.4.3-alpha
  7z e -o"$tmp" RayKoi-0.4.3-alpha-windows-x64-setup.exe raykoi.exe xray.exe sing-box.exe wintun.dll geoip.dat geosite.dat geoip-cn.json geosite-cn.json
  (cd "$tmp" && sha256sum raykoi.exe xray.exe sing-box.exe wintun.dll geoip.dat geosite.dat geoip-cn.json geosite-cn.json) \
    > RayKoi-verification-0.4.3-alpha/Windows-SHA256SUMS
)
```

## 配置迁移

配置版本独立于软件版本。`Store::open` 持有实例锁后调用 [迁移入口](../src/store/migrations.rs)。V1 为当前格式的基线，初始化偏好文件，节点库在首次保存时创建。现有文件必须符合当前格式才能登记 V1。不对更早的 Alpha 格式做转换。

V2 在一次新增多个手动节点时，为它们写入相同的 `batch` 编号。订阅节点沿用 `feed` 编号。V1 的手动节点保持独立，迁移时无需重写节点库。

1. 在 `src/store/migrations/` 新增独立的 `v003_描述.rs`，随后按序递增。在模块中实现 `pub(super) fn apply(files: &mut Documents) -> anyhow::Result<()>`。输入为内存中的 UTF-8 JSON 字节。处理缺失的节点库，保留未变动的内容，不直接写盘。Windows 节点库由存储层负责解密和重新加密。
2. 在 `src/store/migrations.rs` 声明模块并向 `MIGRATIONS` 末尾追加记录。版本必须从 1 连续递增。描述、`include_str!` 引用的迁移源码和执行函数必须对应。已发布的迁移保持不变，修正通过新增迁移完成。
3. 为已有数据、空目录、重复启动和失败场景补充测试。迁移全部通过当前格式校验后才提交。先写入 `schema-pending.json`，按节点库、偏好文件、历史记录的顺序原子替换变更文件，最后清除待提交记录。中途退出后按文件摘要继续，发现外部修改时停止并保留文件。

`schema-history.json` 记录版本、描述、迁移文件的 SHA-256 和执行时间。启动时按顺序核对记录，拒绝校验值不符、版本缺失或客户端不认识的高版本。迁移版本只管理节点库和偏好设置，运行锁、代理恢复记录及流量由各自模块负责。

## 验证

在开发环境运行源码测试。

```bash
cargo fmt --check
cargo test --locked
cargo test --locked --no-default-features
python3 tests/installer.py
RAYKOI_TEST_XRAY="$PWD/target/linux/xray" cargo test --locked xray_accepts_generated_outbounds -- --ignored
RAYKOI_TEST_XRAY="$PWD/target/linux/xray" cargo test --locked tun::tests -- --include-ignored
RAYKOI_TEST_SING_BOX="$PWD/target/linux/sing-box" cargo test --locked sing_box_checks_split_and_tun -- --ignored
XRAY_PATH="$PWD/target/linux/xray" SING_BOX_PATH="$PWD/target/linux/sing-box" cargo test --locked switching_cores_reuses_desktop_ports -- --ignored
XRAY_PATH="$PWD/target/linux/xray" SING_BOX_PATH="$PWD/target/linux/sing-box" cargo test --locked bundled_cores_split_local_traffic_by_outbound -- --ignored
python3 tests/quic.py target/linux/raykoi target/linux/xray target/linux/sing-box
```

`tests/quic.py` 在回环地址启动临时服务，分别验证 TUIC 和 Hysteria2 的内核选择、SOCKS5 和 HTTP 转发、未受信任证书拒绝及配置管道关闭后的清理。Windows 可将以上三个程序路径换成解压目录中对应的 `.exe` 文件。测试需要 Python 3.8+ 和 OpenSSL，不修改系统信任库。

### TUN 流量回归

`tests/tun-traffic.py` 验证全局直连用量为零、两种内核的混合分流、IPv4 / IPv6、应用和站点归属，以及同时连接本地 HTTP 端口时的出站判定。请在离线 Linux 容器中测试，避免影响宿主机路由。以下示例假设已构建测试镜像 `raykoi-tun-lab:isolated`，内含 Python 3、iproute2 和客户端所需的动态库。容器启动时只应有回环接口。

```bash
docker run --rm --network none --device /dev/net/tun --cap-add NET_ADMIN \
  -v "$PWD/target/linux:/lab:ro" -v "$PWD/tests:/tests:ro" \
  raykoi-tun-lab:isolated sh -ec '
    test "$(ls /sys/class/net)" = lo
    ip link add labnet type dummy
    ip addr add 10.42.33.1/24 dev labnet
    ip -6 addr add fd00:42:33::1/64 dev labnet nodad
    ip link set dev labnet up
    ip route add default dev labnet
    ip -6 route add default dev labnet
    python3 /tests/tun-traffic.py /lab/raykoi
  '
```

### Linux 发行包

将相同的通用归档放到各发行版上验证。Ubuntu 20.04、22.04、24.04、26.04 另测 DEB。Debian 优先检查通用包。Fedora、Arch Linux 等目标请记录实际发行版、架构、glibc、桌面环境、显示协议、驱动和安装格式。仅通过快速检查时，请单独说明尚未验证图形界面及系统集成。

在源码目录中以普通用户运行。快速检查需要 Bash、Python 3、GNU tar、gzip、binutils 和软件运行库。DEB 额外需要 dpkg-deb。脚本在临时目录解包，检查文件、运行库校验值和 ELF 版本要求，并运行 `raykoi --help` 及 `xray version`。

```bash
bash tests/linux-package.sh --smoke dist/RayKoi-0.4.3-alpha-linux-x64.tar.gz
bash tests/linux-package.sh --smoke dist/RayKoi-0.4.3-alpha-linux-x64.deb
```

去掉 `--smoke` 后在私有会话中运行桌面和本地转发测试。已通过包管理器安装时，`--installed` 会先核对 DEB 的文件，再测试安装目录中的程序。

```bash
bash tests/linux-package.sh dist/RayKoi-0.4.3-alpha-linux-x64.tar.gz
bash tests/linux-package.sh dist/RayKoi-0.4.3-alpha-linux-x64.deb
bash tests/linux-package.sh --installed dist/RayKoi-0.4.3-alpha-linux-x64.deb
```

Wayland 测试在 Weston 中清除客户端的 `DISPLAY`，验证首页、底部提示、切换到流量页后的重绘和关闭按钮。`tests/composite.py` 开启 X11 Composite，在 24 位屏幕和可用的 32 位窗口格式下检查首帧、导入节点和窗口缩放。其余 X11 测试关闭 Composite 作为对照。测试还会在独立窗口核对实际加载的私有库、自动回退和手动软件渲染。

`tests/e2e.py` 检查 VLESS + WS + TLS、私有 CA、错误主机名、未受信任证书及 EOF 清理。`tests/protocols.py` 检查其他协议的本机转发。两者使用回环地址、临时测试凭据和真实 Xray 服务端，不把证书装入系统。TUN 配置检查不会创建网卡。KDE 集成测试使用临时 HOME 和 XDG 配置目录，缺少 KConfig 工具时会跳过。

在独立的 D-Bus 会话和 Xvfb 桌面上，可以用模拟的桌面门户发送主题变化通知。测试检查窗口实际配色、固定主题、恢复跟随系统和设置文件是否保持不变。

```bash
dbus-run-session -- xvfb-run -a /usr/bin/python3 tests/theme.py target/linux/raykoi
```

### Windows 发行包

先在 Windows 11 上测试，再在 Windows 10 桌面独立复测。使用 64 位 PowerShell 5.1（.NET Framework 4.8）或 7。安装包验收脚本会比对从对应安装器提取的五个文件的 SHA-256，核实系统类型和版本，再测试自动选择、指定 WARP、模拟设备故障后的 WARP 首帧、托盘、回环转发和退出清理。加 `-RequireHardware` 可要求自动选择必须使用硬件。默认客户端路径为当前用户的安装目录，也可用 `-Client` 指定。以下第一条命令适用于已安装 0.4.3-alpha 的 Windows 10 测试机，后面三条适用于独立测试开发构建。

```powershell
./tests/windows-package.ps1 -ExpectedWindows 10 -Manifest ./dist/RayKoi-verification-0.4.3-alpha/Windows-SHA256SUMS

./tests/windows.ps1 -Client ./target/x86_64-pc-windows-msvc/debug/raykoi.exe
./tests/windows-e2e.ps1 -Client ./target/x86_64-pc-windows-msvc/debug/raykoi.exe
./tests/windows-desktop.ps1 -Client ./target/x86_64-pc-windows-msvc/debug/raykoi.exe -ExpectedWindows 11 -Updates
```

在支持 Mica 且已启用透明效果的 Windows 11 22H2 或更高版本上，用下面的命令分别检查原生材质和合成失败后的渐变。脚本会检查窗口移动、主题切换和从托盘重开后的 DWM 属性，使用独立的临时配置。Windows 10 可直接运行第二条桌面测试，无需设置故障模拟变量。

```powershell
$client = './target/x86_64-pc-windows-msvc/debug/raykoi.exe'
./tests/windows-desktop.ps1 -Client $client -ExpectedBackdrop mica
$env:RAYKOI_TEST_FAIL_COMPOSITION = '1'
try {
    ./tests/windows-desktop.ps1 -Client $client -ExpectedBackdrop gradient
} finally {
    Remove-Item Env:RAYKOI_TEST_FAIL_COMPOSITION
}
```

本机回环和虚拟桌面测试无法覆盖真实节点、各厂商显卡驱动和完整的桌面会话。TUN 的授权、实际路由、异常清理及系统代理恢复还需在获准的目标设备上分别验收。

验证[退出和重新启动](usage.md#退出和重新启动)时，分别在系统代理开启、TUN 开启、两者关闭的状态下正常退出。核对系统代理原值、虚拟网卡和路由是否已还原，再分别通过手动启动、登录启动和升级重启确认模式恢复。取消 TUN 授权或模拟恢复失败时，应回到本地代理，两个开关均保持关闭。

## 第三方组件

RayKoi 自身的 Apache 2.0 许可证随包放在 `LICENSE` 中。随包提供 [Xray-core 26.12.22 对应源码](https://github.com/XTLS/Xray-core/tree/v26.12.22) 的链接和 MPL 2.0 文本 `LICENSE-Xray.txt`。[sing-box 1.14.12 对应源码](https://github.com/SagerNet/sing-box/tree/v1.14.12) 与许可说明见 `LICENSE-sing-box.txt`。Windows 包含 `LICENSE-Wintun.txt`。Linux 私有库的来源、版本和校验值见 `runtime/manifest.json`，许可见 `runtime/licenses/`。Rust 依赖、图标、分流数据和 AppImage 运行时等声明见 `THIRD-PARTY-NOTICES.txt`。
