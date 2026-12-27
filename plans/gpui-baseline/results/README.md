# P0 验收记录

2026-12-26，Windows x64、macOS arm64、Linux x64 均已编译并打开 GPUI 窗口。三个目标均使用项目声明的最低 Rust 1.93.0、默认 UI 功能和锁定依赖。对应[验证提交 4f57afe](https://github.com/Aura-X-Labs/AuraTerm/tree/4f57afe87a06bf937f9ba8e24d5cc516312242e5) 与[三平台工作流](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51882347767)。本目录的 JSON 保留当次程序和测试环境信息，`lock_sha256` 按 LF 换行计算。

## 覆盖范围

| P0 交付 | 复核结果 |
|---|---|
| 稳定版构建 | 固定 AuraTerm 0.4.2 的 `d6ed0e9`。[三个目标的安装包、镜像及工具链](../platforms.md) 可追溯至[发行构建日志](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/50596855178)。本轮在三台 CI 运行器、Windows 本机和 Ubuntu 主机分别用独立副本重建前端，每次均转换 166 个模块 |
| 功能清单 | 在构建前后核对 5 份构建输入及全部 30 个 Vue 路径。[功能表](../components.md) 另列 9 个跨组件场景与商店渠道差异 |
| 固定负载 | [12,000 行和 600,000 行](../fixtures/README.md) 都校验完整 SHA-256。3 个任务各通过 14 项脚本测试、8 组 xterm.js 样本和完整双端回放 |
| 图形和打包 | [平台说明](../platforms.md) 区分最低工具链、实际运行版本、显卡要求和安装包约束。原生程序使用开发构建，未签名或分发 |

## 窗口实测

每次均独立启动 4 个真实 PTY。GPUI 依次聚焦各窗格，模拟输入含编号和中文的命令。命令本身没有连续的预期标记，必须经 Shell 回显、VT 解析及聚焦窗格绘制，且到达下一帧。脚本要求进程正常退出、成功标记唯一、窗口尺寸有效、4 个不同会话均有非零输出和关闭记录。窗口尺寸为逻辑像素。

| 环境与运行日志 | 窗口和缩放 | 图形路径 | 结果 |
|---|---|---|---|
| Windows 11 25H2，Ryzen 7 6800H，Rust 1.93.1 | 1100 × 720，150% | D3D11，AMD Radeon Graphics，系统驱动 32.0.21045.35002 | [4/4 通过](windows-local.json) |
| Ubuntu 24.04.5 LTS，Ryzen 9 6900HX，Rust 1.93.0 | 1100 × 720，100% | Xvfb + Xfwm4，Vulkan 1.4.318，Mesa 25.2.8 llvmpipe 软件渲染 | [4/4 通过](linux-local.json) |
| [Windows Server 2025](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51882347767/job/160404422432)，`windows-2025-vs2026` 20261213.340.1 | 1028 × 720，100% | D3D11，Microsoft Basic Render Driver 10.0.26100.33648 | [4/4 通过](windows-ci.json) |
| [macOS 15.8.3](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51882347767/job/160404422264)，`macos-15-arm64` 20261215.0602.1，Xcode 16.4 | 1024 × 653，100% | Metal，系统枚举出 Apple Paravirtual device | [4/4 通过](macos-ci.json) |
| [Ubuntu 26.04.1](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51882347767/job/160404422527)，`ubuntu-26.04` 20261214.36.1 | 1100 × 720，100% | Xvfb + Openbox，Vulkan 1.4.354，Mesa 26.2.4 llvmpipe 软件渲染 | [4/4 通过](linux-ci.json) |

Windows 本机由 GPUI 报告实际适配器，驱动版本取自同机 `Win32_VideoController`。退出两秒后对照进程 ID，未见新增的 cmd、conhost 或 OpenConsole。Windows 云端的 Basic Render Driver 虽返回 `is_software_emulated=false`，仍按虚拟环境记录。macOS 的 GPUI 0.2.2 不返回适配器详情，故原始报告保留 `gpu: null`，另列 Metal 枚举结果。

Ubuntu 主机通过 SSH 复测，内核 7.0.0-44-generic，glibc 2.39，xkbcommon 1.6.0，Python 3.12.3。SSH 会话没有物理显卡渲染节点的访问权限。使用独立工具链和离线缓存，在 1440 × 900、24 位色深的 X11 虚拟屏幕启动窗口，关闭 Xfwm4 合成。退出后复查该用户的进程，未发现原生程序、Xvfb 或 Xfwm4 残留。

在两个本地环境按[原生测试命令](../../../native/README.md)运行，包含隔离 Shell 中文回显和 SSH 回环测试。

| 环境 | 会话核心 | 终端模型 | 原生程序（全特性） | P0 Python 脚本 |
|---|---:|---:|---:|---:|
| Windows 11 | 24 通过 | 7 通过 | 8 通过 | 14 通过 |
| Ubuntu 24.04 | 25 通过 | 7 通过 | 8 通过 | 14 通过 |

[首次 Linux 运行](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51881472048/job/160401568433) 在仅有 Xvfb 时首屏收到 47 字节，但 20 秒内未确认绘制。增加 Openbox 并等待窗口管理器注册后复测通过。验收要求和超时未放宽。此项验证的是 X11，Wayland 与物理 GPU 尚需单独实测。

首轮使用较早的 `33753f4`，[macOS 26.7.3 arm64 任务](https://github.com/Aura-X-Labs/AuraTerm/actions/runs/51881472048/job/160401568686) 也通过了四屏开窗。该运行器使用 Xcode 26.6、SDK 26.5 和虚拟 Metal 设备。上表统一使用第二轮同一提交的结果。

## 离线回放

三个 CI 任务的稳定版均使用 Node 24.24.0、npm 11.21.3 及 xterm.js 6.0.0，原生模型使用 alacritty_terminal 0.26.0 的 release 构建。每次逐行核对 38,400,000 字节的同一份 600,000 行样本。云端数字来自上表对应任务的回放日志。本地复测同样使用单独导出的 `d6ed0e9` 前端和当前原生模型。

| 运行器 | xterm.js 写入至回调，毫秒 | 原生模型 feed，毫秒 |
|---|---:|---:|
| Windows x64 本机，Node 20.20.0 | 6732.37 | 744.89 |
| Ubuntu 24.04 x64，Node 22.23.4 | 1525.30 | 338.93 |
| Windows x64 CI | 7206.97 | 453.30 |
| macOS arm64 CI | 1533.15 | 457.18 |
| Linux x64 CI | 1194.47 | 277.74 |

表内各取一次回放。Ubuntu 24.04 另用离线缓存完整复测了一次，四窗格通过，相同样本的两项时间分别为 1580.44 和 335.98 毫秒。两种计时分别包含异步等待与同步解析，文件读取和逐行核对在计时外，没有连接窗口、PTY 或 GPU。`smoke_wall_ms` 也包含四次焦点切换、定时等待和退出，不能用作启动时间或按键延迟。P1 还需完成[三平台物理桌面交互、持续输出、多会话资源和同机发行构建采样](../README.md#p1-三平台性能与交互采样)。
