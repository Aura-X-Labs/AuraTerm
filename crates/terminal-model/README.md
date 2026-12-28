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

## Replay data

The Rust tests check the saved xterm.js 6.0.0 reference in `tests/xterm.json`.
It covers visible cells, RGB samples, cursor position and selected text.
Review changes to this fixture separately from parser changes.

## Measuring viewport work

Run `cargo run --release --locked --manifest-path crates/terminal-model/Cargo.toml --example viewport`
from the repository root on an idle machine. The example reports median
microseconds per call over 24 samples, using a 120×40 grid with 10,000 lines
of history. It compares fresh and reused snapshots, the unchanged viewport
fast path, a feed touching one row and a missing query in alternating directions.
The final line is JSON. These timings exclude font shaping, display and PTY
latency. Compare the same build profile and machine across runs.

## Session lifecycle

Give each session its own model. Feed ordered bytes after binary protocol
handling. Drain `take_replies()` after feeding and write the bytes back once
on the same session. When `sync_deadline()` returns a time, wait for either
the next packet or that deadline. At expiry call `flush_expired()`, drain
replies and redraw. Otherwise block on the queue. Call `finish_stream()`
at EOF to display an unfinished synchronized update.

Use `snapshot()` for a one-off copy or `snapshot_into()` to overwrite all
cells in a reusable buffer. In a visible pane, retain a `Viewport` for one
model and call `update_viewport()` before each draw. Only rows in `dirty`
need their highlights and text layouts rebuilt. Keep selection, preedit and
cursor overlays separate. Discard the viewport when hiding the pane.

Use `search()` to start a history scan and `scan()` to advance one batch
per lock acquisition. Release the model between batches. Only `reveal()`
scrolls to a result. Discard stale work if `current()` returns false or if
the requesting pane or selection has changed.

Coordinates are zero-based (column, row), with inclusive
selection endpoints. A blank cell contains a space and the trailing cell
of a wide glyph contains an empty string.

The prototype uses the stable default palette and a 10,000-line history.
It disables OSC 52 clipboard access. Pixel-size queries report zero because
the model only receives cell counts. The fixtures cover selected byte streams
and leave IME, font metrics and graphical interactions to windowed tests.
