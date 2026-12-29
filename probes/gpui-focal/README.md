# Linux 桌面渲染探针

这个独立的 GPUI Kit 探针供开发者验证 X11 和 Wayland 下的窗口渲染与鼠标事件。它不连接代理节点，不改系统代理、路由或 DNS。日常使用 RayKoi 无需安装探针。目录名 `gpui-focal` 沿用了最初测试环境 Ubuntu 20.04 的代号。

**历史测试结果**　GPUI Kit 1.1.0 可在 Ubuntu 20.04 x86_64 上编译和链接。在当时的 Mesa 软件渲染环境中，原版无法开窗。对底层渲染器做两处兼容调整后，同一程序在 X11 和 Wayland 上均能显示中英文、响应按钮并重绘。其他发行版和显卡组合需要单独验证。

## 在 Linux 图形桌面复测

准备好下文列出的构建依赖后，在图形桌面的终端进入项目根目录，使用默认构建路径运行探针。

```bash
bash scripts/build-linux.sh --probe
bash probes/gpui-focal/desktop-check.sh
```

如果已有可信的探针压缩包，也可在压缩包所在目录执行以下命令。探针压缩包独立于客户端发行包，不需要在测试机上安装 Rust 或启动 Docker。

```bash
tar xzf gpui-focal-amd64.tar.gz
cd gpui-focal-amd64
bash desktop-check.sh
```

窗口出现后点击按钮。状态应从蓝色的“界面测试”变为绿色的“已收到点击”，终端应打印 `PROBE_CLICKED=true`。再次点击应复原。可传入 `x11` 或 `wayland` 单独检查可用的显示协议。脚本只显示系统版本和加载问题，不收集或上传信息。

报告结果时，请注明发行版及版本、桌面环境、X11 或 Wayland、显卡及驱动版本，以及是否使用远程桌面。若有问题，请附上终端报错和重现步骤。探针只验证窗口、文字显示和点击重绘。中文输入法、托盘、休眠恢复、功耗和性能还需在客户端中验证。

## 早期探针的测试环境与结果

- 在 Windows 主机上的 Docker Desktop / WSL2 里使用 Canonical Ubuntu Base 20.04.5 LTS amd64，内核来自宿主的 WSL2。没有使用主机 GPU。
- Rust 1.101.0，GCC 9.4，GPUI Kit 1.1.0，gpui-component 1.2.0，GPUI 和 gpui_renderer_wgpu 0.3.0，wgpu 31.0.1。以本目录 Cargo.lock 为准。
- Mesa 21.2.6，LLVM 12，Vulkan 软件驱动 lavapipe，libvulkan1 1.2.131.2。驱动将自身标记为仅供测试。应用选中 Vulkan，未验证可用的硬件加速或 OpenGL 回退。
- 系统 glibc 2.31，探针可执行文件引用的最高 GLIBC 符号版本为 2.30。ldd 未发现缺失项。此结论只适用于本次产物。

| 虚拟桌面 | 上游默认设置 | 调整渲染参数后 |
| --- | --- | --- |
| X11，Xvfb，24 位色 | 创建设备失败 | 540 × 320，点击回调触发，重绘变化 1,996 像素 |
| Wayland，Weston 8 嵌套在 Xvfb | 创建设备失败 | 点击回调触发，内容区变化 6,884 像素 |

最后一次测试以无特权用户从压缩包解压运行。脚本在点击前后分别确认初始蓝色和成功绿色文字的像素存在，同时检查回调日志和截图变化。Wayland 测试清除了应用进程的 DISPLAY，排除了退回 X11 的可能。像素数是这次截图对比的结果，重跑时不要求完全一致。输出保存在 `results/` 下，包括 `stock/` 原版日志、`x11.txt`、`wayland.txt`、`before.png`、`after.png` 和 `content-*.png`。重复运行会刷新对应输出。

## 原因与兼容调整

1. 渲染器默认请求 4 个颜色附件，本机软件驱动上限是 2。部分存储纹理和缓冲区的请求是 4，设备上限为 3。X11 的 OpenGL 回退也没有可用的显示格式。实验版通过 wgpu 的 `or_worse_values_from` 收窄设备请求。若实际绘制需要更多资源，仍可能失败。
2. 通过设备初始化后，旧 Vulkan 栈在调试构建中无法加载 `cmd_begin_debug_utils_label_ext`。实验版只在原生渲染器去掉 `InstanceFlags::DEBUG`，保留其他标志。这一步用于调试构建，未断言发布构建也需要。

现在探针和客户端共用 `scripts/build-linux.sh` 的 GPUI 适配。除了上述调整，X11 下还优先选择 24 位不透明窗口。应用内根据显卡能力限制请求，不会强制使用软件渲染。探针只测试一个小窗口，完整客户端的验收还需执行项目根目录 README 中的 Wayland 和 X11 测试。

## 复现 Ubuntu 20.04 基线测试

以下命令对应原始 Ubuntu 20.04 x86_64 环境，需提前准备 Rust 1.101.0。请在项目根目录运行。其他发行版请按本机包管理器安装对应的开发库和测试工具。

```bash
sudo apt-get update
sudo apt-get install --no-install-recommends build-essential ca-certificates pkg-config \
  cmake clang libclang-dev libfontconfig1-dev libwayland-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libssl-dev libzstd-dev libvulkan1 libegl1-mesa libgl1-mesa-dri \
  libgl1-mesa-glx mesa-vulkan-drivers fonts-dejavu-core fonts-noto-cjk \
  python3 dbus-x11 xvfb xauth xdotool x11-utils imagemagick weston
bash scripts/build-linux.sh --probe
cd probes/gpui-focal
bash check-x11.sh
bash check-wayland.sh
```

如需对照上游默认设置，先在 `probes/gpui-focal/` 中执行 `cargo build --locked` 和上述两个检查脚本。若显示设备不满足要求，检查脚本以非零状态退出。随后在该目录执行 `bash build-compat.sh`，等同于从根目录运行 `bash scripts/build-linux.sh --probe`，再重复检查。

自动化脚本在独立的虚拟桌面中运行。要验证真实显示驱动，请在图形桌面运行 `desktop-check.sh`。如需在另一台机器复测，可在 `probes/gpui-focal/` 内执行以下命令生成探针压缩包。

```bash
mkdir -p results/gpui-focal-amd64
strip --strip-unneeded -o results/gpui-focal-amd64/gpui-focal-probe target/debug/gpui-focal-probe
cp desktop-check.sh results/gpui-focal-amd64/
tar -C results -czf results/gpui-focal-amd64.tar.gz gpui-focal-amd64
```
