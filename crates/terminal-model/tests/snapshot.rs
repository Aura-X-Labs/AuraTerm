use auraterm_terminal_model::{Snapshot, TerminalModel, BACKGROUND, FOREGROUND};

#[test]
fn redraw_reuses_rows_and_character_storage() {
    let mut model = TerminalModel::new(80, 24);
    let mut frame = model.snapshot();
    let row = frame.lines[0].as_ptr();
    let first = frame.lines[0][0].text.as_ptr();
    let last = frame.lines[23][79].text.as_ptr();
    model.feed(b"a\x1b[24;80Hz");
    model.snapshot_into(&mut frame);
    assert_eq!(frame.lines[0].as_ptr(), row);
    assert_eq!(frame.lines[0][0].text.as_ptr(), first);
    assert_eq!(frame.lines[23][79].text.as_ptr(), last);
    assert_eq!(frame.lines[0][0].text, "a");
    assert_eq!(frame.lines[23][79].text, "z");
}

#[test]
fn redraw_replaces_text_colors_and_cursor_even_after_resize_and_scroll() {
    let mut model = TerminalModel::new(8, 2);
    let mut frame = Snapshot::default();
    model.feed("\x1b[?25l\x1b[31;44m中e\u{301}".as_bytes());
    model.snapshot_into(&mut frame);
    assert_eq!(frame.cursor, None);
    assert_eq!(frame.lines[0][1].text, "");
    assert_eq!(frame.lines[0][2].text, "e\u{301}");
    // The painter may have applied a light theme to the previous frame.
    frame.lines[1][7].bg = 0xf5f7fa;
    model.feed(b"\x1b[?25h\x1b[m\rxyz");
    model.snapshot_into(&mut frame);
    assert_eq!(frame.cursor, Some((3, 0)));
    assert_eq!(frame.lines[0][1].text, "y");
    assert_eq!(frame.lines[0][2].text, "z");
    assert!(frame
        .lines
        .iter()
        .flatten()
        .all(|c| (c.fg, c.bg) == (FOREGROUND, BACKGROUND)));
    model.feed(b"\r\nnext\r\nlast");
    model.scroll(1);
    model.snapshot_into(&mut frame);
    assert_eq!(frame.lines[0][0].text, "x");
    assert_eq!(frame.cursor, None);
    for (cols, rows) in [(4, 1), (12, 4), (2, 2), (8, 2)] {
        model.resize(cols, rows);
        model.snapshot_into(&mut frame);
        assert_eq!(frame.lines.len(), rows as usize);
        assert!(frame.lines.iter().all(|r| r.len() == cols as usize));
        assert_eq!(frame, model.snapshot());
    }
}

#[test]
fn applying_preferences_recolors_scrollback_but_keeps_truecolor() {
    let mut model = TerminalModel::new(12, 2);
    model.feed(b"A\x1b[31mB\x1b[38;2;1;2;3mC\x1b[0m\r\nline\r\nlast");
    let mut ansi = [None; 16];
    ansi[1] = Some(0xaabbcc);
    model.configure(10, ansi, Some(0x112233), Some(0x445566));
    model.scroll(1);
    let frame = model.snapshot();
    assert_eq!(frame.lines[0][0].text, "A");
    assert_eq!(frame.lines[0][0].fg, 0x112233);
    assert_eq!(frame.lines[0][0].bg, 0x445566);
    assert_eq!(frame.lines[0][1].fg, 0xaabbcc);
    assert_eq!(frame.lines[0][2].fg, 0x010203);
    model.scroll_to_bottom();
    model.configure(0, ansi, None, None);
    model.scroll(1);
    assert_eq!(model.snapshot().lines[0][0].text, "l");
}
