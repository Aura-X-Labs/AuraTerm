# AuraTerm 星环终端

<div align="center">
  <img src="native/icons/icon.png" alt="AuraTerm Logo" width="128">
</div>

[![CI](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml/badge.svg)](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Aura-X-Labs/AuraTerm)](https://github.com/Aura-X-Labs/AuraTerm/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](LICENSE)

**[English](README.md)** · [官网](https://auraxlab.com) · [下载](https://auraxlab.com/download/auraterm/latest) · [用户手册](https://auraxlab.com/docs) · [更新日志](Changelog.md)

AuraTerm 使用 Rust、GPUI 和 alacritty_terminal 构建原生终端。当前源码为 **0.5.1 原生预览版**，官网的稳定版下载和更新渠道独立维护。请保留现有安装并备份配置，用独立配置和测试账号体验预览版。

## 快速开始

安装 Rust 1.93 或更高版本。Windows 需要 MSVC 和 Windows SDK 的 FXC，必要时通过 `GPUI_FXC_PATH` 指定 `fxc.exe` 的完整路径。macOS 需要 Xcode 和 Metal。Ubuntu 的依赖见下方。详见[构建平台说明](plans/gpui-baseline/platforms.md)。

```sh
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig1-dev libwayland-dev libvulkan-dev libssl-dev libzstd-dev libasound2-dev
```

```sh
make run
```

Windows 上安装了 MinGW Make 时使用 `mingw32-make run`。也可以直接执行 `cargo run --locked --manifest-path native/Cargo.toml --features workflows`。

在 macOS 上，如果 Xcode 的 Metal Toolchain 不可用，Make 会自动改为在运行时编译着色器。此时直接使用 Cargo 命令需加上 `--features gpui/runtime_shaders`。

| 命令 | 用途 |
| --- | --- |
| `make run NATIVE_ARGS=--p3-smoke` | 打开隔离测试窗口并自动退出 |
| `make build` 或 `make build-native` | 生成优化版 `native/target/release/auraterm`，Windows 后缀为 `.exe` |
| `make test-native` | 运行应用、协议库和服务的 Rust 测试 |
| `make test` | 额外运行共享库及 Python 脚本测试，需要 Python 3 |
| `make help` | 查看全部命令 |

## 使用与开发

点击标签旁的「+」或按 Ctrl+Shift+N（macOS 也可按 ⌘N），可输入地址、搜索书签或打开最近连接。选择「SSH」后可使用密码、私钥或多因素认证，配置多级跳板机和断线自动重连。在「视图 → 书签管理」可编辑、分组和批量导入导出书签。打开「设置」对话框可配置终端、键盘、主题、自动化、AI 和安全选项。详见[连接与迁移说明](native/README.md)。

- [原生终端与快捷键](native/README.md)涵盖本地 PTY、标签、分屏和输入。
- [工作区与连接](plans/gpui-baseline/p2/README.md)涵盖 SSH、串口、RFC 2217、Telnet、TCP、搜索、广播和书签。用 Ctrl+Shift+S 保存布局和设置。
- [服务与限制](plans/gpui-baseline/p3/README.md)涵盖文件传输、隧道、日志、AI、同步与协助。同步默认关闭，主动执行的远程操作会访问真实服务。
- [安装、迁移和回退](plans/gpui-baseline/p4/README.md)使用独立的预览数据目录。首次无参数启动会在工作区不存在时自动迁移同一渠道的旧设置、书签和本机主机指纹，SSH 密码在解锁匹配的书签时单独迁移，也可在「设置 → 安全」批量迁移。私钥仍保留在旧库。使用 `--profile FILE` 可隔离测试。`make release` 将 `STABLE_VERSION` 与更新日志同步到本地网站仓库，不发布原生预览包。

## 项目结构

| 模块 | 代码入口 |
| --- | --- |
| GPUI 界面 | [工作区](native/src/workspace_ui.rs)管理标签页和分屏，[窗格](native/src/pane.rs)处理输入并绘制终端网格。 |
| 终端 | [会话](native/src/session.rs)将[会话核心](crates/session-core)分发的输出交给[终端模型](crates/terminal-model)解析。 |
| 连接 | [连接配置](native/src/transport/endpoint.rs)解析命令和已保存的会话，[传输层](native/src/transport.rs)负责读写。 |
| 协议 | 应用和服务通过 Cargo 共用[协议库](native/protocols/src/lib.rs)，包括连接探测、串口参数、RFC 2217、Telnet、Zmodem 检测和 SSH 认证。 |
| 服务 | [工作流](native/src/workflows.rs)将界面与文件传输、同步等[原生服务](native/services/src)连接起来。 |

贡献前请阅读[贡献指南](CONTRIBUTING.md)并运行 `make test`。

## 许可证

AuraTerm 是自由软件，采用 **GNU 通用公共许可证 v3.0 或更高版本**（`GPL-3.0-or-later`）发布，完整文本见 [LICENSE](LICENSE)。

Copyright (c) 2026 Aura-X-Labs。

0.3.5 及之前的版本以 MIT 许可证发布，这些版本仍可按 MIT 使用；自 0.3.6 起为 GPL-3.0-or-later。第三方组件保留各自的许可证（MIT、Apache-2.0、ISC、BSD、MPL-2.0），均与 GPLv3 兼容。
