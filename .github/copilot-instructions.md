# AuraTerm development

Follow the build and platform guidance in [README.md](../README.md).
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
