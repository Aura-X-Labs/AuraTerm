use auraterm_terminal_model::{Snapshot, TerminalModel, BACKGROUND, FOREGROUND};

#[test]
fn damage_is_local_and_tracks_scroll_reflow_theme_and_buffer_switches() {
    use auraterm_terminal_model::Viewport;
    let mut model = TerminalModel::new(12, 5);
    let mut view = Viewport::default();
    model.update_viewport(&mut view);
    assert_eq!(view.dirty.len(), 5);
    model.update_viewport(&mut view);
    assert!(view.dirty.is_empty());
    model.feed(b"hello");
    model.update_viewport(&mut view);
    assert_eq!(view.dirty, [0]);
    for data in [
        "\x1b[3;1H中e\u{301}",
        "\x1b[1;2H\x1b[K",
        "\x1b[?1049habc",
        "\x1b[?1049l",
        "\x1b]10;#abcdef\x07",
        "\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6",
    ] {
        model.feed(data.as_bytes());
        model.update_viewport(&mut view);
        assert_eq!(view.frame, model.snapshot(), "{data:?}");
    }
    model.scroll(2);
    model.update_viewport(&mut view);
    assert_eq!(view.frame, model.snapshot());
    model.configure(10, [None; 16], Some(0x112233), None);
    model.resize(8, 3);
    model.update_viewport(&mut view);
    assert_eq!(view.frame, model.snapshot());
    let mut other = Viewport::default();
    model.update_viewport(&mut other);
    assert_eq!(other.frame, model.snapshot());
    model.feed(b"\x1b[2J");
    model.update_viewport(&mut other);
    model.update_viewport(&mut view);
    assert_eq!(view.frame, model.snapshot());
}

#[test]
fn sgr_attributes_and_cursor_styles_survive_the_snapshot() {
    use auraterm_terminal_model::{CursorShape, Flags};
    let mut model = TerminalModel::new(20, 3);
    model.feed(b"\x1b[1;3;4:3;58:2::1:2:3;9mA\x1b[0;2;38;2;90;60;30mB\x1b[0mC");
    let frame = model.snapshot();
    let row = &frame.lines[0];
    assert!(row[0]
        .flags
        .contains(Flags::BOLD_ITALIC | Flags::UNDERCURL | Flags::STRIKEOUT));
    assert_eq!(row[0].underline_color, Some(0x010203));
    assert_eq!(row[1].fg, 0x3c2814);
    assert!(row[2].flags.is_empty());
    for (n, shape) in [
        (1, CursorShape::Block),
        (3, CursorShape::Underline),
        (5, CursorShape::Beam),
    ] {
        for code in n..=n + 1 {
            model.feed(format!("\x1b[{code} q").as_bytes());
            let frame = model.snapshot();
            assert_eq!(frame.cursor_style.shape, shape);
            assert_eq!(frame.cursor_style.blinking, code == n);
        }
    }
    model.feed(b"\x1b]12;#123456\x07\x1b[?25l");
    assert_eq!(model.snapshot().cursor_color, Some(0x123456));
    assert_eq!(model.snapshot().cursor, None);
    model.feed(b"\x1b]112\x07\x1b[?25h");
    assert_eq!(model.snapshot().cursor_color, None);
    assert_eq!(model.snapshot().cursor, Some((3, 0)));
}

#[test]
fn underline_variants_reset_independently_and_follow_palette_changes() {
    use auraterm_terminal_model::{Flags, Viewport};
    let mut model = TerminalModel::new(16, 3);
    let mut view = Viewport::default();
    let mut ansi = [None; 16];
    ansi[1] = Some(0x112233);
    model.configure(10, ansi, None, None);
    model.feed(b"\x1b[58;5;1m\x1b[4:1mA\x1b[4:2mB\x1b[4:3mC\x1b[4:4mD\x1b[4:5mE");
    model.feed(b"\x1b[59mF\x1b[24mG\r\n");
    model.update_viewport(&mut view);
    let row = &view.frame.lines[0];
    for (cell, style) in row.iter().zip([
        Flags::UNDERLINE,
        Flags::DOUBLE_UNDERLINE,
        Flags::UNDERCURL,
        Flags::DOTTED_UNDERLINE,
        Flags::DASHED_UNDERLINE,
    ]) {
        assert_eq!(cell.flags & Flags::ALL_UNDERLINES, style);
        assert_eq!(cell.underline_color, Some(0x112233));
    }
    assert_eq!(row[5].underline_color, None);
    assert!(row[5].flags.contains(Flags::DASHED_UNDERLINE));
    assert!(!row[6].flags.intersects(Flags::ALL_UNDERLINES));
    model.feed(b"\x1b]4;1;#abcdef\x07");
    model.update_viewport(&mut view);
    assert_eq!(view.frame.lines[0][0].underline_color, Some(0xabcdef));
    model.feed(b"\x1b]104;1\x07");
    model.update_viewport(&mut view);
    assert_eq!(view.frame.lines[0][0].underline_color, Some(0x112233));
}

#[test]
fn cursor_on_a_wide_spacer_uses_the_leading_cell() {
    use auraterm_terminal_model::Flags;
    let mut model = TerminalModel::new(8, 2);
    model.feed("A中\x1b[1;3H".as_bytes());
    let frame = model.snapshot();
    assert_eq!(frame.cursor, Some((1, 0)));
    assert!(frame.lines[0][1].flags.contains(Flags::WIDE_CHAR));
    assert!(frame.lines[0][2].flags.contains(Flags::WIDE_CHAR_SPACER));
}

#[test]
fn cursor_defaults_can_be_overridden_and_reset_by_the_application() {
    use auraterm_terminal_model::{CursorShape, CursorStyle};
    let mut model = TerminalModel::new(20, 3);
    let cursor = CursorStyle {
        shape: CursorShape::Beam,
        blinking: true,
    };
    model.configure_display(
        500,
        [None; 16],
        Some(0x654321),
        None,
        cursor,
        Some(0x123456),
    );
    model.feed(b"\x1b]12;?\x07");
    let replies = model.take_replies();
    assert!(String::from_utf8(replies)
        .unwrap()
        .contains("1212/3434/5656"));
    model.feed(b"\x1b[4 q\x1b]12;#010203\x07");
    assert_eq!(model.snapshot().cursor_style.shape, CursorShape::Underline);
    assert!(!model.snapshot().cursor_style.blinking);
    assert_eq!(model.snapshot().cursor_color, Some(0x010203));
    model.feed(b"\x1b[0 q\x1b]112\x07");
    assert_eq!(model.snapshot().cursor_style, cursor);
    assert_eq!(model.snapshot().cursor_color, Some(0x123456));
}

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
