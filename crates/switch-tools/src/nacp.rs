// SPDX-License-Identifier: ISC

//! `control.nacp`, the description of an application.

use crate::{put_u32, put_u64};

const SIZE: usize = 0x4000;
const LANGUAGES: usize = 12;
const LANGUAGE_SIZE: usize = 0x300;
const AUTHOR: usize = 0x200;

/// Copies as much of `text` as fits before the final zero of a field of `size` bytes.
fn put_text(out: &mut [u8], offset: usize, size: usize, text: &[u8]) {
    let length = text.len().min(size - 1);
    out[offset..offset + length].copy_from_slice(&text[..length]);
}

/// The file that `nacptool --create` writes. A title id of zero means none.
pub fn create(name: &[u8], author: &[u8], version: &[u8], title_id: u64) -> Vec<u8> {
    let mut nacp = vec![0; SIZE];
    for language in 0..LANGUAGES {
        let entry = language * LANGUAGE_SIZE;
        put_text(&mut nacp, entry, AUTHOR, name);
        put_text(&mut nacp, entry + AUTHOR, LANGUAGE_SIZE - AUTHOR, author);
    }
    put_text(&mut nacp, 0x3060, 0x10, version);
    if title_id != 0 {
        put_u64(&mut nacp, 0x3038, title_id);
        put_u64(&mut nacp, 0x3070, title_id.wrapping_add(0x1000));
        put_u64(&mut nacp, 0x3078, title_id);
        put_u64(&mut nacp, 0x30B0, title_id);
    }
    put_u32(&mut nacp, 0x3024, 0x100);
    put_u32(&mut nacp, 0x302C, 0xBFF);
    put_u32(&mut nacp, 0x3034, 0x10000);
    nacp[0x3040..0x3060].copy_from_slice(&[
        0x0C, 0xFF, 0xFF, 0x0A, 0xFF, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0D, 0x0D, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF,
    ]);
    put_u32(&mut nacp, 0x3080, 0x3E0_0000);
    put_u32(&mut nacp, 0x3088, 0x18_0000);
    put_u32(&mut nacp, 0x30F0, 0x102);
    nacp
}

/// Reads a title id like `sscanf` with `%016llx` does, `None` if there is no number.
pub fn parse_title_id(text: &[u8]) -> Option<u64> {
    let start = text
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'..=b'\r'))?;
    let mut field = &text[start..text.len().min(start + 16)];
    let negative = field.first() == Some(&b'-');
    if matches!(field.first(), Some(b'+' | b'-')) {
        field = &field[1..];
    }
    if let [b'0', b'x' | b'X', rest @ ..] = field {
        field = rest;
        if !field.first().is_some_and(u8::is_ascii_hexdigit) {
            return Some(0);
        }
    }
    let mut digits = field
        .iter()
        .map_while(|&byte| char::from(byte).to_digit(16))
        .peekable();
    digits.peek()?;
    let value = digits.fold(0u64, |value, digit| value << 4 | u64::from(digit));
    Some(if negative {
        value.wrapping_neg()
    } else {
        value
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_ids_parse_like_scanf() {
        let parse = |text: &str| parse_title_id(text.as_bytes());
        assert_eq!(parse("0100000000001000"), Some(0x0100_0000_0000_1000));
        assert_eq!(parse("0x0100000000001000"), Some(0x0001_0000_0000_0010));
        assert_eq!(parse(" 12zz"), Some(0x12));
        assert_eq!(parse("-1"), Some(u64::MAX));
        assert_eq!(parse("zz"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn fields_are_cut_before_their_final_zero() {
        let nacp = create(&[b'n'; 0x300], &[b'a'; 0x200], &[b'v'; 0x20], 1);
        assert_eq!(nacp.len(), SIZE);
        assert_eq!(nacp[0x1FE..0x201], [b'n', 0, b'a']);
        assert_eq!(nacp[0x2FE..0x301], [b'a', 0, b'n']);
        assert_eq!(nacp[0x306E..0x3072], [b'v', 0, 1, 0x10]);
    }
}
