//! Links under the mouse: those a program declares (OSC 8), and addresses
//! that just appear in the text.

use crate::terminal::search::{LogicalLine, Match, logical_line, logical_start};
use crate::terminal::transcript::TAG;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Direction, Point};
use alacritty_terminal::term::Term;

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub url: String,
    pub cells: Match,
}

const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// Only addresses for the browser and for mail. A program could otherwise
/// have a click start an app or open any file.
fn is_allowed(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    SCHEMES.iter().any(|s| lower.starts_with(s) && lower.len() > s.len()) && !url.chars().any(char::is_control)
}

pub fn at<T>(term: &Term<T>, point: Point) -> Option<Link> {
    // Our own marks are not links
    if let Some(link) = term.grid()[point].hyperlink().filter(|link| link.uri() != TAG) {
        let same = |p: Point| term.grid()[p].hyperlink().as_ref() == Some(&link);
        let (first, last) = (Point::new(term.topmost_line(), 0.into()), Point::new(term.bottommost_line(), term.last_column()));
        let extend = |direction, end| {
            let mut at = point;
            while at != end {
                let next = match direction {
                    Direction::Left => at.sub(term, alacritty_terminal::index::Boundary::None, 1),
                    Direction::Right => at.add(term, alacritty_terminal::index::Boundary::None, 1),
                };
                if !same(next) {
                    break;
                }
                at = next;
            }
            at
        };
        let cells = Match { start: extend(Direction::Left, first), end: extend(Direction::Right, last) };
        return is_allowed(link.uri()).then(|| Link { url: link.uri().to_string(), cells });
    }
    let mut line = LogicalLine::default();
    logical_line(term, logical_start(term, point.line), false, &mut line);
    find(&line.text).into_iter().find_map(|range| {
        let cells = line.cells(range.clone());
        let url = line.text[range].to_string();
        (cells.start <= point && point <= cells.end && is_allowed(&url)).then_some(Link { url, cells })
    })
}

fn is_hangul(c: char) -> bool {
    matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ')
}

/// Korean attaches these directly to the address before them.
const PARTICLES: [&str; 30] = [
    "에서", "에서는", "에", "에는", "에도", "으로", "로", "를", "을", "은", "는", "이", "가", "와", "과", //
    "의", "도", "만", "까지", "부터", "이나", "나", "이고", "입니다", "입니다만", "이며", "처럼", "보다", "에게", "라고",
];

/// Those that Korean words hardly ever end with, unlike "을" in "마을".
const CLEAR_PARTICLES: [&str; 13] =
    ["에서는", "에서", "에는", "에도", "에게", "에", "으로", "까지", "부터", "입니다", "이라고", "처럼", "를"];

/// Byte ranges of the addresses in a line.
fn find(text: &str) -> Vec<std::ops::Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(start) = SCHEMES.iter().filter_map(|s| lower[from..].find(s)).min().map(|i| i + from) {
        let end = start + length(&text[start..]);
        // Inside a longer word it is something else, like "xhttp://"
        if !text[..start].ends_with(|c: char| c.is_ascii_alphanumeric()) {
            found.push(start..end);
        }
        from = end.max(start + 1);
        while !text.is_char_boundary(from) {
            from += 1;
        }
    }
    found
}

fn length(text: &str) -> usize {
    let mut end = 0;
    let mut previous = ' ';
    for (i, c) in text.char_indices() {
        let fits = if c.is_ascii() {
            c.is_ascii_graphic() && !"<>\"`{}|\\^".contains(c)
        } else if is_hangul(c) {
            // "wiki/한글" is one address, "example.com에서" is not
            is_hangul(previous) || "/=_-%?&#+.".contains(previous) && !starts_with_particle(&text[i..])
        } else {
            c.is_alphanumeric()
        };
        if !fits {
            break;
        }
        end = i + c.len_utf8();
        previous = c;
    }
    // Punctuation at the end belongs to the sentence, and so does a closing
    // bracket unless it was opened in the address
    loop {
        let url = &text[..end];
        let Some(last) = url.chars().next_back() else { return end };
        let open = |a: char, b: char| url.matches(a).count() >= url.matches(b).count();
        let keep = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => false,
            ')' => open('(', ')'),
            ']' => open('[', ']'),
            _ => true,
        };
        if !keep {
            end -= last.len_utf8();
            continue;
        }
        // "wiki/한글에서" is about "wiki/한글"
        let particle = CLEAR_PARTICLES.iter().find(|p| url.ends_with(**p)).map_or(0, |p| p.len());
        return if url[..end - particle].ends_with(is_hangul) { end - particle } else { end };
    }
}

fn starts_with_particle(text: &str) -> bool {
    let word: String = text.chars().take_while(|c| is_hangul(*c)).collect();
    PARTICLES.contains(&word.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::session::{GridSize, Session};
    use alacritty_terminal::index::{Column, Line};

    fn urls(text: &str) -> Vec<&str> {
        find(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn korean_particles_are_not_part_of_the_address() {
        assert_eq!(urls("https://example.com에서 확인"), ["https://example.com"]);
        assert_eq!(urls("https://example.com/docs/index.html을 보세요"), ["https://example.com/docs/index.html"]);
        assert_eq!(urls("https://example.com/에서 받으세요"), ["https://example.com/"]);
        assert_eq!(urls("https://ko.wikipedia.org/wiki/한글 문서"), ["https://ko.wikipedia.org/wiki/한글"]);
        assert_eq!(urls("https://a.kr/wiki/한글에서 https://a.kr/wiki/한글를, https://a.kr/마을"), ["https://a.kr/wiki/한글", "https://a.kr/wiki/한글", "https://a.kr/마을"]);
        assert_eq!(urls("https://a.kr/?q=검색어&p=1, 그리고"), ["https://a.kr/?q=검색어&p=1"]);
    }

    #[test]
    fn punctuation_around_the_address_is_left_out() {
        assert_eq!(urls("(https://a.com/x), https://b.com/y."), ["https://a.com/x", "https://b.com/y"]);
        assert_eq!(urls("[문서](https://a.com/x_(y))"), ["https://a.com/x_(y)"]);
        assert_eq!(urls("│https://a.com│ \"HTTPS://B.com/\""), ["https://a.com", "HTTPS://B.com/"]);
        assert_eq!(urls("「https://a.com/b」。 mailto:a@b.kr로"), ["https://a.com/b", "mailto:a@b.kr"]);
        assert_eq!(urls("no://link http: https xhttp://a.com"), [""; 0]);
    }

    type Cell = (i32, usize);

    fn link(cols: usize, output: &str, line: i32, col: usize) -> Option<(String, Cell, Cell)> {
        let (session, _events, _) = Session::capture(GridSize { cols, rows: 6 });
        session.feed(output.as_bytes());
        let term = session.term.lock();
        let link = at(&term, Point::new(Line(line), Column(col)))?;
        let cell = |p: Point| (p.line.0, p.column.0);
        Some((link.url, cell(link.cells.start), cell(link.cells.end)))
    }

    #[test]
    fn found_only_under_the_mouse_and_over_wrapped_lines() {
        let text = "한글 https://a.com/b 끝";
        assert_eq!(link(40, text, 0, 5), Some(("https://a.com/b".into(), (0, 5), (0, 19))));
        assert_eq!(link(40, text, 0, 4), None);
        assert_eq!(link(40, text, 0, 20), None);
        assert_eq!(link(12, text, 1, 3), Some(("https://a.com/b".into(), (0, 5), (1, 7))));
    }

    #[test]
    fn declared_links_open_in_the_browser_only() {
        let declared = |url: &str| format!("ab \x1b]8;;{url}\x1b\\문서 링크\x1b]8;;\x1b\\ cd");
        assert_eq!(link(40, &declared("https://a.com"), 0, 6), Some(("https://a.com".into(), (0, 3), (0, 11))));
        assert_eq!(link(40, &declared("https://a.com"), 0, 13), None);
        for url in ["file:///Applications/Calculator.app", "x-apple.systempreferences:", "https://"] {
            assert_eq!(link(40, &declared(url), 0, 6), None, "{url}");
        }
    }
}
