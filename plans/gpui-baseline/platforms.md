# P0 三平台构建、显卡和打包约束

## 已有的构建证据

稳定版使用 [0.4.2 对照提交 d6ed0e9](https://github.com/Aura-X-Labs/AuraTerm/tree/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02)。[稳定版 CI](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/50596855178) 在三台运行器上都执行了 `npm ci` 和 `npm run tauri build -- --target <目标>`，使用 rustc 1.100.1、Node 24.24.0、npm 11.21.3。各行链接指向对应的构建日志。

| 系统及运行器镜像版本 | Rust 目标 | 稳定版发行构建 | GPUI 开发构建 |
|---|---|---|---|
| Windows Server 2025 10.0.26100，`windows-2025-vs2026` 20261213.340.1 | `x86_64-pc-windows-msvc` | [5 分 52 秒，MSI、NSIS、MSIX 及上传包](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/50596855178/job/156123690711) | [3 分 01 秒，Python 3.13.17](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51875378383/job/160381985189) |
| macOS 26.7.3 (25G342)，`macos-26-arm64` 20261215.0569.1 | `aarch64-apple-darwin` | [3 分 54 秒，APP、DMG](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/50596855178/job/156123690766) | [2 分 11 秒，Python 3.13.17](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51875378383/job/160381985132) |
| Ubuntu 26.04.1，`ubuntu-26.04` 20261214.36.1 | `x86_64-unknown-linux-gnu` | [2 分 46 秒，DEB、RPM、AppImage](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/50596855178/job/156123690709) | [1 分 44 秒，Python 3.13.18](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51875378383/job/160381985077) |

[原型 CI](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51875378383) 检出了 PR #124 的测试合并提交 `755cddd`（`f9f9d4c` 合入 `d6ed0e9`）。三个原生任务均使用 rustc 1.101.0，完成了 `cargo build --locked`、全特性测试、Clippy 和 12,000 行离线回放。此批任务未启动窗口。表中耗时取 Cargo 输出的 `Finished` 行，受缓存影响，仅含对应构建步骤，不能用于比较应用性能。镜像同版本不保证同机。

## 工具链下限

| 对象 | 版本依据 | 复测方式 |
|---|---|---|
| 原生客户端 | [原生清单](../../native/Cargo.toml) 声明 Rust 1.93，采用 2024 版语法。[锁文件](../../native/Cargo.lock) 固定 GPUI 0.2.2、alacritty_terminal 0.26.0。后者声明 Rust 1.85，GPUI 未单独声明。 | [P0 工作流](../../.github/workflows/gpui-p0.yml) 在[三个目标上用 Rust 1.93.0 编译并开窗](results/README.md)。这是锁定依赖和默认功能下的项目支持下限。另有 Windows 1.93.1 和上表 1.101.0 的构建。 |
| 稳定版 Rust | [稳定版清单](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/Cargo.toml) 未声明项目下限。Tauri 2.11.5 自身声明 1.77.2，锁定的 `time` 0.3.55、`darling` 0.23.0 等已要求 1.88。 | Windows 本地已使用 1.93.1 构建，三平台可按上表复现。尚未测出稳定版各平台最早能完整编译的补丁版本。 |
| 稳定版前端和 JS 对照 | [锁文件](../../package-lock.json) 中 Vite 8.2.2 和 jsdom 29.1.1 的 Node 范围交集为 `^20.19.0 \|\| ^22.13.0 \|\| >=24.0.0`。 | 完整复测使用 Node 24 和 `npm ci`。本地对照已使用 Node 20.20.0、npm 10.8.2。仅编译 GPUI 时无需前端。 |
| P0 脚本 | Linux 的环境探测使用 Python 3.10 起提供的 `platform.freedesktop_os_release()`。 | CI 统一使用 Python 3.13，Ubuntu 24.04 另测了 3.12.3。记录完整版本及 `rustc -vV`、`cargo -V`、`node -v`、`npm -v`。 |

对照提交与原生程序两个 Cargo 锁文件中的第三方包，逐个按包名和精确版本核对 crates.io 索引的 `rust_version`。两组显式要求的最大值均为 1.88，原生依赖中包括 `home` 0.5.12 和 ICU 2.3 系列。锁文件也包含其他目标和可选依赖，部分包省略了 [rust-version](https://doc.rust-lang.org/cargo/reference/rust-version.html)。复查特定平台时，在对应源码目录运行 `cargo metadata --locked --format-version 1 --filter-platform <目标> --manifest-path <清单>`，按 `resolve.nodes` 过滤 `packages`，最终以选定工具链的编译记录为准。

## 各平台开窗条件

在对应平台的图形会话中，从当前检出的仓库根目录运行 [开窗检查](../../scripts/gpui-baseline/p0.py)。每次使用新的文件名。

```sh
python scripts/gpui-baseline/p0.py --output window.json
```

检查报告中的提交、工作区状态、锁文件摘要、可执行文件摘要、工具链、窗口尺寸、缩放和四个会话的输出与关闭记录。仅在检查通过时登记该环境可开窗。虚拟显示或软件渲染应明确标记，不能据此判断物理显卡、中文候选窗或按键到屏幕呈现的延迟。下列图形约束来自锁定版本的源码。

### Windows x64

- 构建使用 MSVC C++ 工具和 Windows SDK。GPUI 默认嵌入资源清单。[GPUI 构建脚本](https://docs.rs/crate/gpui/0.2.2/source/build.rs) 在正常发行构建时额外调用 `fxc.exe` 编译 HLSL，可通过 `GPUI_FXC_PATH` 指定完整路径。开发构建成功后仍须单独核对发行编译器。
- `gpui-0.2.2/src/platform/windows/directx_devices.rs` 创建 [IDXGIFactory6](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_6/nn-dxgi1_6-idxgifactory6)，枚举支持 D3D11 的适配器，请求功能级别 11.1、11.0 或 10.1，并检查 Shader 4.x 的计算着色器和原始、结构化缓冲区支持。本地 [ConPTY](https://learn.microsoft.com/en-us/windows/console/createpseudoconsole) 的 API 起点为 Windows 10 1809 / Server 2019。该版本仅表示 API 下限。
- 在桌面会话运行。用 PowerShell 的 `Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion` 采集驱动清单，以 `window.gpu` 确认实际适配器和软件渲染标记。远程桌面或虚拟机另记会话类型。

### macOS arm64

- 核对 `uname -m` 为 `arm64`，记录 `sw_vers`、`xcodebuild -version` 和 `xcrun --sdk macosx --show-sdk-version`。构建使用 bindgen 和 Clang。用 `xcrun --sdk macosx metal --version` 与 `xcrun --sdk macosx --find metallib` 检查预编译工具。任一检查失败时，`make run`、`make build` 和 `make test-native` 会启用 `gpui/runtime_shaders`。如需预编译着色器，按 [Apple 安装说明](https://developer.apple.com/documentation/xcode/downloading-and-installing-additional-xcode-components) 补齐 Metal Toolchain。
- 在已登录图形会话中运行 `xcrun swift -e 'import Metal; print(MTLCopyAllDevices().map { $0.name })'`。设备列表为空时，`gpui-0.2.2/src/platform/mac/metal_renderer.rs` 会退出。改用具备 Metal 设备的 arm64 桌面复测。未取得探测结果时标记为未知。
- 该版本 `src/platform/mac/window.rs` 的 `gpu_specs()` 固定返回 `None`。因此 `window.gpu` 为空时，结合设备枚举、系统版本和实际开窗结果记录。不能把候选设备列表当作 GPUI 选中设备的直接证据。

### Linux x64

- 使用 GNU 目标，构建依赖见 [P0 工作流的安装步骤](../../.github/workflows/gpui-p0.yml)，包括 XCB、xkbcommon、Wayland、Fontconfig 和 Vulkan。记录 `cat /etc/os-release`、`uname -r`、`ldd --version`、`vulkaninfo --summary`、`fc-match 'DejaVu Sans Mono'` 和 `fc-match :lang=zh`。
- [GPUI 的显示选择](https://docs.rs/crate/gpui/0.2.2/source/src/platform.rs) 优先使用非空 `WAYLAND_DISPLAY`，其次为 `DISPLAY`。清除 `ZED_HEADLESS`，即使设为空字符串也会启用无窗口模式。X11 需要 XKB 和 XInput 2。分别标记 X11、Wayland、Xvfb 的结果。
- `blade-graphics-0.7.0/src/vulkan/init.rs` 要求驱动与设备支持 Vulkan 1.1 及以上，还检查 `VK_EXT_inline_uniform_block`、`VK_KHR_timeline_semaphore`、`VK_KHR_descriptor_update_template` 和 `VK_KHR_dynamic_rendering`。需支持动态渲染、时间线信号量、至少 256 字节的内联统一缓冲块和当前窗口系统的表面呈现。记录具体驱动及 `is_software_emulated`。
- 在没有物理显示器的 Linux 运行器安装 `xvfb`、`xauth`、`openbox`、`x11-utils`、`mesa-vulkan-drivers`、`vulkan-tools`、`fonts-dejavu-core` 和 `fonts-noto-cjk`。Xvfb 提供显示服务，Openbox 负责窗口管理。等待窗口管理器注册完成，实际渲染器以报告为准。

```sh
env -u ZED_HEADLESS -u WAYLAND_DISPLAY xvfb-run -a -s '-screen 0 1440x900x24' bash -ec '
  openbox --sm-disable &
  for i in {1..50}; do
    if xprop -root _NET_SUPPORTING_WM_CHECK | grep -q "window id"; then break; fi
    sleep .1
  done
  xprop -root _NET_SUPPORTING_WM_CHECK | grep "window id"
  vulkaninfo --summary
  python3 scripts/gpui-baseline/p0.py --output window-xvfb.json
'
```

Ubuntu 24.04 的 [Xfwm4 复测](results/linux-local.json) 使用同样的显示参数。已安装 `xfwm4` 和 `dbus-run-session` 时，将上例的 `bash -ec` 换成 `dbus-run-session -- bash -ec`，把 `openbox --sm-disable &` 换成 `xfwm4 --compositor=off &`，保留窗口管理器就绪检查。每次更换报告文件名。在 SSH 中复测时，先确认当前用户对渲染节点的访问权限，再依据 `window.gpu` 判定实际渲染方式。

## 发行与打包边界

表中所有安装包均来自 Tauri。原生程序只生成独立可执行文件。P0 开窗通过后，签名、安装、升级、沙箱、数据往返和回退仍按 [P4](../GPUI-MIGRATION.md) 分平台验收。

| 平台 | 稳定版约束 |
|---|---|
| Windows | [Tauri 环境](https://v2.tauri.app/start/prerequisites/) 需要 WebView2。[NSIS](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/tauri.conf.json) 按当前用户安装。[MSIX 脚本](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/scripts/package-msix.ps1) 使用 SDK 的 MakeAppx，清单默认最低版本为 `10.0.19041.0`，可由 `AURATERM_MSIX_MIN_VERSION` 覆盖。脚本生成未签名包，商店接收时签名。MSIX 当前保留本地 Shell。 |
| macOS | 直接下载构建生成 APP 和 DMG。[商店配置](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/tauri.appstore.conf.json) 单独指定 macOS 12.0 和 App Sandbox。[商店脚本](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/scripts/package-appstore.sh) 检查描述文件、应用及安装包签名，启用 `app-store` 并禁用本地 Shell。商店最低系统版本仅适用于该配置。 |
| Linux | 旧版依赖 GTK 3、WebKitGTK 4.1、AppIndicator、librsvg、libudev 和 patchelf。发布前在拟支持的最旧发行版检查 glibc 和动态链接库。[Tauri AppImage 说明](https://v2.tauri.app/distribute/appimage/) 建议在提供所需 WebKitGTK 版本的旧系统上构建。CI 生成包只能证明在该镜像上打包成功。 |
