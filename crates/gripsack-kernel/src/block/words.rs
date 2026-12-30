//! Spec: docs/spec/deploy.md
//!
//! The words of a marker line, as ranges of the text's bytes: white space,
//! keys, digits and what may follow them.

use super::*;

/// The byte length of the Unicode `White_Space` character at `i` (which is
/// before `to`), or 0: exactly `char::is_whitespace`, which the marker
/// grammar has always used through `str::trim` and `split_whitespace`.
fn whitespace_at(text: &[u8], i: usize, to: usize) -> usize {
    let lead = text[i];
    if lead == b' ' || (lead >= 9 && lead <= 13) {
        return 1;
    }
    if lead == 0xc2 && i + 1 < to {
        let next = text[i + 1];
        if next == 0x85 || next == 0xa0 {
            return 2;
        }
        return 0;
    }
    if (lead == 0xe1 || lead == 0xe2 || lead == 0xe3) && i + 2 < to {
        let second = text[i + 1];
        let third = text[i + 2];
        let wide = if lead == 0xe1 {
            second == 0x9a && third == 0x80
        } else if lead == 0xe3 {
            second == 0x80 && third == 0x80
        } else if second == 0x80 {
            (third >= 0x80 && third <= 0x8a) || third == 0xa8 || third == 0xa9 || third == 0xaf
        } else {
            second == 0x81 && third == 0x9f
        };
        if wide {
            return 3;
        }
    }
    0
}

/// The next whitespace-separated word in `text[from..to]`, as `(start,
/// end)`; `(to, to)` when there is none.
pub(super) fn next_word(text: &[u8], from: usize, to: usize) -> (usize, usize) {
    let mut i = from;
    while i < to {
        let width = whitespace_at(text, i, to);
        if width == 0 {
            break;
        }
        i += width;
    }
    if i >= to {
        return (to, to);
    }
    let start = i;
    while i < to {
        if whitespace_at(text, i, to) != 0 {
            break;
        }
        i += 1;
    }
    (start, i)
}

/// `str::trim` as a range: the first to the last non-whitespace byte.
pub(super) fn trimmed(text: &[u8], from: usize, to: usize) -> (usize, usize) {
    let mut i = from;
    let mut start = to;
    let mut end = to;
    let mut seen = false;
    while i < to {
        let width = whitespace_at(text, i, to);
        if width != 0 {
            i += width;
        } else {
            if !seen {
                start = i;
                seen = true;
            }
            i += 1;
            end = i;
        }
    }
    (start, end)
}

/// Whether `text[at..]` starts with `key` (`at + key.len() <= text.len()`).
pub(super) fn matches_at(text: &[u8], at: usize, key: &[u8]) -> bool {
    let mut j = 0;
    while j < key.len() {
        if text[at + j] != key[j] {
            return false;
        }
        j += 1;
    }
    true
}

/// `str::find`: the first position in `text[from..to]` where `key` starts.
pub(super) fn find(text: &[u8], from: usize, to: usize, key: &[u8]) -> Option<usize> {
    if to < from || to - from < key.len() {
        return None;
    }
    let last = to - key.len();
    let mut i = from;
    while i <= last {
        if matches_at(text, i, key) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Whether `text[start..end]` is exactly three `byte`s.
pub(super) fn is_triple(text: &[u8], start: usize, end: usize, byte: u8) -> bool {
    end - start == 3 && text[start] == byte && text[start + 1] == byte && text[start + 2] == byte
}

pub(super) fn push_triple(out: &mut Vec<u8>, byte: u8) {
    out.push(byte);
    out.push(byte);
    out.push(byte);
}

/// Whether `text[start..end]` is exactly `word`.
fn is_word(text: &[u8], start: usize, end: usize, word: &[u8]) -> bool {
    end - start == word.len() && matches_at(text, start, word)
}

/// Whether two ranges of `text` hold the same bytes.
pub(super) fn same_range(text: &[u8], a: usize, a_end: usize, b: usize, b_end: usize) -> bool {
    if a_end - a != b_end - b {
        return false;
    }
    let mut j = 0;
    while j < a_end - a {
        if text[a + j] != text[b + j] {
            return false;
        }
        j += 1;
    }
    true
}

/// At most one word in `text[from..to]`.
pub(super) fn at_most_one_word(text: &[u8], from: usize, to: usize) -> bool {
    let (_, end) = next_word(text, from, to);
    let (start, _) = next_word(text, end, to);
    start == to
}

fn hex_digit(byte: u8) -> bool {
    (byte >= b'0' && byte <= b'9')
        || (byte >= b'a' && byte <= b'f')
        || (byte >= b'A' && byte <= b'F')
}

/// `sha=` followed by exactly 16 hex digits; the digits' offset.
pub(super) fn sha_word(text: &[u8], start: usize, end: usize) -> Option<usize> {
    if end - start != SHA_KEY.len() + MARK_DIGITS || !matches_at(text, start, &SHA_KEY) {
        return None;
    }
    let mut i = start + SHA_KEY.len();
    while i < end {
        if !hex_digit(text[i]) {
            return None;
        }
        i += 1;
    }
    Some(start + SHA_KEY.len())
}

/// A leading-zero octal mode no larger than `0o7777` (the grammar has always
/// been `u32::from_str_radix(value, 8)` of a value starting with `0`).
pub(super) fn octal_mode(text: &[u8], start: usize, end: usize) -> Option<u32> {
    if start >= end || text[start] != b'0' {
        return None;
    }
    let mut value: u32 = 0;
    let mut i = start;
    while i < end {
        let digit = text[i];
        if digit < b'0' || digit > b'7' {
            return None;
        }
        value = value * 8 + (digit - b'0') as u32;
        if value > MODE_MAX {
            return None;
        }
        i += 1;
    }
    Some(value)
}

/// Nothing after the closing delimiter but, optionally, an HTML `-->`.
pub(super) fn valid_tail(text: &[u8], from: usize, to: usize) -> bool {
    let (start, end) = next_word(text, from, to);
    if start == to {
        return true;
    }
    if !is_word(text, start, end, &HTML_END) {
        return false;
    }
    let (rest, _) = next_word(text, end, to);
    rest == to
}
