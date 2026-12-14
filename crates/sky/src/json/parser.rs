// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::{JsonValue, MAX_DEPTH, MAX_JSON_BYTES, encoding};
use std::collections::HashSet;

pub struct Parser<'a> {
    input: &'a str,
    chars: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a str) -> Result<Self, String> {
        Self::bounded(input, MAX_JSON_BYTES)
    }

    pub(super) fn bounded(input: &'a str, limit: usize) -> Result<Self, String> {
        if input.len() > limit {
            return Err(format!(
                "JSON input exceeds maximum allowed size of {} bytes",
                limit
            ));
        }
        Ok(Parser {
            input,
            chars: input.as_bytes(),
            pos: 0,
            depth: 0,
        })
    }

    pub fn parse(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        if self.pos >= self.chars.len() {
            return Err("empty JSON input".to_string());
        }
        let val = self.parse_value()?;
        self.skip_whitespace();
        if self.pos < self.chars.len() {
            return Err(format!(
                "unexpected trailing character '{}' at offset {}",
                self.chars[self.pos] as char, self.pos
            ));
        }
        Ok(val)
    }

    fn skip_whitespace(&mut self) {
        while self.pos < self.chars.len() {
            match self.chars[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        if self.pos < self.chars.len() {
            Some(self.chars[self.pos])
        } else {
            None
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        let b = match self.peek() {
            Some(b) => b,
            None => return Err("unexpected end of JSON input".to_string()),
        };

        match b {
            b'n' => self.parse_null(),
            b't' | b'f' => self.parse_bool(),
            b'"' => self.parse_string().map(JsonValue::String),
            b'[' => self.parse_array(),
            b'{' => self.parse_object(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!(
                "unexpected character '{}' at offset {}",
                b as char, self.pos
            )),
        }
    }

    fn parse_null(&mut self) -> Result<JsonValue, String> {
        if self.chars[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(JsonValue::Null)
        } else {
            Err(format!("invalid literal at offset {}", self.pos))
        }
    }

    fn parse_bool(&mut self) -> Result<JsonValue, String> {
        if self.chars[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(JsonValue::Bool(true))
        } else if self.chars[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(JsonValue::Bool(false))
        } else {
            Err(format!("invalid boolean literal at offset {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }

        if self.pos >= self.chars.len() {
            return Err("incomplete number".to_string());
        }

        if self.chars[self.pos] == b'0' {
            self.pos += 1;
            if self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                return Err("leading zeros in numbers are not allowed".to_string());
            }
        } else if self.chars[self.pos].is_ascii_digit() {
            while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        } else {
            return Err(format!("invalid digit in number at offset {}", self.pos));
        }

        if self.pos < self.chars.len() && self.chars[self.pos] == b'.' {
            self.pos += 1;
            if self.pos >= self.chars.len() || !self.chars[self.pos].is_ascii_digit() {
                return Err("expected digit after decimal point".to_string());
            }
            while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }

        if self.pos < self.chars.len()
            && (self.chars[self.pos] == b'e' || self.chars[self.pos] == b'E')
        {
            self.pos += 1;
            if self.pos < self.chars.len()
                && (self.chars[self.pos] == b'+' || self.chars[self.pos] == b'-')
            {
                self.pos += 1;
            }
            if self.pos >= self.chars.len() || !self.chars[self.pos].is_ascii_digit() {
                return Err("expected digit in exponent".to_string());
            }
            while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }

        // Number grammar consumes only ASCII bytes, so both bounds sit on UTF-8 boundaries.
        let slice_str = &self.input[start..self.pos];
        let _n: f64 = slice_str
            .parse()
            .map_err(|e| format!("invalid float {}: {e}", slice_str))?;
        Ok(JsonValue::Number(slice_str.to_string()))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected '\"' at start of string".to_string());
        }
        self.pos += 1;
        let start = self.pos;

        // Fast path: scan 8 bytes at a time for `"`, `\`, or `< 0x20`.
        // Since `self.input` is valid UTF-8 and all delimiter bytes are ASCII,
        // every returned offset sits on a valid UTF-8 char boundary.
        let Some(first) = encoding::find_next_escape(self.chars, start) else {
            self.pos = self.chars.len();
            return Err("unterminated string".to_string());
        };
        match self.chars[first] {
            b'"' => {
                self.pos = first + 1;
                return Ok(self.input[start..first].to_owned());
            }
            b if b < 0x20 => {
                return Err(format!("unescaped control character {:02x} in string", b));
            }
            _ => {}
        }

        let remaining = self.chars.len() - start;
        let mut out = String::with_capacity((first - start).saturating_add(128).min(remaining));
        out.push_str(&self.input[start..first]);
        self.pos = first;

        while self.pos < self.chars.len() {
            let b = self.chars[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.chars.len() {
                    return Err("unexpected end of escape in string".to_string());
                }
                match self.chars[self.pos] {
                    b'"' => {
                        out.push('"');
                        self.pos += 1;
                    }
                    b'\\' => {
                        out.push('\\');
                        self.pos += 1;
                    }
                    b'/' => {
                        out.push('/');
                        self.pos += 1;
                    }
                    b'b' => {
                        out.push('\x08');
                        self.pos += 1;
                    }
                    b'f' => {
                        out.push('\x0C');
                        self.pos += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        self.pos += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        self.pos += 1;
                    }
                    b't' => {
                        out.push('\t');
                        self.pos += 1;
                    }
                    b'u' => {
                        self.pos += 1;
                        let codepoint = self.parse_u4()?;
                        if (0xD800..=0xDBFF).contains(&codepoint) {
                            if self.pos + 2 < self.chars.len()
                                && self.chars[self.pos] == b'\\'
                                && self.chars[self.pos + 1] == b'u'
                            {
                                self.pos += 2;
                                let low = self.parse_u4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined =
                                        0x10000 + (((codepoint - 0xD800) << 10) | (low - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                    } else {
                                        return Err(format!(
                                            "invalid surrogate code point {:x}",
                                            combined
                                        ));
                                    }
                                } else {
                                    return Err(
                                        "high surrogate not followed by low surrogate".to_string()
                                    );
                                }
                            } else {
                                return Err("lone high surrogate in string".to_string());
                            }
                        } else if (0xDC00..=0xDFFF).contains(&codepoint) {
                            return Err("lone low surrogate in string".to_string());
                        } else if let Some(ch) = char::from_u32(codepoint) {
                            out.push(ch);
                        } else {
                            return Err(format!("invalid unicode codepoint {:x}", codepoint));
                        }
                    }
                    other => {
                        return Err(format!(
                            "invalid escape character '{}' in string",
                            other as char
                        ));
                    }
                }
            } else if b < 0x20 {
                return Err(format!("unescaped control character {:02x} in string", b));
            } else {
                let chunk_start = self.pos;
                let Some(next) = encoding::find_next_escape(self.chars, chunk_start) else {
                    self.pos = self.chars.len();
                    return Err("unterminated string".to_string());
                };
                out.push_str(&self.input[chunk_start..next]);
                self.pos = next;
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_u4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.chars.len() {
            return Err("truncated unicode escape".to_string());
        }
        let hex_slice = &self.chars[self.pos..self.pos + 4];
        let mut val = 0u32;
        for &b in hex_slice {
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                b'A'..=b'F' => (b - b'A' + 10) as u32,
                _ => {
                    return Err(format!(
                        "invalid hex character in unicode escape: '{}'",
                        b as char
                    ));
                }
            };
            val = (val << 4) | digit;
        }
        self.pos += 4;
        Ok(val)
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        if self.depth >= MAX_DEPTH {
            return Err(format!("exceeded maximum nesting depth of {}", MAX_DEPTH));
        }
        self.depth += 1;
        self.pos += 1; // skip '['

        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }

        loop {
            self.skip_whitespace();
            let val = self.parse_value()?;
            items.push(val);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(other) => {
                    return Err(format!(
                        "expected ',' or ']' in array, got '{}'",
                        other as char
                    ));
                }
                None => return Err("unterminated array".to_string()),
            }
        }

        self.depth -= 1;
        Ok(JsonValue::Array(items))
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        if self.depth >= MAX_DEPTH {
            return Err(format!("exceeded maximum nesting depth of {}", MAX_DEPTH));
        }
        self.depth += 1;
        self.pos += 1; // skip '{'

        const SMALL_OBJECT_LINEAR_LIMIT: usize = 16;
        let mut items: Vec<(String, JsonValue)> = Vec::new();
        let mut seen_keys: Option<HashSet<String>> = None;

        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(items));
        }

        loop {
            self.skip_whitespace();
            if self.peek() != Some(b'"') {
                return Err("expected string key in object".to_string());
            }
            let key = self.parse_string()?;
            if let Some(set) = &mut seen_keys {
                if !set.insert(key.clone()) {
                    return Err(format!("duplicate key '{}' in JSON object", key));
                }
            } else if items.len() < SMALL_OBJECT_LINEAR_LIMIT {
                if items.iter().any(|(existing, _)| existing == &key) {
                    return Err(format!("duplicate key '{}' in JSON object", key));
                }
            } else {
                let mut set = HashSet::with_capacity(SMALL_OBJECT_LINEAR_LIMIT * 2);
                for (existing, _) in &items {
                    set.insert(existing.clone());
                }
                if !set.insert(key.clone()) {
                    return Err(format!("duplicate key '{}' in JSON object", key));
                }
                seen_keys = Some(set);
            }

            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' after key '{}' in object", key));
            }
            self.pos += 1; // skip ':'

            let val = self.parse_value()?;
            items.push((key, val));

            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(other) => {
                    return Err(format!(
                        "expected ',' or '}}' in object, got '{}'",
                        other as char
                    ));
                }
                None => return Err("unterminated object".to_string()),
            }
        }

        self.depth -= 1;
        Ok(JsonValue::Object(items))
    }
}
