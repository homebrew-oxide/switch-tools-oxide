// SPDX-License-Identifier: MIT
// Copyright (c) 2009-2017 Dave Gamble and cJSON contributors

//! The reading half of cJSON.
//!
//! Descriptors that the C tools accept have to be accepted here with the same
//! meaning, so this keeps what differs from strict JSON: anything may follow the
//! value, every byte up to a space counts as white space, strings may hold control
//! characters, and the text ends at the first zero byte.

#![forbid(unsafe_code)]

const MAX_DEPTH: usize = 1000;
const MAX_NUMBER: usize = 63;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// The number cut to an integer the way `valueint` is.
    Number(i32),
    String(Vec<u8>),
    Array(Vec<Value>),
    Object(Vec<(Vec<u8>, Value)>),
}

impl Value {
    /// The first member of an object with exactly this name.
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Object(members) => members
                .iter()
                .find(|(key, _)| key == name.as_bytes())
                .map(|(_, value)| value),
            _ => None,
        }
    }
}

/// Parses `text`. The error is the offset where it stopped.
pub fn parse(text: &[u8]) -> Result<Value, usize> {
    let end = text.iter().position(|&byte| byte == 0);
    let text = &text[..end.unwrap_or(text.len())];
    let mut parser = Parser { text, at: 0 };
    if text.starts_with(b"\xEF\xBB\xBF") {
        parser.at = 3;
    }
    parser.skip_space();
    parser.value(0).ok_or(parser.at)
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &[u8] {
        &self.text[self.at..]
    }

    fn skip_space(&mut self) {
        while self.rest().first().is_some_and(|&byte| byte <= b' ') {
            self.at += 1;
        }
    }

    fn take(&mut self, expected: &[u8]) -> bool {
        let found = self.rest().starts_with(expected);
        if found {
            self.at += expected.len();
        }
        found
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if self.take(b"null") {
            return Some(Value::Null);
        }
        if self.take(b"false") {
            return Some(Value::Bool(false));
        }
        if self.take(b"true") {
            return Some(Value::Bool(true));
        }
        match *self.rest().first()? {
            b'"' => self.string().map(Value::String),
            b'-' | b'0'..=b'9' => self.number(),
            b'[' | b'{' if depth >= MAX_DEPTH => None,
            b'[' => self
                .list(b']', |parser| parser.value(depth + 1))
                .map(Value::Array),
            b'{' => self
                .list(b'}', |parser| {
                    let name = parser.string()?;
                    parser.skip_space();
                    if !parser.take(b":") {
                        return None;
                    }
                    parser.skip_space();
                    Some((name, parser.value(depth + 1)?))
                })
                .map(Value::Object),
            _ => None,
        }
    }

    /// The items between the bracket at the cursor and `close`.
    fn list<T>(&mut self, close: u8, item: impl Fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        self.at += 1;
        self.skip_space();
        let mut items = Vec::new();
        if self.take(&[close]) {
            return Some(items);
        }
        loop {
            self.skip_space();
            items.push(item(self)?);
            self.skip_space();
            if !self.take(b",") {
                return self.take(&[close]).then_some(items);
            }
        }
    }

    fn number(&mut self) -> Option<Value> {
        let candidate = self
            .rest()
            .iter()
            .take(MAX_NUMBER)
            .take_while(|byte| matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'e' | b'E' | b'.'))
            .count();
        let length = float_prefix(&self.rest()[..candidate])?;
        let number: f64 = std::str::from_utf8(&self.rest()[..length])
            .ok()?
            .parse()
            .ok()?;
        self.at += length;
        // `as` saturates, like cJSON does by hand.
        Some(Value::Number(number as i32))
    }

    fn string(&mut self) -> Option<Vec<u8>> {
        if !self.take(b"\"") {
            return None;
        }
        let mut length = 0;
        loop {
            match *self.rest().get(length)? {
                b'"' => break,
                b'\\' => length += 2,
                _ => length += 1,
            }
        }
        let mut body = &self.rest()[..length];
        let mut out = Vec::with_capacity(length);
        while let Some((&byte, rest)) = body.split_first() {
            body = rest;
            if byte != b'\\' {
                out.push(byte);
                continue;
            }
            let (&escape, rest) = body.split_first()?;
            body = rest;
            out.push(match escape {
                b'b' => 0x08,
                b'f' => 0x0C,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'"' | b'\\' | b'/' => escape,
                b'u' => {
                    let character = unicode(&mut body)?;
                    out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
                    continue;
                }
                _ => return None,
            });
        }
        self.at += length + 1;
        if let Some(end) = out.iter().position(|&byte| byte == 0) {
            out.truncate(end);
        }
        Some(out)
    }
}

/// How much of `text` `strtod` reads, `None` if it reads nothing.
fn float_prefix(text: &[u8]) -> Option<usize> {
    let digits = |from: usize| {
        text[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut end = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let whole = digits(end);
    end += whole;
    let mut fraction = 0;
    if text.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        end += 1 + fraction;
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(text.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(text.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    Some(end)
}

/// Four hex digits. Anything else reads as zero, as in cJSON.
fn hex4(body: &mut &[u8]) -> Option<u32> {
    let (digits, rest) = body.split_first_chunk::<4>()?;
    *body = rest;
    let value = digits.iter().try_fold(0, |value, &digit| {
        Some(value << 4 | char::from(digit).to_digit(16)?)
    });
    Some(value.unwrap_or(0))
}

/// The character of a `\u` escape, with `body` behind the `u`.
fn unicode(body: &mut &[u8]) -> Option<char> {
    let first = hex4(body)?;
    if !(0xD800..0xDC00).contains(&first) {
        // A lone low surrogate is not a character.
        return char::from_u32(first);
    }
    *body = body.strip_prefix(b"\\u")?;
    let second = hex4(body)?;
    if !(0xDC00..0xE000).contains(&second) {
        return None;
    }
    char::from_u32(0x10000 + ((first & 0x3FF) << 10 | (second & 0x3FF)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_leniency_of_cjson() {
        let value = parse(b"\xEF\xBB\xBF\x01{\"a\":1.9e1,\"a\":2} trailing\0{").unwrap();
        assert_eq!(value.get("a"), Some(&Value::Number(19)));
        assert_eq!(value.get("A"), None);
        assert_eq!(
            parse(b"[-1e99,1.,\"\t\\u0041\\ud83d\\ude00\\u0000x\"]"),
            Ok(Value::Array(vec![
                Value::Number(i32::MIN),
                Value::Number(1),
                Value::String("\tA\u{1F600}".into()),
            ]))
        );
    }

    #[test]
    fn rejects_what_cjson_rejects() {
        for text in [
            "",
            "[1,]",
            "{\"a\"}",
            "{a:1}",
            "\"",
            "\"\\x\"",
            "\"\\udc00\"",
            "-",
            "1.2.3]",
            "nul",
        ] {
            let text = format!("[{text}]");
            assert!(text == "[]" || parse(text.as_bytes()).is_err(), "{text}");
        }
        assert!(parse(&[b'['; 100_000]).is_err());
    }
}
