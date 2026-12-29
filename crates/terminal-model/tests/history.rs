use auraterm_terminal_model::TerminalModel;

#[test]
fn selecting_the_padding_before_a_wrapped_wide_glyph_stays_on_the_row() {
    let mut model = TerminalModel::new(4, 2);
    model.feed("abc中".as_bytes());
    assert_eq!(model.selection((0, 0), (3, 0)), "abc");
    assert_eq!(model.selection((3, 0), (3, 0)), "");
    assert_eq!(model.selection((1, 1), (0, 0)), "abc中");
    assert_eq!(model.preceding_row().as_deref(), Some("abc"));
}

#[test]
fn a_wrapped_row_never_appends_a_character_from_the_preceding_row() {
    let mut model = TerminalModel::new(4, 2);
    model.feed("x\r\nabc中".as_bytes());
    assert_eq!(model.preceding_row().as_deref(), Some("abc"));
    model.scroll(1);
    assert_eq!(model.selection((3, 1), (0, 1)), "abc");
}

#[test]
fn case_insensitive_search_agrees_on_final_sigma_and_preserves_columns() {
    let mut model = TerminalModel::new(20, 2);
    model.feed("中ΟΣ ος\r\nline\r\nend".as_bytes());
    let first = model.find("ΟΣ", None, false).unwrap();
    assert_eq!(
        (first.line, first.row, first.start, first.end),
        (-1, 0, 2, 3)
    );
    let second = model.find("οσ", Some(first), false).unwrap();
    assert_eq!((second.start, second.end), (5, 6));
    assert_eq!(model.find("ος", Some(second), true), Some(first));
    assert_eq!(model.find("ΟΣ", Some(second), false), Some(first));
}

#[test]
fn history_search_maps_expanding_letters_combining_marks_and_wide_endpoints() {
    let mut model = TerminalModel::new(12, 2);
    model.feed("İ e\u{301}界\r\nplain\r\nend".as_bytes());
    let hit = model.find("i\u{307} E\u{301}界", None, true).unwrap();
    assert_eq!((hit.start, hit.end), (0, 4));
    assert_eq!(
        model.selection((hit.start, hit.row), (hit.end, hit.row)),
        "İ e\u{301}界"
    );
    assert_eq!(model.find("界", None, false).unwrap().start, 3);
    let before_miss = model.snapshot();
    assert!(model.find("endplain", None, false).is_none());
    assert!(model.find("plain ", None, true).is_none());
    assert_eq!(model.snapshot(), before_miss);
}

#[test]
fn repeated_search_in_a_single_row_wraps_back_to_the_only_hit() {
    let mut model = TerminalModel::new(4, 1);
    model.feed("ab中".as_bytes());
    let hit = model.find("中", None, true).unwrap();
    assert_eq!((hit.start, hit.end), (2, 3));
    assert_eq!(model.find("中", Some(hit), false), Some(hit));
    assert_eq!(model.find("中", Some(hit), true), Some(hit));
}
#[test]
fn chunked_scan_never_scrolls_before_commit_or_reveals_a_stale_hit() {
    use std::task::Poll;
    let mut model = auraterm_terminal_model::TerminalModel::new(120, 3);
    for _ in 0..180 {
        model.feed(b"skip\r\n");
    }
    model.feed("target中\r\n".as_bytes());
    for _ in 0..120 {
        model.feed(b"next\r\n");
    }
    let original = model.snapshot();
    let mut query = model.search("target中", None, false);
    assert!(model.scan(&mut query).is_pending());
    let found = loop {
        if let Poll::Ready(hit) = model.scan(&mut query) {
            break hit;
        }
    };
    assert_eq!(found.unwrap().end, 7);
    assert_eq!(model.snapshot(), original);
    model.feed(b"new");
    assert!(!model.current(&query));
    assert!(model.reveal(&query, found).is_none());
    assert_eq!(model.snapshot().lines[2][0].text, "n");
    let mut query = model.search("missing", None, true);
    model.resize(50, 3);
    assert_eq!(model.scan(&mut query), Poll::Ready(None));
}

#[test]
fn long_ids_are_found_across_soft_wraps_only() {
    for cols in [4, 5, 12, 20] {
        let mut m = TerminalModel::new(cols, 6);
        m.feed("123456789TIMEOUT中a\u{301}\r\nTIMEOUT中a\u{301}".as_bytes());
        let first = m.find("TIMEOUT中a\u{301}", None, false).unwrap();
        let text = m.selection(
            (first.start, first.row),
            (first.end, first.row + first.wrapped_rows),
        );
        assert_eq!(text, "TIMEOUT中a\u{301}");
        let last = m.find("TIMEOUT中a\u{301}", Some(first), false).unwrap();
        assert_ne!(first.line, last.line);
        assert_eq!(m.find("TIMEOUT中a\u{301}", Some(last), true), Some(first));
        assert!(m.find("中a\u{301}TIMEOUT", None, false).is_none());
    }
}
