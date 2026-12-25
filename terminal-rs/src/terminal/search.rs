//! Finding text in the terminal grid.
//!
//! Works on composed text, so a query typed as "한글" also finds decomposed
//! file names, and matches may continue over a wrapped line.

use crate::hangul;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// First and last cell, both included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    pub start: Point,
    pub end: Point,
}

fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][term.last_column()].flags.contains(Flags::WRAPLINE)
}

/// A line as the program wrote it, however many rows it takes.
#[derive(Default)]
pub struct LogicalLine {
    pub text: String,
    /// Where each cell's text starts, and the cell with its width
    cells: Vec<(usize, Point, usize)>,
}

impl LogicalLine {
    /// The cells that show these bytes of `text`; the range is not empty.
    pub fn cells(&self, bytes: std::ops::Range<usize>) -> Match {
        let cell_at = |byte: usize| self.cells[self.cells.partition_point(|c| c.0 <= byte) - 1];
        let (_, start, _) = cell_at(bytes.start);
        let (_, mut end, width) = cell_at(bytes.end - 1);
        end.column += width - 1;
        Match { start, end }
    }
}

pub fn logical_start<T>(term: &Term<T>, mut line: Line) -> Line {
    while line > term.topmost_line() && wraps(term, line - 1i32) {
        line -= 1i32;
    }
    line
}

/// Reads the composed text from this row on into `into`, whose memory is
/// reused, and returns the row after it.
pub fn logical_line<T>(term: &Term<T>, mut line: Line, lowercase: bool, into: &mut LogicalLine) -> Line {
    let LogicalLine { text, cells } = into;
    text.clear();
    cells.clear();
    loop {
        let row = &term.grid()[line];
        for col in 0..term.columns() {
            let cell = &row[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            cells.push((text.len(), Point::new(line, Column(col)), width));
            match cell.zerowidth() {
                None if cell.c == '\t' || cell.c == '\0' => text.push(' '),
                None if !lowercase => text.push(cell.c),
                None if cell.c.is_ascii() => text.push(cell.c.to_ascii_lowercase()),
                None => text.extend(cell.c.to_lowercase()),
                some if lowercase => text.push_str(&hangul::cluster(cell.c, some).to_lowercase()),
                some => text.push_str(&hangul::cluster(cell.c, some)),
            }
        }
        let more = wraps(term, line) && line < term.bottommost_line();
        line += 1i32;
        if !more {
            return line;
        }
    }
}

/// Matches in reading order, ignoring case. Lines are completed to whole
/// wrapped lines, so a match may reach outside `first..=last`.
pub fn find<T>(term: &Term<T>, query: &str, first: Line, last: Line) -> Vec<Match> {
    let query = hangul::compose(query).to_lowercase();
    let mut found = Vec::new();
    if query.is_empty() {
        return found;
    }
    let last = last.min(term.bottommost_line());
    let mut next = logical_start(term, first.max(term.topmost_line()));
    let mut line = LogicalLine::default();
    while next <= last {
        next = logical_line(term, next, true, &mut line);
        found.extend(line.text.match_indices(&query).map(|(at, _)| line.cells(at..at + query.len())));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::session::{GridSize, Session};
    use unicode_normalization::UnicodeNormalization;

    /// Matches as (line, first column, last line, last column).
    fn search(cols: usize, output: &str, query: &str) -> Vec<(i32, usize, i32, usize)> {
        let (session, _events, _) = Session::capture(GridSize { cols, rows: 4 });
        session.feed(output.as_bytes());
        let term = session.term.lock();
        find(&term, query, term.topmost_line(), term.bottommost_line())
            .iter()
            .map(|m| (m.start.line.0, m.start.column.0, m.end.line.0, m.end.column.0))
            .collect()
    }

    #[test]
    fn hangul_matches_cover_both_columns() {
        assert_eq!(search(20, "ab 한글 한글", "한글"), [(0, 3, 0, 6), (0, 8, 0, 11)]);
        assert_eq!(search(20, "가나다", "나"), [(0, 2, 0, 3)]);
        // An unfinished syllable is not part of a finished one
        assert_eq!(search(20, "한글", "하"), []);
    }

    #[test]
    fn composed_and_decomposed_text_are_the_same() {
        let nfd: String = "회의록.txt".nfd().collect();
        assert_eq!(search(20, &nfd, "의록"), [(0, 2, 0, 5)]);
        assert_eq!(search(20, "회의록.txt", &nfd), [(0, 0, 0, 9)]);
    }

    #[test]
    fn case_is_ignored() {
        assert_eq!(search(20, "Error ERROR", "error").len(), 2);
        assert_eq!(search(20, "error", "ERR"), [(0, 0, 0, 2)]);
    }

    #[test]
    fn matches_continue_over_wrapped_lines_only() {
        // 가나 fits; 다 does not fit in the fifth column and wraps
        assert_eq!(search(5, "가나다라", "나다"), [(0, 2, 1, 1)]);
        assert_eq!(search(5, "가나\r\n다라", "나다"), []);
    }

    #[test]
    fn history_is_searched() {
        let output: String = (0..10).map(|i| format!("줄 {i}\r\n")).collect();
        assert_eq!(search(20, &output, "줄 0"), [(-7, 0, -7, 3)]);
        assert_eq!(search(20, &output, "줄").len(), 10);
    }

    /// cargo test --release --lib -- --ignored --nocapture full_history
    #[test]
    #[ignore = "measurement"]
    fn full_history_speed() {
        let (session, _events, _) = Session::capture(GridSize { cols: 120, rows: 40 });
        let output: String = (0..11_000).map(|i| format!("{i} 한글과 English가 섞인 로그 줄입니다. status=ok path=/tmp/파일\r\n")).collect();
        session.feed(output.as_bytes());
        let term = session.term.lock();
        let start = std::time::Instant::now();
        let found = find(&term, "파일", term.topmost_line(), term.bottommost_line()).len();
        println!("{found} matches in {:?}", start.elapsed());
    }
}
