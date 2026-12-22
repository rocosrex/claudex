//! Hangul-specific text rules, kept free of UI and PTY types.

use std::borrow::Cow;
use unicode_normalization::{UnicodeNormalization, is_nfc};
use unicode_width::UnicodeWidthChar;

/// Compose decomposed text. macOS hands out file names as NFD, where "한" is
/// three code points; showing or copying those raw gives "ㅎㅏㄴ" in most apps.
pub fn compose(text: &str) -> Cow<'_, str> {
    if is_nfc(text) { Cow::Borrowed(text) } else { Cow::Owned(text.nfc().collect()) }
}

/// One terminal cell's base character plus the zero-width characters stacked
/// on it (vowel and final jamo, combining accents, variation selectors).
pub fn cluster(base: char, zerowidth: Option<&[char]>) -> String {
    match zerowidth {
        None | Some([]) => base.to_string(),
        Some(rest) => std::iter::once(base).chain(rest.iter().copied()).nfc().collect(),
    }
}

/// Split text into (cluster, column width) the way the terminal grid does.
pub fn cells(text: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for c in compose(text).chars() {
        match c.width() {
            None => {}
            Some(0) => {
                if let Some(last) = out.last_mut() {
                    last.0.push(c);
                }
            }
            Some(w) => out.push((c.to_string(), w)),
        }
    }
    out
}

pub fn columns(text: &str) -> usize {
    cells(text).iter().map(|(_, w)| w).sum()
}

/// The QWERTY key under a Hangul letter on the standard 2-set layout, so that
/// Ctrl+C still works when it arrives as Ctrl+ㅊ.
pub fn qwerty_key(jamo: char) -> Option<char> {
    const HANGUL: &str = "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡ";
    const QWERTY: &str = "qwertyuiopasdfghjklzxcvbnm";
    let base = match jamo {
        'ㅃ' => 'ㅂ',
        'ㅉ' => 'ㅈ',
        'ㄸ' => 'ㄷ',
        'ㄲ' => 'ㄱ',
        'ㅆ' => 'ㅅ',
        'ㅒ' => 'ㅐ',
        'ㅖ' => 'ㅔ',
        other => other,
    };
    let index = HANGUL.chars().position(|c| c == base)?;
    QWERTY.chars().nth(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_decomposed_hangul() {
        let nfd: String = "한글 각".nfd().collect();
        assert_ne!(nfd, "한글 각");
        assert_eq!(compose(&nfd), "한글 각");
        assert_eq!(cluster('\u{1112}', Some(&['\u{1161}', '\u{11ab}'])), "한");
    }

    #[test]
    fn hangul_takes_two_columns() {
        assert_eq!(columns("한글"), 4);
        assert_eq!(columns("a한b"), 4);
        assert_eq!(columns("ㅋㅋ"), 4);
        assert_eq!(columns(&"각".nfd().collect::<String>()), 2);
    }

    #[test]
    fn maps_jamo_to_qwerty_keys() {
        assert_eq!(qwerty_key('ㅊ'), Some('c'));
        assert_eq!(qwerty_key('ㅈ'), Some('w'));
        assert_eq!(qwerty_key('ㅉ'), Some('w'));
        assert_eq!(qwerty_key('ㅡ'), Some('m'));
        assert_eq!(qwerty_key('a'), None);
    }
}
