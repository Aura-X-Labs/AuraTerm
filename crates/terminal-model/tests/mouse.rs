use auraterm_terminal_model::{MouseAction::*, TerminalModel};

#[test]
fn application_owns_only_requested_mouse_events() {
    let mut m = TerminalModel::new(240, 24);
    let report = |m: &TerminalModel, action| m.mouse_report(action, (5, 2), false, false);
    assert_eq!(report(&m, Press), None);
    m.feed(b"\x1b[?1000h");
    assert_eq!(report(&m, Press).unwrap(), b"\x1b[M &#");
    assert_eq!(report(&m, Release).unwrap(), b"\x1b[M#&#");
    assert!(report(&m, Drag).unwrap().is_empty());
    assert!(m
        .mouse_report(Press, (223, 0), false, false)
        .unwrap()
        .is_empty());
    m.feed(b"\x1b[?1002h\x1b[?1006h");
    assert_eq!(report(&m, Drag).unwrap(), b"\x1b[<32;6;3M");
    assert_eq!(report(&m, Release).unwrap(), b"\x1b[<0;6;3m");
    assert_eq!(report(&m, MiddlePress).unwrap(), b"\x1b[<1;6;3M");
    assert_eq!(report(&m, MiddleRelease).unwrap(), b"\x1b[<1;6;3m");
    assert_eq!(report(&m, RightPress).unwrap(), b"\x1b[<2;6;3M");
    assert_eq!(report(&m, RightRelease).unwrap(), b"\x1b[<2;6;3m");
    assert_eq!(report(&m, WheelDown).unwrap(), b"\x1b[<65;6;3M");
    m.feed(b"\x1b[?1002l\x1b[?1049h\x1b[?1007h\x1b[?1h");
    assert_eq!(report(&m, WheelUp).unwrap(), b"\x1bOA");
}
