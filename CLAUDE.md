# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

AuraTerm is a modern, cross-platform terminal emulator built with **Tauri v2** (Rust backend) and **Vue 3 + TypeScript** (frontend). It supports SSH2 (with SFTP), Serial Port, Telnet, and Local Shell connections, with tab management, split-pane layouts, session logging, and a WebGL-accelerated Xterm.js renderer.

---

## Build, Lint & Type-Check Commands

### Frontend (Vue / TypeScript)
```bash
npm install            # Install all dependencies
npm run build          # Vue TSC type-check + Vite production build (use to validate TS/Vue changes)
```

### Rust / Tauri backend
```bash
cd src-tauri && cargo check    # Validate Rust changes without a full build
cd src-tauri && cargo clippy --all-targets -- -D warnings   # Lint (CI fails on any warning)
cd src-tauri && cargo build    # Compile the Rust backend
```

### Full App (Development & Production)
```bash
npm run tauri dev          # Start dev server (runs `npm run dev` + Tauri in watch mode)
npm run tauri build        # Production build + platform installer bundle
make build                 # Equivalent to `npm run tauri build` with elapsed-time reporting
```

> **Important:** Always use the `npm run tauri …` wrappers instead of the bare `tauri` CLI — the wrapper runs `scripts/sync_version.py` first, which keeps version numbers in sync across `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, and `package-lock.json`.

### Windows-specific release variants
```bash
npm run tauri:store                # Microsoft Store build (no-bundle + microsoftstore config)
npm run package:msix               # Package MSIX installer
npm run package:msixupload         # Package MSIX upload bundle
```

### Utility
```bash
make clean             # Remove src-tauri/target and dist directories
make release           # Sync Changelog.md AND the current version into ../AuraXLabs
                       # (site changelog page + AURATERM_LATEST_VERSION pin);
                       # override the site checkout location with AURAXLABS_DIR
make test-scripts      # Python dependency, release and GPUI baseline tests
npm run sync:version   # Manually sync version across all config files
```

---

## Testing

See [Testing](README.md#testing) for the frontend, Rust and Python suites and [CI](.github/workflows/ci.yml) for the shared crates and native preview. Use the Tauri development build for interactive PTY, SSH and hardware serial checks.

---

## Architecture Overview

The [project layout](README.md#project-layout) groups Vue components and their helpers by feature. Tauri owns system operations and exposes commands and events. The [GPUI preview](native/README.md) uses the same Rust session core and has a separate build.

### Key Event Flow
- Rust emits `pty-output` and `pty-exit` events to the frontend via `AppHandle::emit()`
- Frontend invokes Tauri commands (e.g., `write_ssh_pty_input`, `start_pty`) via `@tauri-apps/api/core`'s `invoke()`
- Menu actions are dispatched as Tauri events (`menu-new-ssh`, `menu-split-right`, etc.) and handled in `useAppEventListeners.ts`

---

## Key Directories & Files

| Path | Purpose |
|------|---------|
| `src/` | All Vue 3 frontend source |
| `src/App.vue` | Root component: tab bar, dialogs, pane layout orchestration |
| `src/terminal/TerminalComponent.vue` | Xterm.js terminal instance, keyboard/mouse events |
| `src/composables/` | Shared Vue composables |
| `src/composables/useAppEventListeners.ts` | Tauri window/menu event listener registration |
| `src/composables/useTerminalSearch.ts` | Xterm search addon integration |
| `src/composables/useTerminalSearchBar.ts` | App-level find bar: query/toggles, per-tab results, find next/previous |
| `src/composables/useTerminalSessionCommands.ts` | IPC wrappers for all session types |
| `src/composables/useWorkspacePersistence.ts` | Debounced workspace state save |
| `src/composables/usePaneLayout.ts` | Binary-tree split-pane layout engine |
| `src/settings.ts` | `AppSettings` interface, defaults, theme derivation |
| `src/types.ts` | Shared types: `SessionConfig`, `SshConfig`, `SavedConnection`, etc. |
| `src/terminal/logging.ts` | Log filename template renderer |
| `src/main.ts` | Vue app entry point; fetches startup dir via Tauri |
| `src-tauri/src/` | Tauri backend source |
| `src-tauri/src/main.rs` | PTY management, window handling, command registration |
| `src-tauri/src/ssh/mod.rs` | SSH2 session entry point with auth and transfer submodules |
| `src-tauri/src/serial.rs` | Serial port connection handling |
| `src-tauri/src/telnet.rs` | Async Telnet session (tokio TCP) |
| `src-tauri/src/connections.rs` | Saved connections CRUD (stored in app config dir as `connections.json`) |
| `src-tauri/src/settings.rs` | App settings persistence (stored as `settings.json`) |
| `src-tauri/tauri.conf.json` | Tauri app config (window, bundle, build commands) |
| `src-tauri/capabilities/default.json` | Tauri permission capabilities |
| `scripts/sync_version.py` | Version sync utility (package.json → tauri.conf.json, Cargo.toml) |
| `scripts/make_icons.swift` | Draws the app icon and writes `src-tauri/icons/icon.{icns,png,ico}` (`swift scripts/make_icons.swift`, macOS only) |
| `scripts/sync_site.py` | Push the changelog + current version into the AuraXLabs site checkout on release |
| `scripts/test_sync_site.py` | Tests for the above (`make test-scripts`) |
| `.github/workflows/ci.yml` | CI: type-check + cross-platform builds |
| `.github/workflows/release.yml` | Release: triggered on `v*` tags |
| `docs/` (symlinked) | Project documentation (Windows-Release.md, features, etc.) |

---

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Frontend framework | Vue 3 (Composition API, `<script setup>`) |
| Frontend language | TypeScript 6 |
| Terminal renderer | Xterm.js 6.x (`@xterm/xterm` 6.0) with WebGL addon |
| Xterm addons | `addon-fit` 0.11, `addon-search` 0.16, `addon-unicode11` 0.9, `addon-web-links` 0.12, `addon-webgl` 0.19 |
| Build tool | Vite 8 + `@vitejs/plugin-vue` |
| Desktop runtime | Tauri v2 |
| Backend language | Rust (edition 2021) |
| SSH library | `russh` 0.62 (keys via `russh::keys`) + `russh-sftp` |
| Serial port | `serialport` 4.8 |
| PTY (local shell) | `portable-pty` 0.8 |
| Async runtime | Tokio (multi-thread, full features) |
| Serialization | `serde` + `serde_json` |
| OS plugin | `tauri-plugin-os` |

---

## Conventions & Important Notes

### Commit Messages
All commit messages **must be in English** and follow imperative mood format:
- Short summary (≤72 chars): `Fix: resolve SSH timeout`, `Feat: add serial port auto-detect`
- Optionally followed by a blank line and detailed description

### Code Organization
- **Protocol-specific logic stays in dedicated Rust modules**: `ssh/mod.rs`, `serial.rs`, `telnet.rs`
- **All Tauri commands are registered** in `src-tauri/src/main.rs` via `tauri::generate_handler![]`
- **Frontend composables** in `src/composables/` handle shared behavior; avoid duplicating logic in components
- **`App.vue`** is the orchestrator; keep it as a coordinator, not a logic dumping ground

### Specific Gotchas
- **Tab drag-and-drop** uses pointer/mouse-driven DOM hit testing — **not** native HTML5 drag-and-drop
- **SSH keyboard input** is batched on the frontend before invoking Tauri commands (not per-character)
- **Window minimize/maximize/close** are handled via Rust Tauri commands (custom titlebar, `decorations: false`)
- **UI theme** is derived via `settings.uiThemeMode` and `deriveUiTheme(theme, uiThemeMode)` — three modes: `follow-terminal`, `light`, `dark`
- **Screen/tmux reconnect**: keep TERM selection dynamic; do not assume a specific terminfo entry exists on the remote
- **Xterm addon versions**: the addons are versioned in lockstep with `@xterm/xterm` (6.x pairs with `addon-search` 0.16) — upgrade them together. `TerminalComponent.vue` creates the search addon with `highlightLimit: 0` to stop it decorating every match, which froze macOS WebKit on large buffers; re-check search on macOS after any xterm/addon upgrade
- **Never use `window.confirm` / `window.alert` / `window.prompt`** — they are silent no-ops in the macOS WebView (wry implements no WKUIDelegate JS-dialog handlers; `confirm` always returns `false`). Use `confirmDialog`/`alertDialog` from `src/dialogs/nativeDialogs.ts` (tauri-plugin-dialog) and `promptText` from `src/dialogs/promptDialog.ts` (in-app modal hosted by `PromptDialogHost.vue` in App.vue)
- **Version bumping**: only update `package.json` version; the sync script propagates it everywhere else. Run `npm run sync:version` (or just use `npm run tauri …` which runs it automatically)

### Data Persistence
App config and connections are stored in the **Tauri app config directory** (platform-specific):
- `settings.json` — all app settings (theme, font, scroll, shell, log paths, workspace state)
- `connections.json` — saved SSH/Serial/Telnet bookmarks

### Linux Build Dependencies
When building on Ubuntu/Debian, the following system packages are required:
```bash
sudo apt-get install -y libgtk-3-dev libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libudev-dev
```

---

## Configuration & Environment Setup

### Prerequisites
1. **Rust** (stable toolchain) — install via [rustup](https://rustup.rs/)
2. **Node.js** v20.19+ or v22.12+ (required by Vite 8); CI builds on v24
3. **Python 3** — required for `scripts/sync_version.py` and `scripts/sync_site.py`
4. **Tauri CLI** — installed as a dev dependency via npm (`@tauri-apps/cli`)

### Windows MSIX builds
MSIX packaging reads optional environment variables for store metadata:
- `AURATERM_MSIX_PACKAGE_NAME`
- `AURATERM_MSIX_PUBLISHER`
- `AURATERM_MSIX_PUBLISHER_DISPLAY_NAME`
- `AURATERM_MSIX_DISPLAY_NAME`
- `AURATERM_MSIX_DESCRIPTION`
- `AURATERM_MSIX_MIN_VERSION`
- `AURATERM_MSIX_MAX_VERSION_TESTED`
- `AURATERM_MSIX_DESKTOP_SHORTCUT` — set to `0`/`false`/`no`/`off` to omit the desktop shortcut (on by default)

The package declares a desktop shortcut via the `desktop7` `windows.shortcut` manifest extension. The
Start menu entry is created automatically from `<Application>`, so only the desktop shortcut is declared.
`desktop7` is listed in `IgnorableNamespaces`, so Windows builds older than 19645 ignore the extension and
install the package without a desktop shortcut instead of failing manifest validation.

See `docs/Windows-Release.md` for full Windows release and code-signing instructions.

### Vite dev server
Vite is configured (`vite.config.ts`) to run on **port 1420** (strict — will fail if occupied). Tauri's `devUrl` points to `http://localhost:1420`.
