# AuraTerm development

Follow the build and platform guidance in [README.md](README.md).
From the repository root, use `cargo run` for the GPUI application,
`cargo build --release` for an optimized build and `cargo test` for the Rust
workspace. Use `make test` for all features and Python checks. Run
`cargo clippy --locked --workspace --all-features --all-targets -- -D warnings`
before submitting Rust changes.

Keep UI and input handling in `native/src`, in-process service handlers in
`native/services` and protocol-independent session and grid code in `crates/`.
Keep the native command allowlist and its tests in sync. Use isolated profiles
and synthetic fixtures for testing. Do not commit generated packages or credentials.

Write commit messages in English in the imperative mood. Describe the change
and include verification steps in the pull request.

## Native workspace

- `native/src/main.rs`, `workspace_ui/`, `pane.rs` and `field.rs` own GPUI focus,
  terminal painting, shortcuts and IME. Keep terminal input and field edits separate.
- `crates/terminal-model` owns alacritty_terminal parsing, scrollback, damage
  and replies. `crates/session-core` owns the PTY broker, leases and event hub.
- `native/src/ssh.rs` and `native/src/transport.rs` connect sessions. Reuse
  `native/protocols` for wire codecs and SSH authentication. Preserve fingerprint
  verification, bounded input queues and cancellation on disconnect.
- `native/services/command/src/lib.rs` defines the service command allowlist.
  Keep credentials out of profile data, logs, fixtures and smoke runs.
- Run `cargo fmt --all -- --check` and `cargo test --locked --workspace`.
  `make test` also exercises the Mac App Store feature, which disables local
  shells on macOS. Check optional feature boundaries with
  `cargo check --locked -p auraterm --no-default-features --features ui,ssh`.
