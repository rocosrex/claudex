//! Claude Code draws full screen and keeps the conversation to itself, so the
//! terminal has no history to search. Its transcript view (Ctrl+O) can write
//! the conversation to the terminal's own history (`[`), and Esc goes back.
//!
//! Keys are only sent while the screen shows that they will be understood:
//! anywhere else, `[` would be typed into the prompt and Esc would interrupt.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Hyperlink;

pub const PROGRAM: &str = "claude";
pub const TOGGLE: &[u8] = b"\x0f";
pub const EXPORT: &[u8] = b"[";
pub const LEAVE: &[u8] = b"\x1b";

const FOOTER: &str = "Showing detailed transcript";
const FOOTER_ROWS: usize = 4;
/// Marks lines that belong to an earlier export
pub const TAG: &str = "claudex:searched";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Closed,
    Opening,
    Open,
    Leaving,
}

/// The transcript view is showing: its footer is at the end of the screen.
pub fn is_showing<T>(term: &Term<T>) -> bool {
    let row = |line: i32| -> String {
        let row = &term.grid()[Line(line)];
        (0..term.columns()).map(|col| row[Column(col)].c).collect()
    };
    (0..term.screen_lines() as i32)
        .rev()
        .map(row)
        .skip_while(|text| text.trim().is_empty())
        .take(FOOTER_ROWS)
        .any(|text| text.contains(FOOTER))
}

/// Remember that everything up to here has been searched. The next export
/// repeats the whole conversation, and each match should be found only once.
pub fn tag<T>(term: &mut Term<T>) {
    let link = Hyperlink::new(Some(TAG), TAG.to_string());
    for line in 0..term.screen_lines() as i32 {
        term.grid_mut()[Line(line)][Column(0)].set_hyperlink(Some(link.clone()));
    }
}

/// First line after earlier exports.
pub fn start<T>(term: &Term<T>) -> Line {
    let (top, mut line) = (term.topmost_line(), term.bottommost_line());
    while line >= top {
        if term.grid()[line][Column(0)].hyperlink().is_some_and(|link| link.uri() == TAG) {
            return line + 1i32;
        }
        line -= 1i32;
    }
    top
}
