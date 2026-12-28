//! Mouse reports for programs that ask for them (SGR and legacy encodings).

use alacritty_terminal::term::TermMode;
use gpui::Modifiers;

pub const LEFT: u8 = 0;
pub const MIDDLE: u8 = 1;
pub const RIGHT: u8 = 2;
pub const NONE: u8 = 3;
pub const MOTION: u8 = 32;
pub const WHEEL_UP: u8 = 64;
pub const WHEEL_DOWN: u8 = 65;

/// `col` and `row` are zero-based viewport cells.
pub fn report(button: u8, col: usize, row: usize, release: bool, mods: &Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let code = button + 4 * mods.shift as u8 + 8 * mods.alt as u8 + 16 * mods.control as u8;
    let (col, row) = (col + 1, row + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{col};{row}{end}").into_bytes());
    }
    if col > 223 || row > 223 {
        return None;
    }
    let code = if release { code - button + NONE } else { code };
    Some(vec![0x1b, b'[', b'M', 32 + code, 32 + col as u8, 32 + row as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reports() {
        let none = Modifiers::default();
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(report(LEFT, 0, 4, false, &none, TermMode::NONE), None);
        assert_eq!(report(LEFT, 0, 4, false, &none, sgr), Some(b"\x1b[<0;1;5M".to_vec()));
        assert_eq!(report(LEFT, 0, 4, true, &none, sgr), Some(b"\x1b[<0;1;5m".to_vec()));
        assert_eq!(
            report(LEFT, 0, 0, true, &none, TermMode::MOUSE_REPORT_CLICK),
            Some(vec![0x1b, b'[', b'M', 35, 33, 33])
        );
    }
}
