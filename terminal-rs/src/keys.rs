//! Keystroke -> terminal byte sequences.
//!
//! Printable keys are deliberately *not* encoded here: they return None so the
//! event continues to the macOS input method, which is what composes Hangul.

use crate::hangul;
use alacritty_terminal::term::TermMode;
use gpui::Keystroke;

pub fn encode(ks: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    if m.platform {
        // Line editing the way macOS text fields do it
        return match ks.key.as_str() {
            "left" => Some(vec![0x01]),
            "right" => Some(vec![0x05]),
            "backspace" => Some(vec![0x15]),
            _ => None,
        };
    }

    // xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4)
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    let cursor = |c: char| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if modifier > 1 { format!("\x1b[{n};{modifier}~") } else { format!("\x1b[{n}~") }.into_bytes()
    };
    let ss3 = |c: char| -> Vec<u8> {
        if modifier > 1 { format!("\x1b[1;{modifier}{c}") } else { format!("\x1bO{c}") }.into_bytes()
    };

    let bytes = match ks.key.as_str() {
        // Shift/Option+Enter insert a newline in Claude Code
        "enter" if m.shift || m.alt => b"\x1b\r".to_vec(),
        "enter" => vec![b'\r'],
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => vec![b'\t'],
        "escape" => vec![0x1b],
        "backspace" if m.alt => vec![0x1b, 0x7f],
        "backspace" if m.control => vec![0x08],
        "backspace" => vec![0x7f],
        // Word motion, as Terminal.app sends it
        "left" if m.alt && !m.shift && !m.control => b"\x1bb".to_vec(),
        "right" if m.alt && !m.shift && !m.control => b"\x1bf".to_vec(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => ss3('P'),
        "f2" => ss3('Q'),
        "f3" => ss3('R'),
        "f4" => ss3('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        key if m.control => {
            let code = control_code(key)?;
            if m.alt { vec![0x1b, code] } else { vec![code] }
        }
        _ => return None,
    };
    Some(bytes)
}

fn control_code(key: &str) -> Option<u8> {
    if key == "space" {
        return Some(0);
    }
    let mut chars = key.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    let c = hangul::qwerty_key(c).unwrap_or(c).to_ascii_lowercase();
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        _ => None,
    }
}

/// Text from the clipboard, as the running program expects it.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = hangul::compose(text).replace("\r\n", "\n");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // ESC could forge the end marker and turn pasted text into keystrokes
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: &'static str) -> Option<Vec<u8>> {
        encode(&Keystroke::parse(key).unwrap(), TermMode::NONE)
    }

    #[test]
    fn printable_keys_are_left_to_the_input_method() {
        for key in ["a", "shift-a", "space", "1", "alt-s"] {
            assert_eq!(enc(key), None, "{key}");
        }
    }

    #[test]
    fn control_keys_work_with_hangul_input_source() {
        assert_eq!(enc("ctrl-c"), Some(vec![3]));
        assert_eq!(enc("ctrl-ㅊ"), Some(vec![3]));
        assert_eq!(enc("ctrl-ㅇ"), Some(vec![4]));
        assert_eq!(enc("ctrl-space"), Some(vec![0]));
    }

    #[test]
    fn special_keys() {
        assert_eq!(enc("enter"), Some(b"\r".to_vec()));
        assert_eq!(enc("shift-enter"), Some(b"\x1b\r".to_vec()));
        assert_eq!(enc("backspace"), Some(vec![0x7f]));
        assert_eq!(enc("shift-tab"), Some(b"\x1b[Z".to_vec()));
        assert_eq!(enc("up"), Some(b"\x1b[A".to_vec()));
        assert_eq!(enc("ctrl-right"), Some(b"\x1b[1;5C".to_vec()));
        assert_eq!(
            encode(&Keystroke::parse("up").unwrap(), TermMode::APP_CURSOR),
            Some(b"\x1bOA".to_vec())
        );
    }

    #[test]
    fn paste_composes_and_cannot_break_out_of_brackets() {
        assert_eq!(paste("\u{1112}\u{1161}\u{11ab}\n", TermMode::NONE), "한\r".as_bytes());
        assert_eq!(
            paste("a\x1b[201~b", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[201~b\x1b[201~"
        );
    }
}
