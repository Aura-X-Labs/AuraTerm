# AuraTerm

<div align="center">
  <img src="icons/icon.png" alt="AuraTerm Logo" width="128">
</div>

[![CI](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml/badge.svg)](https://github.com/Aura-X-Labs/AuraTerm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Aura-X-Labs/AuraTerm)](https://github.com/Aura-X-Labs/AuraTerm/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](LICENSE)

**[中文文档](README_CN.md)** · [Website](https://auraxlab.com) · [Download](https://auraxlab.com/download/auraterm/latest) · [User Manual](https://auraxlab.com/docs) · [Changelog](Changelog.md)

AuraTerm is a native terminal built with Rust, GPUI and alacritty_terminal. [AuraTerm 0.5.5](Changelog.md#055) improves menus on macOS and Windows, keeps commands on the focused pane and lets you review synced output rules before they take effect. Back up your workspace before upgrading.

## Quick start

Use Rust 1.93 or newer. Windows needs MSVC and the Windows SDK shader compiler. Set `GPUI_FXC_PATH` to the full path of `fxc.exe` if needed. macOS requires Xcode and Metal. Install the libraries below on Ubuntu. See the [platform notes](plans/gpui-baseline/platforms.md).

```sh
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig1-dev libwayland-dev libvulkan-dev libssl-dev libzstd-dev libasound2-dev
```

Run from the repository root.

```sh
cargo run
```

The default build includes the UI, SSH and workflows. macOS builds compile Metal shaders at runtime, so the separate Metal Toolchain is optional. Use `cargo run -- --profile target/lab.json` for an isolated workspace.

| Command | Purpose |
| --- | --- |
| `make build` | Build the release executable. On Apple silicon, also create a locally signed `target/release/AuraTerm.app` with Python 3.11+ |
| `cargo build` | Build the development binary in `target/debug` |
| `cargo build --release` | Build `target/release/auraterm` with an `.exe` suffix on Windows |
| `cargo test` | Run the Rust workspace tests with default features |
| `cargo run -- --p3-smoke` | Open an isolated test window that exits automatically |
| `make test` | Test all Rust features and run the Python script tests |
| `make help` | List Make targets, including `make run`, `make build` and `make build-macos` |

## Using and developing AuraTerm

- [Native terminal and shortcuts](TERMINAL.md) covers local PTYs, tabs, splits and input. On macOS, use **AuraTerm → Settings…** (⌘,) and **Help → Shortcuts**. **Help → User manual** opens the online guide.
- [Workspaces and connections](plans/gpui-baseline/p2/README.md) covers SSH, serial, RFC 2217, Telnet, TCP, search, broadcast and bookmarks. Use **+** or Ctrl+Shift+N (also ⌘N on macOS) to enter an address, search bookmarks or reopen a recent session. Choose SSH for password, private key or interactive MFA, jump hosts and automatic reconnection. To organize, edit, import or export connections, choose **Bookmarks → Manage bookmarks** on macOS and Windows or **View → Manage bookmarks** on Linux. The [Settings dialog](TERMINAL.md) covers terminal, keyboard, theme, automation, AI and security. Save the dialog with Cmd+S or Ctrl+S. Press Ctrl+Shift+S outside it to save the workspace layout.
- [Workflows and limitations](plans/gpui-baseline/p3/README.md) covers transfers, tunnels, logs, AI, sync and assistance. Sync defaults to off. Explicit remote operations can affect real services.
- [Packaging, migration and rollback](plans/gpui-baseline/p4/README.md) covers workspace compatibility. On first launch without arguments, the workflows build copies settings, bookmarks and matching local SSH pins from the same distribution if no workspace exists. SSH passwords migrate separately when you unlock a matching bookmark or choose Settings → Security → Migrate SSH passwords. Private keys remain in the legacy store. Use `--profile FILE` for isolation. `make release` syncs `STABLE_VERSION` and the changelog to the local site checkout without publishing packages.

## Project layout

The root [Cargo.toml](Cargo.toml) defines the application and the workspace. The application starts in [src/main.rs](src/main.rs). The libraries under [crates/](crates/) share the root lockfile and build directory with the application.

| Area | Where to start |
| --- | --- |
| GPUI | [Workspace](src/workspace_ui.rs) manages tabs and splits. [Pane](src/pane.rs) handles input and draws the terminal grid. |
| Terminal | [Session](src/session.rs) feeds output from the [session core](crates/session-core) into the [terminal model](crates/terminal-model). |
| Connections | [Endpoint](src/transport/endpoint.rs) parses commands and saved sessions. [Transport](src/transport.rs) handles connection I/O. |
| Protocols | The app and services share [connection probes, serial settings, RFC 2217, Telnet, Zmodem detection and SSH authentication](crates/protocols/src/lib.rs) through Cargo. |
| Services | [Workflows](src/workflows.rs) connects the UI to [native services](crates/services/src) such as file transfers and sync. [Command adapters](crates/command/src/lib.rs) expose the allowed operations. |

Read [CONTRIBUTING.md](CONTRIBUTING.md) and run `make test` before opening a pull request.

## License

AuraTerm is free software, released under the **GNU General Public License v3.0 or later** (`GPL-3.0-or-later`). See [LICENSE](LICENSE) for the full text.

Copyright (c) 2026 Aura-X-Labs.

Releases up to and including 0.3.5 were published under the MIT License; those versions remain available under MIT. Everything from 0.3.6 onward is GPL-3.0-or-later. Third-party components keep their own licenses (MIT, Apache-2.0, ISC, BSD, MPL-2.0), all of which are compatible with GPLv3.
