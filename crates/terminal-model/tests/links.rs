use auraterm_terminal_model::TerminalModel;

fn screen(text: &str) -> TerminalModel {
    let mut model = TerminalModel::new(96, 8);
    model.feed(text.as_bytes());
    model
}

#[test]
fn table_continuations_stay_in_their_own_column() {
    let model = screen(concat!(
        "  评审 (https://example.org/team/    通过   CI (https://\r\n",
        "  project/-/merge_requests/         1/1     build.example.org/logs/\r\n",
        "  885)                                      42)",
    ));
    for at in [(9, 0), (5, 1), (4, 2)] {
        let link = model.web_link(at).unwrap();
        assert_eq!(
            link.url,
            "https://example.org/team/project/-/merge_requests/885"
        );
        assert_eq!(link.spans, [(0, 8..33), (1, 2..27), (2, 2..5)]);
    }
    for at in [(49, 0), (47, 1), (44, 2)] {
        assert_eq!(
            model.web_link(at).unwrap().url,
            "https://build.example.org/logs/42"
        );
    }
    for at in [(2, 0), (7, 0), (5, 2), (36, 0), (37, 1), (42, 2)] {
        assert!(model.web_link(at).is_none(), "{at:?}");
    }
}

#[test]
fn unrelated_lines_and_another_url_do_not_extend_a_link() {
    for tail in [
        "next command",
        "https://other.test/x)",
        "  not-aligned)",
        "status   other)",
        "",
        "user@other.test/)",
    ] {
        let model = screen(&format!("(https://example.org/a/\r\n{tail}"));
        assert_eq!(
            model.web_link((5, 0)).unwrap().url,
            "https://example.org/a/"
        );
    }
    let model = screen("https://example.org/\r\nunrelated/output");
    assert!(model.web_link((2, 1)).is_none());
    assert_eq!(model.web_link((3, 0)).unwrap().url, "https://example.org/");
}

#[test]
fn explicit_links_override_display_text_and_only_allow_web_targets() {
    let model =
        screen("\x1b]8;;https://example.org/mr/42\x07评审 42\x1b]8;;\x07  \x1b[34;4mMR 43\x1b[0m");
    let link = model.web_link((1, 0)).unwrap();
    assert_eq!(link.url, "https://example.org/mr/42");
    assert_eq!(link.spans, [(0, 0..7)]);
    assert!(model.web_link((10, 0)).is_none());
    for target in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ssh://example.org",
    ] {
        let model = screen(&format!(
            "\x1b]8;;{target}\x07https://example.org\x1b]8;;\x07"
        ));
        assert!(model.web_link((1, 0)).is_none());
    }
}

#[test]
fn soft_wrap_uses_grid_columns_and_excludes_trailing_punctuation() {
    let mut model = TerminalModel::new(16, 4);
    model.feed("中文 (https://example.org/a(b)).".as_bytes());
    for at in [(6, 0), (1, 1)] {
        let link = model.web_link(at).unwrap();
        assert_eq!(link.url, "https://example.org/a(b)");
        assert_eq!(link.spans, [(0, 6..16), (1, 0..14)]);
    }
    assert!(model.web_link((14, 1)).is_none());
    assert!(model.web_link((15, 1)).is_none());
}

#[test]
fn hard_wrap_never_changes_the_host_or_crosses_a_column_gutter() {
    let model = screen("(https://\r\nexample.org\r\n.other.test/x)");
    assert!(model.web_link((2, 1)).is_none());
    let model = screen("(https://\r\nhttps://other.test/x)");
    assert!(model.web_link((2, 0)).is_none());
    assert_eq!(model.web_link((2, 1)).unwrap().url, "https://other.test/x");

    let model = screen(
        "│ MR (https://example.org/a/ │ status │\r\n│ 42)                        │ passed │",
    );
    for at in [(8, 0), (2, 1)] {
        assert_eq!(model.web_link(at).unwrap().url, "https://example.org/a/42");
    }
    let model = screen("(https://example.org/a/\r\none/\r\ntwo/\r\nthree/\r\nfour/\r\nfive/\r\nsix/\r\nseven/\r\n8)");
    assert!(model.web_link((1, 3)).is_none());
}

#[test]
fn osc8_soft_wrapped_labels_are_one_target() {
    let mut model = TerminalModel::new(12, 4);
    model.feed(b"see \x1b]8;;https://example.org/log\x07build output\x1b]8;;\x07");
    for at in [(6, 0), (1, 1)] {
        let link = model.web_link(at).unwrap();
        assert_eq!(link.url, "https://example.org/log");
        assert_eq!(link.spans, [(0, 4..12), (1, 0..4)]);
    }
}

#[test]
fn history_links_only_highlight_their_visible_rows() {
    let mut model = TerminalModel::new(16, 2);
    model.feed(b"https://example.org/path\r\nnext");
    assert_eq!(model.web_link((2, 0)).unwrap().spans, [(0, 0..8)]);
    model.scroll(1);
    assert_eq!(
        model.web_link((2, 0)).unwrap().spans,
        [(0, 0..16), (1, 0..8)]
    );
    assert!(model.web_link((16, 0)).is_none());
    assert!(model.web_link((0, 2)).is_none());
}
