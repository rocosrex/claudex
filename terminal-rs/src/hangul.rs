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

/// Lower case, with Hangul taken apart into the letters as typed, so that text
/// still being composed is a part of the finished text: "한ㄱ" of "한글".
pub fn letters(text: &str) -> String {
    const FIRST: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
    const LAST: [&str; 27] = [
        "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ", "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", //
        "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
    ];
    // These vowels are typed as two, the first of which is shown meanwhile
    const VOWELS: [&str; 21] = [
        "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ", "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ",
    ];
    let mut out = String::new();
    for c in text.to_lowercase().nfd() {
        match c {
            '\u{1100}'..='\u{1112}' => out.extend(FIRST.chars().nth(c as usize - 0x1100)),
            '\u{1161}'..='\u{1175}' => out.push_str(VOWELS[c as usize - 0x1161]),
            '\u{11a8}'..='\u{11c2}' => out.push_str(LAST[c as usize - 0x11a8]),
            other => out.push(other),
        }
    }
    out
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

/// Also finds "한글" while it is still "한ㄱ".
pub fn contains(text: &str, typed: &str) -> bool {
    letters(text).contains(&letters(typed.trim()))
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
