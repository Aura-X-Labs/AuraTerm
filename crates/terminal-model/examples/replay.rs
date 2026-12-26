//! Offline counterpart to scripts/gpui-baseline/xterm.cjs.
use auraterm_terminal_model::TerminalModel;
use std::time::{Duration, Instant};

fn main() {
    let path = std::env::args_os().nth(1).expect("pass a logs fixture");
    let data = std::fs::read(path).expect("read fixture");
    let stride = data.iter().position(|b| *b == b'\n').expect("missing LF") + 1;
    assert_eq!(data.len() % stride, 0);
    let mut model = TerminalModel::new(80, 24);
    let mut elapsed = Duration::ZERO;
    let mut lines = 0;
    for chunk in data.chunks(stride * 1000) {
        let start = Instant::now();
        model.feed(chunk);
        elapsed += start.elapsed();
        let count = chunk.len() / stride;
        let cursor = model.snapshot().cursor.unwrap().1;
        for first in (0..count).step_by(24) {
            let distance = count - first;
            model.scroll_to_bottom();
            model.scroll(distance.saturating_sub(cursor) as i32);
            for i in 0..distance.min(24) {
                let row = cursor.saturating_sub(distance) + i;
                lines += 1;
                assert_eq!(
                    model.selection((0, row), (79, row)).trim_end(),
                    format!("{lines:09} AuraTerm 中文 e\u{301} status=ok")
                );
            }
        }
        model.scroll_to_bottom();
    }
    println!(
        "80x24 history=10000 lines={lines} bytes={} parse_ms={:.2}",
        data.len(),
        elapsed.as_secs_f64() * 1000.
    );
}
