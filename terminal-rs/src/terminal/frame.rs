//! Turns the terminal grid into positioned text runs, independent of the UI.

use crate::hangul;
use crate::palette;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor, Rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// Text starting at a grid column. A run is either several one-column ASCII
/// characters, or a single other cluster that owns `width` columns. Hangul is
/// never merged into a longer run: its glyphs are not exactly two Latin cells
/// wide, so shaping a whole line would let every later column drift.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub text: String,
    pub ascii: bool,
    pub style: TextStyle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub color: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub shape: CursorShape,
}

#[derive(Default)]
pub struct Frame {
    pub cols: usize,
    pub rows: usize,
    pub fills: Vec<Fill>,
    pub selection: Vec<(usize, usize, usize)>, // row, col, width
    pub runs: Vec<Run>,
    pub cursor: Option<Cursor>,
    /// Where composed text goes, even when the program hides the cursor.
    pub caret: (usize, usize),
}

impl Frame {
    pub fn new<T: EventListener>(term: &Term<T>) -> Self {
        let content = term.renderable_content();
        let mut frame = Frame { cols: term.columns(), rows: term.screen_lines(), ..Default::default() };
        let offset = content.display_offset;

        for cell in content.display_iter {
            let Some(Point { line: row, column }) = point_to_viewport(offset, cell.point) else { continue };
            let col = column.0;
            let flags = cell.flags;
            let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };

            let bold = flags.contains(Flags::BOLD);
            let mut fg = palette::resolve(cell.fg, content.colors, bold);
            let mut bg = palette::resolve(cell.bg, content.colors, false);
            if flags.contains(Flags::DIM) {
                fg = palette::dim(fg);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let default_bg =
                content.colors[NamedColor::Background].unwrap_or_else(|| palette::rgb(palette::theme().background));
            if bg != default_bg {
                match frame.fills.last_mut() {
                    Some(f) if f.row == row && f.col + f.width == col && f.color == bg => f.width += 1,
                    _ => frame.fills.push(Fill { row, col, width: 1, color: bg }),
                }
            }

            // A wide character is selected as a whole, whichever half was hit
            if let Some(range) = content.selection {
                let mut hit = range.contains(cell.point);
                if width == 2 {
                    let mut next = cell.point;
                    next.column += 1;
                    hit |= range.contains(next);
                } else if flags.contains(Flags::WIDE_CHAR_SPACER) {
                    let mut prev = cell.point;
                    prev.column -= 1;
                    hit |= range.contains(prev);
                }
                if hit {
                    match frame.selection.last_mut() {
                        Some((r, c, w)) if *r == row && *c + *w == col => *w += 1,
                        _ => frame.selection.push((row, col, 1)),
                    }
                }
            }

            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
                continue;
            }
            let style = TextStyle {
                color: fg,
                bold,
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: flags.contains(Flags::STRIKEOUT),
            };
            let blank = cell.c == ' ' || cell.c == '\t' || cell.c == '\0';
            if blank && cell.zerowidth().is_none() && !style.underline && !style.strikeout {
                continue;
            }
            let ascii = cell.zerowidth().is_none() && (cell.c.is_ascii_graphic() || blank);
            if ascii
                && let Some(last) = frame.runs.last_mut()
                && last.ascii
                && last.row == row
                && last.col + last.width == col
                && last.style == style
            {
                last.text.push(if blank { ' ' } else { cell.c });
                last.width += 1;
                continue;
            }
            let text = if blank { " ".into() } else { hangul::cluster(cell.c, cell.zerowidth()) };
            frame.runs.push(Run { row, col, width, text, ascii, style });
        }

        let point = content.cursor.point;
        if let Some(p) = point_to_viewport(offset, point).filter(|p| p.line < frame.rows) {
            frame.caret = (p.line, p.column.0);
            if content.cursor.shape != CursorShape::Hidden && content.mode.contains(TermMode::SHOW_CURSOR) {
                let wide = term.grid()[point].flags.contains(Flags::WIDE_CHAR);
                frame.cursor = Some(Cursor {
                    row: p.line,
                    col: p.column.0,
                    width: if wide { 2 } else { 1 },
                    shape: content.cursor.shape,
                });
            }
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::session::{GridSize, Session};
    use unicode_normalization::UnicodeNormalization;

    fn frame(cols: usize, bytes: &str) -> Frame {
        let (session, _rx, _) = Session::capture(GridSize { cols, rows: 5 });
        session.feed(bytes.as_bytes());
        let term = session.term.lock();
        Frame::new(&*term)
    }

    fn placed(f: &Frame) -> Vec<(usize, usize, usize, &str)> {
        f.runs.iter().map(|r| (r.row, r.col, r.width, r.text.as_str())).collect()
    }

    #[test]
    fn every_syllable_owns_its_two_columns() {
        let f = frame(20, "ab한글cd");
        assert_eq!(placed(&f), [(0, 0, 2, "ab"), (0, 2, 2, "한"), (0, 4, 2, "글"), (0, 6, 2, "cd")]);
        assert_eq!(f.caret, (0, 8));
    }

    #[test]
    fn decomposed_file_names_render_composed() {
        let nfd: String = "각.txt".nfd().collect();
        let f = frame(20, &nfd);
        assert_eq!(placed(&f), [(0, 0, 2, "각"), (0, 2, 4, ".txt")]);
    }

    #[test]
    fn syllable_that_does_not_fit_wraps_whole() {
        let f = frame(5, "abcd한");
        assert_eq!(placed(&f), [(0, 0, 4, "abcd"), (1, 0, 2, "한")]);
    }

    #[test]
    fn overwriting_half_a_syllable_leaves_no_ghost() {
        let f = frame(10, "한글\x1b[1;2Hx");
        assert_eq!(placed(&f), [(0, 1, 1, "x"), (0, 2, 2, "글")]);
    }

    #[test]
    fn cursor_covers_the_whole_syllable() {
        let f = frame(10, "한글\x1b[1;4H");
        let c = f.cursor.unwrap();
        assert_eq!((c.row, c.col, c.width), (0, 2, 2));
    }

    #[test]
    fn hidden_cursor_still_reports_the_caret() {
        let f = frame(10, "한\x1b[?25l");
        assert!(f.cursor.is_none());
        assert_eq!(f.caret, (0, 2));
    }
}
