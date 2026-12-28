use auraterm_terminal_model::{TerminalModel, BACKGROUND, FOREGROUND};
use serde::Deserialize;

#[derive(Deserialize)]
struct Replay {
    name: String,
    cols: u16,
    rows: u16,
    input: String,
    scroll: i32,
    start: (usize, usize),
    end: (usize, usize),
    lines: Vec<Vec<String>>,
    colors: Vec<(usize, usize, u32, u32)>,
    cursor: Option<(usize, usize)>,
    selected: String,
}

#[test]
fn matches_xterm_6_at_every_byte_boundary() {
    let cases: Vec<Replay> = serde_json::from_str(include_str!("xterm.json")).unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let input = case.input.as_bytes();
        // Includes single-byte feeds (UTF-8 and CSI split across chunks) as
        // well as an unsplit stream and every possible first split offset.
        for chunk_size in 1..=input.len() {
            let mut model = TerminalModel::new(case.cols, case.rows);
            let mut viewport = auraterm_terminal_model::Viewport::default();
            for chunk in input.chunks(chunk_size) {
                model.feed(chunk);
                model.update_viewport(&mut viewport);
                assert_eq!(
                    viewport.frame,
                    model.snapshot(),
                    "incremental {}",
                    case.name
                );
            }
            model.scroll(case.scroll);
            let snapshot = model.snapshot();
            let context = format!("{} in chunks of {chunk_size}", case.name);
            assert_eq!(snapshot.cursor, case.cursor, "{context}");
            let text: Vec<Vec<_>> = snapshot
                .lines
                .iter()
                .map(|line| line.iter().map(|cell| cell.text.as_str()).collect())
                .collect();
            assert_eq!(text, case.lines, "{context}");
            for &(col, row, fg, bg) in &case.colors {
                let cell = &snapshot.lines[row][col];
                assert_eq!((cell.fg, cell.bg), (fg, bg), "{context}");
            }
            assert_eq!(
                model.selection(case.start, case.end),
                case.selected,
                "{context}"
            );
            assert_eq!(
                model.selection(case.end, case.start),
                case.selected,
                "{context}"
            );
        }
    }
}

#[test]
fn replies_are_ordered_drained_once_and_session_local() {
    let mut a = TerminalModel::new(80, 24);
    let mut b = TerminalModel::new(80, 24);
    a.feed(b"ab\x1b[6");
    assert!(a.take_replies().is_empty());
    a.feed(b"n\x1b[5n\x1b]11;?\x07");
    assert_eq!(
        a.take_replies(),
        b"\x1b[1;3R\x1b[0n\x1b]11;rgb:0000/0000/0000\x07"
    );
    assert!(a.take_replies().is_empty());
    assert!(b.take_replies().is_empty());
}

#[test]
fn mode_changes_affect_paste_cursor_and_arrows() {
    let mut model = TerminalModel::new(12, 3);
    assert_eq!(model.paste("a\r\nb\nc"), b"a\rb\rc");
    assert!(!model.application_cursor());
    model.feed(b"\x1b[?1h\x1b[?2004h\x1b[?25l");
    assert!(model.application_cursor());
    assert_eq!(model.snapshot().cursor, None);
    assert_eq!(model.paste("a\x1b[201~\nb"), b"\x1b[200~a[201~\rb\x1b[201~");
    model.feed(b"\x1b[?25h\x1b[?2004l");
    assert_eq!(model.snapshot().cursor, Some((0, 0)));
    assert_eq!(model.paste("a"), b"a");
}

#[test]
fn palette_inverse_and_reset() {
    let mut model = TerminalModel::new(12, 3);
    model.feed(b"\x1b[31;44mA\x1b[7mB\x1b[0;38;5;196;48;5;250mC\x1b[mD");
    let snapshot = model.snapshot();
    let colors: Vec<_> = snapshot.lines[0][..4]
        .iter()
        .map(|c| (c.fg, c.bg))
        .collect();
    assert_eq!(
        colors,
        [
            (0xc35b65, 0x6ca0d8),
            (0x6ca0d8, 0xc35b65),
            (0xff0000, 0xbcbcbc),
            (FOREGROUND, BACKGROUND),
        ]
    );
}

#[test]
fn history_is_bounded_and_keeps_the_live_cursor_offscreen() {
    let mut model = TerminalModel::new(8, 2);
    for n in 0..10_010 {
        model.feed(format!("{n}\r\n").as_bytes());
    }
    model.scroll(1);
    model.scroll(i32::MAX);
    assert_eq!(model.selection((0, 0), (7, 0)), "9");
    assert!(model.snapshot().cursor.is_none());
    model.scroll_to_bottom();
    assert_eq!(model.selection((0, 0), (7, 0)), "10009");
    assert_eq!(model.snapshot().cursor, Some((0, 1)));
}

#[test]
fn resize_preserves_text_and_limits_selection_to_viewport() {
    let mut model = TerminalModel::new(0, 0);
    model.resize(8, 2);
    model.feed(b"hello");
    model.resize(12, 4);
    let snapshot = model.snapshot();
    assert_eq!(snapshot.lines.len(), 4);
    assert_eq!(snapshot.lines[0].len(), 12);
    assert_eq!(model.selection((0, 0), (usize::MAX, 0)), "hello");
}
