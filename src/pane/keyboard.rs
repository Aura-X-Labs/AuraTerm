use auraterm_terminal_model::TermMode as Mode;
use gpui::Keystroke;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Phase {
    Press,
    Repeat,
    Release,
}

pub(super) fn meta_enabled(setting: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        // GPUI merges both Options. AppKit also exposes the device-specific
        // NX_DEVICELALTKEYMASK and NX_DEVICERALTKEYMASK from IOLLEvent.h.
        // SAFETY: read the class property on the GPUI event thread.
        let flags = unsafe { objc2_app_kit::NSEvent::modifierFlags_class() }.0;
        match setting {
            "left" => flags & 0x20 != 0,
            "right" => flags & 0x40 != 0,
            "both" => true,
            _ => false,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = setting;
        true
    }
}

pub(super) fn encode(
    k: &Keystroke,
    app: bool,
    mode: Mode,
    meta: bool,
    phase: Phase,
) -> Option<Vec<u8>> {
    let m = k.modifiers;
    let key = k.key.as_str();
    let events = mode.contains(Mode::REPORT_EVENT_TYPES);
    let all = mode.contains(Mode::REPORT_ALL_KEYS_AS_ESC);
    let enhanced = all || mode.contains(Mode::DISAMBIGUATE_ESC_CODES);
    let release = phase == Phase::Release;
    // Leave plain F10 (including enhanced keyboard releases) to terminal apps.
    #[cfg(windows)]
    if crate::workspace_ui::menu_shortcut(k) {
        return None;
    }
    if m.platform
        || (release && !events)
        || (m.control
            && (key == "tab"
                || (m.shift
                    && matches!(
                        key,
                        "k" | "t"
                            | "w"
                            | "d"
                            | "n"
                            | "f"
                            | "b"
                            | "s"
                            | "e"
                            | "o"
                            | "r"
                            | "x"
                            | "p"
                            | "m"
                            | "c"
                            | "v"
                    ))))
    {
        return None;
    }
    let mods = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let event = match phase {
        Phase::Release => ":3",
        Phase::Repeat if events => ":2",
        _ => "",
    };
    let params = if mods > 1 || !event.is_empty() {
        format!(";{mods}{event}")
    } else {
        String::new()
    };
    let function = match key {
        "up" => (1, 'A'),
        "down" => (1, 'B'),
        "right" => (1, 'C'),
        "left" => (1, 'D'),
        "home" => (1, 'H'),
        "end" => (1, 'F'),
        "insert" => (2, '~'),
        "delete" => (3, '~'),
        "pageup" => (5, '~'),
        "pagedown" => (6, '~'),
        "f1" => (1, 'P'),
        "f2" => (1, 'Q'),
        "f3" if enhanced => (13, '~'),
        "f3" => (1, 'R'),
        "f4" => (1, 'S'),
        "f5" => (15, '~'),
        "f6" => (17, '~'),
        "f7" => (18, '~'),
        "f8" => (19, '~'),
        "f9" => (20, '~'),
        "f10" => (21, '~'),
        "f11" => (23, '~'),
        "f12" => (24, '~'),
        _ => (0, 'u'),
    };
    let (number, suffix) = function;
    if number != 0 {
        return Some(
            if params.is_empty() && number == 1 {
                let prefix = if !enhanced && (app || key.starts_with('f')) {
                    'O'
                } else {
                    '['
                };
                format!("\x1b{prefix}{suffix}")
            } else {
                format!("\x1b[{number}{params}{suffix}")
            }
            .into_bytes(),
        );
    }
    let special = match key {
        "escape" => Some(27),
        "enter" => Some(13),
        "tab" => Some(9),
        "backspace" => Some(127),
        _ => None,
    };
    let printable = if key == "space" {
        Some(' ')
    } else {
        key.chars().next().filter(|c| c.len_utf8() == key.len())
    };
    if m.alt
        && printable.is_some()
        && (!meta || (m.control && !cfg!(target_os = "macos") && !enhanced))
    {
        return None; // Option composition / AltGr
    }
    if all
        || (enhanced && (m.control || m.alt || key == "escape" || (m.shift && special.is_some())))
    {
        let code = special.or_else(|| printable.map(|c| c.to_ascii_lowercase() as u32))?;
        let mut sequence = code.to_string();
        let shifted = printable.map(|c| if m.shift { c.to_ascii_uppercase() } else { c });
        if mode.contains(Mode::REPORT_ALTERNATE_KEYS)
            && m.shift
            && let Some(c) = shifted
            && c as u32 != code
        {
            sequence.push_str(&format!(":{}", c as u32));
        }
        sequence.push_str(&params);
        if !release
            && !m.control
            && !m.alt
            && mode.contains(Mode::REPORT_ASSOCIATED_TEXT)
            && let Some(c) = shifted
        {
            if params.is_empty() {
                sequence.push(';');
            }
            sequence.push(';');
            let text = k.key_char.clone().unwrap_or_else(|| c.to_string());
            sequence.push_str(
                &text
                    .chars()
                    .map(|c| (c as u32).to_string())
                    .collect::<Vec<_>>()
                    .join(":"),
            );
        }
        return Some(format!("\x1b[{sequence}u").into_bytes());
    }
    if release {
        return None;
    }
    if key == "tab" && m.shift {
        return Some(b"\x1b[Z".to_vec());
    }
    let mut bytes = if m.alt { vec![27] } else { vec![] };
    if let Some(byte) = special {
        bytes.push(if key == "backspace" && m.control {
            8
        } else {
            byte as u8
        });
    } else if m.control {
        let c = printable?.to_ascii_uppercase();
        bytes.push(match c {
            ' ' | '2' => 0,
            '/' | '7' | '_' | '-' => 31,
            '6' | '^' => 30,
            '?' => 127,
            '@'..=']' if !m.shift || c == '@' => c as u8 & 31,
            _ => return None,
        });
    } else if m.alt {
        let c = printable?;
        bytes.extend_from_slice(
            if m.shift { c.to_ascii_uppercase() } else { c }
                .encode_utf8(&mut [0; 4])
                .as_bytes(),
        );
    } else {
        return None;
    } // GPUI text input, including IME commits
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_negotiated_keys() {
        let send = |s: &str, mode, phase| {
            encode(&Keystroke::parse(s).unwrap(), false, mode, true, phase).unwrap()
        };
        for (key, bytes) in [
            ("alt-backspace", "\x1b\x7f"),
            ("ctrl-backspace", "\x08"),
            ("ctrl-/", "\x1f"),
            ("alt-enter", "\x1b\r"),
            ("alt-f", "\x1bf"),
            ("ctrl-f12", "\x1b[24;5~"),
            ("ctrl-shift-@", "\0"),
        ] {
            assert_eq!(send(key, Mode::empty(), Phase::Press), bytes.as_bytes());
        }
        let mode = Mode::DISAMBIGUATE_ESC_CODES | Mode::REPORT_EVENT_TYPES;
        assert_eq!(send("shift-enter", mode, Phase::Press), b"\x1b[13;2u");
        assert_eq!(send("ctrl-i", mode, Phase::Press), b"\x1b[105;5u");
        assert_eq!(send("tab", mode, Phase::Press), b"\t");
        assert_eq!(send("ctrl-i", mode, Phase::Repeat), b"\x1b[105;5:2u");
        assert_eq!(send("ctrl-i", mode, Phase::Release), b"\x1b[105;5:3u");
        assert_eq!(
            send("a", Mode::KITTY_KEYBOARD_PROTOCOL, Phase::Press),
            b"\x1b[97;;97u"
        );
    }
}
