# AuraTerm 星环终端

<div align="center">
  <img src="icons/icon.png" alt="AuraTerm Logo" width="128">
</div>

[![CI](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml/badge.svg)](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Aura-X-Labs/AuraTerm)](https://github.com/Aura-X-Labs/AuraTerm/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](LICENSE)

**[English](README.md)** · [官网](https://auraxlab.com) · [下载](https://auraxlab.com/download/auraterm/latest) · [用户手册](https://auraxlab.com/docs) · [更新日志](Changelog.md)

AuraTerm 使用 Rust、GPUI 和 alacritty_terminal 构建原生终端。[AuraTerm 0.5.5](Changelog.md#055) 完善了 macOS 和 Windows 菜单，修复分屏时菜单操作可能落到其他窗格的问题。同步的输出规则经确认后才会生效。升级前请备份工作区。

## 快速开始

安装 Rust 1.93 或更高版本。Windows 需要 MSVC 和 Windows SDK 的 FXC，必要时通过 `GPUI_FXC_PATH` 指定 `fxc.exe` 的完整路径。macOS 需要 Xcode 和 Metal。Ubuntu 的依赖见下方。详见[构建平台说明](plans/gpui-baseline/platforms.md)。

```sh
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig1-dev libwayland-dev libvulkan-dev libssl-dev libzstd-dev libasound2-dev
```

在仓库根目录执行以下命令。

```sh
cargo run
```

默认启用界面、SSH 和完整工作流。macOS 在运行时编译 Metal 着色器，无需单独安装 Metal Toolchain。使用 `cargo run -- --profile target/lab.json` 可启动隔离工作区。

| 命令 | 用途 |
| --- | --- |
| `make build` | 构建优化版。在 Apple Silicon 上还会使用 Python 3.11+ 生成本地签名的 `target/release/AuraTerm.app` |
| `cargo build` | 在 `target/debug` 生成开发版 |
| `cargo build --release` | 生成优化版 `target/release/auraterm`，Windows 后缀为 `.exe` |
| `cargo test` | 运行整个 Rust 工作区的默认特性测试 |
| `cargo run -- --p3-smoke` | 打开隔离测试窗口并自动退出 |
| `make test` | 运行 Rust 全特性测试和 Python 脚本测试 |
| `make help` | 查看 Make 命令，包括 `make run`、`make build` 和 `make build-macos` |

## 使用与开发

在 macOS 上，按 ⌘, 打开「AuraTerm → 设置…」。通过「帮助 → 快捷键」查看常用操作，或选择「帮助 → 用户手册」打开在线文档。

点击标签旁的「+」或按 Ctrl+Shift+N（macOS 也可按 ⌘N），可输入地址、搜索书签或打开最近连接。选择「SSH」后可使用密码、私钥或多因素认证，配置多级跳板机和断线自动重连。在 macOS 和 Windows 上选择「书签 → 书签管理」，Linux 上选择「视图 → 书签管理」，可编辑、分组和批量导入导出书签。打开「设置」对话框可配置终端、键盘、主题、自动化、AI 和安全选项。详见[连接与迁移说明](TERMINAL.md)。

- [原生终端与快捷键](TERMINAL.md)涵盖本地 PTY、标签、分屏和输入。
- [工作区与连接](plans/gpui-baseline/p2/README.md)涵盖 SSH、串口、RFC 2217、Telnet、TCP、搜索、广播和书签。用 Ctrl+Shift+S 保存布局和设置。
- [服务与限制](plans/gpui-baseline/p3/README.md)涵盖文件传输、隧道、日志、AI、同步与协助。同步默认关闭，主动执行的远程操作会访问真实服务。
- [安装、迁移和回退](plans/gpui-baseline/p4/README.md)。已有原生工作区会继续使用。首次无参数启动会在工作区不存在时自动迁移同一渠道的旧设置、书签和本机主机指纹，SSH 密码在解锁匹配的书签时单独迁移，也可在「设置 → 安全」批量迁移。私钥仍保留在旧库。使用 `--profile FILE` 可隔离测试。`make release` 将 `STABLE_VERSION` 与更新日志同步到本地网站仓库，不上传安装包。

## 项目结构

根目录的 [Cargo.toml](Cargo.toml) 同时定义主应用和工作区。主应用从 [src/main.rs](src/main.rs) 启动，与 [crates/](crates/) 下的库共用根目录的 `Cargo.lock` 和 `target/`。

| 模块 | 代码入口 |
| --- | --- |
| GPUI 界面 | [工作区](src/workspace_ui.rs)管理标签页和分屏，[窗格](src/pane.rs)处理输入并绘制终端网格。 |
| 终端 | [会话](src/session.rs)将[会话核心](crates/session-core)分发的输出交给[终端模型](crates/terminal-model)解析。 |
| 连接 | [连接配置](src/transport/endpoint.rs)解析命令和已保存的会话，[传输层](src/transport.rs)负责读写。 |
| 协议 | 应用和服务通过 Cargo 共用[协议库](crates/protocols/src/lib.rs)，包括连接探测、串口参数、RFC 2217、Telnet、Zmodem 检测和 SSH 认证。 |
| 服务 | [工作流](src/workflows.rs)将界面与文件传输、同步等[原生服务](crates/services/src)连接起来。[命令适配器](crates/command/src/lib.rs)限制可调用的操作。 |

贡献前请阅读[贡献指南](CONTRIBUTING.md)并运行 `make test`。

## 许可证

AuraTerm 是自由软件，采用 **GNU 通用公共许可证 v3.0 或更高版本**（`GPL-3.0-or-later`）发布，完整文本见 [LICENSE](LICENSE)。

Copyright (c) 2026 Aura-X-Labs。

0.3.5 及之前的版本以 MIT 许可证发布，这些版本仍可按 MIT 使用；自 0.3.6 起为 GPL-3.0-or-later。第三方组件保留各自的许可证（MIT、Apache-2.0、ISC、BSD、MPL-2.0），均与 GPLv3 兼容。
