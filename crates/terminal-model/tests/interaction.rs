use auraterm_terminal_model::{TermMode, TerminalModel};

#[test]
fn negotiated_keys_and_copy_only_clipboard() {
    let mut model = TerminalModel::new(40, 3);
    model.feed(b"\x1b]52;c;aGk=\x07");
    assert!(model.take_replies().is_empty());
    assert_eq!(model.take_clipboard(), None);
    model.allow_clipboard_copy(true);
    model.configure(100, [None; 16], None, None);
    model.feed(b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07\x1b[>3u\x1b[?u");
    assert_eq!(model.take_replies(), b"\x1b[?3u");
    assert_eq!(model.take_clipboard().as_deref(), Some("hi"));
    assert_eq!(model.take_clipboard(), None);
    assert!(model
        .keyboard_mode()
        .contains(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_EVENT_TYPES));
    model.feed(b"\x1b[<u");
    assert!(model.keyboard_mode().is_empty());
}
#[test]
fn word_line_and_links_use_grid_columns() {
    let mut model = TerminalModel::new(12, 4);
    model.feed(
        "中文 abc def\r\nhttps://example.org\r\n\x1b]8;;https://a.io\x07链\x1b]8;;\x07".as_bytes(),
    );
    let (a, b) = model.click_range((6, 0), false);
    assert_eq!(model.selection(a, b), "abc");
    let (a, b) = model.click_range((1, 2), true);
    assert_eq!(model.selection(a, b).trim_end(), "https://example.org");
    let (text, index) = model.link_text((1, 2));
    assert_eq!(text.trim_end(), "https://example.org");
    assert_eq!(index, Some(13));
    assert_eq!(model.link_text((1, 3)), ("https://a.io".into(), None));
}
