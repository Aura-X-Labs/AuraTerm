# Terminal model replay

Run these commands from the AuraTerm repository root. The Rust tests use a
checked-in reference and need no window, shell session or Node installation.

```sh
cargo test --locked --manifest-path crates/terminal-model/Cargo.toml
cargo clippy --locked --manifest-path crates/terminal-model/Cargo.toml --all-targets -- -D warnings
```

`alacritty_terminal` 0.26.0 declares Rust 1.85. The standalone Windows lock
includes `home` 0.5.12, which requires Rust 1.88. The first local run used
Rust 1.93.1 on Windows x64.

## Checking the reference

After installing the repository's locked frontend dependencies with `npm ci`,
run `node crates/terminal-model/tests/xterm.mjs`. It feeds the samples to
xterm.js 6.0.0 with the Unicode 11 addon and compares visible cells, RGB
samples, cursor position and selected text against `tests/xterm.json`.
The script uses jsdom for xterm's selection service. It measures no rendering
or input latency. Use `--update` only to regenerate the reference after
changing the cases, then inspect the diff and repeat both checks.

## Session lifecycle

Give each session its own model. Feed ordered bytes after binary protocol
handling. Drain `take_replies()` after feeding and write the bytes back once
on the same session. If a synchronized update stalls, poll `flush_expired()`
while idle and drain replies when it returns true. Call `snapshot()` only
for visible panes. Coordinates are zero-based (column, row), with inclusive
selection endpoints. A blank cell contains a space and the trailing cell
of a wide glyph contains an empty string.

The prototype uses the stable default palette and a 10,000-line history.
It disables OSC 52 clipboard access. Pixel-size queries report zero because
the model only receives cell counts. The fixtures cover selected byte streams
and leave IME, font metrics and graphical interactions to windowed tests.
