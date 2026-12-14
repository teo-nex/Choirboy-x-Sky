// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Canonical evidence uses sorted keys. Provider requests retain insertion order.
use super::JsonValue;

// Only ASCII bytes need escaping. A match always falls on a UTF-8 boundary.
#[inline]
fn escape(byte: u8) -> Option<&'static str> {
    match byte {
        b'"' => Some("\\\""),
        b'\\' => Some("\\\\"),
        8 => Some("\\b"),
        9 => Some("\\t"),
        10 => Some("\\n"),
        12 => Some("\\f"),
        13 => Some("\\r"),
        0..=31 => Some(""), // Unicode escape with a dynamic hex suffix
        _ => None,
    }
}

/// Borrow-free lane-exact zero-byte detector: bit 7 is set in lane `k` iff
/// lane `k` of `x` is `0x00`, with zero cross-lane carries/borrows.
#[inline]
fn exact_zero_mask(x: u64) -> u64 {
    const M7F: u64 = 0x7F7F_7F7F_7F7F_7F7F;
    !(((x & M7F) + M7F) | x | M7F)
}

/// Lane-exact bitmask with bit 7 set in EVERY lane containing a byte that
/// requires JSON escaping (`< 0x20`, `"` or `\`). Safe for draining all set
/// lanes via `mask &= mask - 1` or counting via `count_ones()`.
#[inline]
pub(super) fn exact_escape_mask(word: u64) -> u64 {
    const LO: u64 = 0x0101_0101_0101_0101;
    const E0: u64 = 0xE0E0_E0E0_E0E0_E0E0;
    let lt_20 = exact_zero_mask(word & E0);
    let eq_q = exact_zero_mask(word ^ ((b'"' as u64) * LO));
    let eq_bs = exact_zero_mask(word ^ ((b'\\' as u64) * LO));
    lt_20 | eq_q | eq_bs
}

/// Find the first byte at or after `i` that is `< 0x20`, `"` or `\`.
#[inline]
pub(super) fn find_next_escape(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    while i + 8 <= len {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let mask = exact_escape_mask(word);
        if mask != 0 {
            return Some(i + (mask.trailing_zeros() >> 3) as usize);
        }
        i += 8;
    }
    while i < len {
        let b = bytes[i];
        if b < 0x20 || b == b'"' || b == b'\\' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Exact wire bytes, including both quotes. Stop as soon as the budget is exceeded.
pub fn escaped_len(text: &str, budget: usize) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const E0: u64 = 0xE0E0_E0E0_E0E0_E0E0;

    let mut left = budget.checked_sub(2)?.checked_sub(text.len())?;
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i + 8 <= len {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let lt_20 = exact_zero_mask(word & E0);
        let eq_q = exact_zero_mask(word ^ ((b'"' as u64) * LO));
        let eq_bs = exact_zero_mask(word ^ ((b'\\' as u64) * LO));
        let extra = if lt_20 == 0 {
            (eq_q | eq_bs).count_ones() as usize
        } else {
            let eq_nl = exact_zero_mask(word ^ ((b'\n' as u64) * LO));
            if lt_20 == eq_nl {
                (eq_nl | eq_q | eq_bs).count_ones() as usize
            } else {
                let mut e = (eq_q | eq_bs).count_ones() as usize;
                let mut m = lt_20;
                while m != 0 {
                    let lane = (m.trailing_zeros() >> 3) as usize;
                    let b = bytes[i + lane];
                    e += match b {
                        8 | 9 | 10 | 12 | 13 => 1,
                        _ => 5,
                    };
                    m &= m - 1;
                }
                e
            }
        };
        left = left.checked_sub(extra)?;
        i += 8;
    }

    while i < len {
        if let Some(code) = escape(bytes[i]) {
            left = left.checked_sub(if code.is_empty() { 5 } else { 1 })?;
        }
        i += 1;
    }
    Some(budget - left)
}

/// Count emitted bytes without allocating a serialization or sorting keys.
/// This measures an existing tree. Callers validating external input still
/// check number grammar, allowed fields and other domain constraints.
pub fn encoded_len(value: &JsonValue, budget: usize, depth_left: usize) -> Option<usize> {
    let mut left = budget;
    match value {
        JsonValue::Null | JsonValue::Bool(true) => left = left.checked_sub(4)?,
        JsonValue::Bool(false) => left = left.checked_sub(5)?,
        JsonValue::Number(n) => left = left.checked_sub(n.len())?,
        JsonValue::String(text) => return escaped_len(text, budget),
        JsonValue::Array(items) => {
            left = left
                .checked_sub(2)?
                .checked_sub(items.len().saturating_sub(1))?;
            for item in items {
                left -= encoded_len(item, left, depth_left.checked_sub(1)?)?;
            }
        }
        JsonValue::Object(fields) => {
            left = left
                .checked_sub(2)?
                .checked_sub(fields.len().saturating_sub(1))?
                .checked_sub(fields.len())?;
            for (key, item) in fields {
                left -= escaped_len(key, left)?;
                left -= encoded_len(item, left, depth_left.checked_sub(1)?)?;
            }
        }
    }
    Some(budget - left)
}

#[inline]
fn write_escape_byte(byte: u8, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    match byte {
        b'"' => out.push_str("\\\""),
        b'\\' => out.push_str("\\\\"),
        8 => out.push_str("\\b"),
        9 => out.push_str("\\t"),
        10 => out.push_str("\\n"),
        12 => out.push_str("\\f"),
        13 => out.push_str("\\r"),
        _ => {
            out.push_str("\\u00");
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
    }
}

pub(crate) fn escape_str_into(text: &str, out: &mut String) {
    out.push('"');
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut start = 0;
    let mut i = 0;
    while i + 8 <= len {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let mut mask = exact_escape_mask(word);
        if mask != 0 {
            while mask != 0 {
                let pos = i + (mask.trailing_zeros() >> 3) as usize;
                if pos > start {
                    out.push_str(&text[start..pos]);
                }
                write_escape_byte(bytes[pos], out);
                start = pos + 1;
                mask &= mask - 1;
            }
        }
        i += 8;
    }
    while i < len {
        let byte = bytes[i];
        if byte < 0x20 || byte == b'"' || byte == b'\\' {
            if i > start {
                out.push_str(&text[start..i]);
            }
            write_escape_byte(byte, out);
            start = i + 1;
        }
        i += 1;
    }
    out.push_str(&text[start..]);
    out.push('"');
}

fn write_fields<'a, const SORT: bool>(
    entries: impl Iterator<Item = &'a (String, JsonValue)>,
    out: &mut String,
) {
    for (i, (key, value)) in entries.enumerate() {
        if i > 0 {
            out.push(',');
        }
        escape_str_into(key, out);
        out.push(':');
        write_value::<SORT>(value, out);
    }
}

fn write_value<const SORT: bool>(value: &JsonValue, out: &mut String) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Number(n) => out.push_str(n),
        JsonValue::String(text) => escape_str_into(text, out),
        JsonValue::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value::<SORT>(item, out);
            }
            out.push(']');
        }
        JsonValue::Object(fields) => {
            out.push('{');
            if SORT && !fields.is_sorted_by(|a, b| a.0 <= b.0) {
                let mut ordered: Vec<_> = fields.iter().collect();
                ordered.sort_by(|a, b| a.0.cmp(&b.0));
                write_fields::<SORT>(ordered.into_iter(), out);
            } else {
                write_fields::<SORT>(fields.iter(), out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn write_request(value: &JsonValue, out: &mut String) {
    write_value::<false>(value, out)
}

fn min_encoded_len(value: &JsonValue) -> usize {
    match value {
        JsonValue::Null | JsonValue::Bool(true) => 4,
        JsonValue::Bool(false) => 5,
        JsonValue::Number(n) => n.len(),
        JsonValue::String(text) => text.len().saturating_add(2),
        JsonValue::Array(items) => {
            let mut total = 2usize.saturating_add(items.len().saturating_sub(1));
            for item in items {
                total = total.saturating_add(min_encoded_len(item));
            }
            total
        }
        JsonValue::Object(fields) => {
            let mut total = 2usize
                .saturating_add(fields.len().saturating_sub(1))
                .saturating_add(fields.len());
            for (key, item) in fields {
                total = total
                    .saturating_add(key.len().saturating_add(2))
                    .saturating_add(min_encoded_len(item));
            }
            total
        }
    }
}

#[cfg(test)]
pub(crate) fn stringify_with_capacity(value: &JsonValue, capacity: usize) -> String {
    let mut out = String::with_capacity(capacity);
    write_value::<true>(value, &mut out);
    out
}

/// Single-pass canonical serializer that simultaneously enforces `depth_left <= 64`,
/// bounds both inner and outer JSON-string-escaped byte length by `budget`, and
/// optionally records the exact byte span of a top-level object field.
///
/// Soundness: canonical `stringify` emits only bytes `>= 0x20`, so when the
/// resulting string is later wrapped in JSON quotes (`escaped_len(&out)`), only
/// `"` and `\` require outer escaping (+1 each). Tracking those inline computes
/// `escaped_len(&out)` with zero extra passes.
struct BoundedStringWriter {
    out: String,
    outer_left: usize,
}

impl BoundedStringWriter {
    fn new(budget: usize, capacity: usize) -> Option<Self> {
        let outer_left = budget.checked_sub(2)?;
        Some(Self {
            out: String::with_capacity(capacity.min(budget)),
            outer_left,
        })
    }

    #[inline]
    fn push_plain(&mut self, s: &str) -> Option<()> {
        self.outer_left = self.outer_left.checked_sub(s.len())?;
        self.out.push_str(s);
        Some(())
    }

    #[inline]
    fn push_plain_byte(&mut self, ch: char) -> Option<()> {
        self.outer_left = self.outer_left.checked_sub(1)?;
        self.out.push(ch);
        Some(())
    }

    fn push_number(&mut self, n: &str) -> Option<()> {
        // Guard even synthetic non-numeric lexemes by charging exact outer escapes.
        let esc = escaped_len(n, self.outer_left.saturating_add(2))?;
        self.outer_left = self.outer_left.checked_sub(esc - 2)?;
        self.out.push_str(n);
        Some(())
    }

    fn push_escaped_str(&mut self, text: &str) -> Option<()> {
        // Opening + closing quotes each cost 2 outer bytes (`"` -> `\"`), plus
        // every raw byte of `text` costs at least 1 outer byte.
        self.outer_left = self.outer_left.checked_sub(4)?.checked_sub(text.len())?;
        self.out.push('"');
        let bytes = text.as_bytes();
        let len = bytes.len();
        let mut start = 0;
        let mut i = 0;
        while i + 8 <= len {
            let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
            let mut mask = exact_escape_mask(word);
            if mask != 0 {
                while mask != 0 {
                    let pos = i + (mask.trailing_zeros() >> 3) as usize;
                    if pos > start {
                        self.out.push_str(&text[start..pos]);
                    }
                    let byte = bytes[pos];
                    let extra = match byte {
                        // `"` -> `\"` and `\` -> `\\`: +1 inner byte +2 outer escapes = +3 over raw
                        b'"' | b'\\' => 3,
                        // `\b`, `\t`, `\n`, `\f`, `\r`: +1 inner byte +1 outer escape = +2 over raw
                        8 | 9 | 10 | 12 | 13 => 2,
                        // `\u00XX`: +5 inner bytes +1 outer escape = +6 over raw
                        _ => 6,
                    };
                    self.outer_left = self.outer_left.checked_sub(extra)?;
                    write_escape_byte(byte, &mut self.out);
                    start = pos + 1;
                    mask &= mask - 1;
                }
            }
            i += 8;
        }
        while i < len {
            let byte = bytes[i];
            if byte < 0x20 || byte == b'"' || byte == b'\\' {
                if i > start {
                    self.out.push_str(&text[start..i]);
                }
                let extra = match byte {
                    b'"' | b'\\' => 3,
                    8 | 9 | 10 | 12 | 13 => 2,
                    _ => 6,
                };
                self.outer_left = self.outer_left.checked_sub(extra)?;
                write_escape_byte(byte, &mut self.out);
                start = i + 1;
            }
            i += 1;
        }
        self.out.push_str(&text[start..]);
        self.out.push('"');
        Some(())
    }

    fn write_value(&mut self, value: &JsonValue, depth_left: usize) -> Option<()> {
        match value {
            JsonValue::Null => self.push_plain("null"),
            JsonValue::Bool(true) => self.push_plain("true"),
            JsonValue::Bool(false) => self.push_plain("false"),
            JsonValue::Number(n) => self.push_number(n),
            JsonValue::String(text) => self.push_escaped_str(text),
            JsonValue::Array(items) => {
                self.push_plain_byte('[')?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.push_plain_byte(',')?;
                    }
                    self.write_value(item, depth_left.checked_sub(1)?)?;
                }
                self.push_plain_byte(']')
            }
            JsonValue::Object(fields) => {
                self.push_plain_byte('{')?;
                if !fields.is_sorted_by(|a, b| a.0 <= b.0) {
                    let mut ordered: Vec<_> = fields.iter().collect();
                    ordered.sort_by(|a, b| a.0.cmp(&b.0));
                    for (i, (key, val)) in ordered.into_iter().enumerate() {
                        if i > 0 {
                            self.push_plain_byte(',')?;
                        }
                        self.push_escaped_str(key)?;
                        self.push_plain_byte(':')?;
                        self.write_value(val, depth_left.checked_sub(1)?)?;
                    }
                } else {
                    for (i, (key, val)) in fields.iter().enumerate() {
                        if i > 0 {
                            self.push_plain_byte(',')?;
                        }
                        self.push_escaped_str(key)?;
                        self.push_plain_byte(':')?;
                        self.write_value(val, depth_left.checked_sub(1)?)?;
                    }
                }
                self.push_plain_byte('}')
            }
        }
    }
}

/// Canonical `stringify` + exact `escaped_len(&serialized)` + optional top-level
/// field byte span in a single bounded pass, returning `None` if `depth_left`
/// or `budget` is exceeded.
pub(crate) fn stringify_as_escaped_string_bounded(
    value: &JsonValue,
    field: Option<&str>,
    budget: usize,
    depth_left: usize,
) -> Option<(String, usize, Option<(usize, usize)>)> {
    let min_len = min_encoded_len(value);
    if min_len.checked_add(2)? > budget {
        return None;
    }
    let cap = min_len.saturating_add(min_len >> 3);
    let mut writer = BoundedStringWriter::new(budget, cap)?;

    let mut span = None;
    if let (Some(target), JsonValue::Object(fields)) = (field, value) {
        writer.push_plain_byte('{')?;
        let mut duplicate_key = false;
        if !fields.is_sorted_by(|a, b| a.0 <= b.0) {
            let mut ordered: Vec<_> = fields.iter().collect();
            ordered.sort_by(|a, b| a.0.cmp(&b.0));
            for (i, (key, val)) in ordered.iter().enumerate() {
                if i > 0 {
                    if ordered[i - 1].0 == *key {
                        duplicate_key = true;
                    }
                    writer.push_plain_byte(',')?;
                }
                writer.push_escaped_str(key)?;
                writer.push_plain_byte(':')?;
                let start = writer.out.len();
                writer.write_value(val, depth_left.checked_sub(1)?)?;
                if key == target && span.is_none() {
                    span = Some((start, writer.out.len()));
                }
            }
        } else {
            for (i, (key, val)) in fields.iter().enumerate() {
                if i > 0 {
                    if fields[i - 1].0 == *key {
                        duplicate_key = true;
                    }
                    writer.push_plain_byte(',')?;
                }
                writer.push_escaped_str(key)?;
                writer.push_plain_byte(':')?;
                let start = writer.out.len();
                writer.write_value(val, depth_left.checked_sub(1)?)?;
                if key == target && span.is_none() {
                    span = Some((start, writer.out.len()));
                }
            }
        }
        writer.push_plain_byte('}')?;
        if duplicate_key {
            span = None;
        }
    } else {
        writer.write_value(value, depth_left)?;
    }

    let outer_esc_len = budget - writer.outer_left;
    Some((writer.out, outer_esc_len, span))
}

pub fn stringify(value: &JsonValue) -> String {
    let min_len = min_encoded_len(value);
    let cap = min_len.saturating_add(min_len >> 3);
    let mut out = String::with_capacity(cap);
    write_value::<true>(value, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_keys_preserve_provider_order_and_canonical_sort_is_stable() {
        let tree = JsonValue::Object(vec![
            (
                "z".into(),
                JsonValue::Object(vec![
                    ("b".into(), JsonValue::Null),
                    ("a".into(), JsonValue::Bool(true)),
                ]),
            ),
            ("a".into(), JsonValue::Bool(false)),
            ("a".into(), JsonValue::Null),
        ]);
        let mut wire = String::new();
        write_request(&tree, &mut wire);
        assert_eq!(wire, r#"{"z":{"b":null,"a":true},"a":false,"a":null}"#);
        assert_eq!(
            stringify(&tree),
            r#"{"a":false,"a":null,"z":{"a":true,"b":null}}"#
        );
        assert_eq!(encoded_len(&tree, wire.len(), 2), Some(wire.len()));
        assert_eq!(encoded_len(&tree, wire.len(), 1), None);
    }
    #[test]
    fn every_ascii_byte_next_to_unicode_round_trips_at_exact_budget() {
        for ch in 0u8..=127 {
            let text = format!("я{}🦀", ch as char);
            let tree = JsonValue::String(text.clone());
            let encoded = stringify(&tree);
            let n = encoded.len();
            assert_eq!(crate::json::parse(&encoded).unwrap(), tree);
            assert_eq!(escaped_len(&text, n), Some(n));
            assert_eq!(escaped_len(&text, n - 1), None);
            assert_eq!(encoded_len(&tree, n, 0), Some(n));
        }
    }
    #[test]
    fn containers_account_for_all_delimiters_and_keys() {
        for raw in [r#"[]"#, r#"{}"#, r#"[null,false,123,{"\"\n":["é",true]}]"#] {
            let tree = crate::json::parse(raw).unwrap();
            for budget in 0..=raw.len() + 1 {
                assert_eq!(
                    encoded_len(&tree, budget, 64),
                    (budget >= raw.len()).then_some(raw.len())
                );
            }
        }
    }

    #[test]
    fn swar_escaped_len_and_escape_str_match_scalar_across_word_boundaries() {
        fn scalar_escaped_len(text: &str) -> usize {
            let mut total = 2 + text.len();
            for &b in text.as_bytes() {
                match b {
                    b'"' | b'\\' | 8 | 9 | 10 | 12 | 13 => total += 1,
                    0..=31 => total += 5,
                    _ => {}
                }
            }
            total
        }

        // Test every ASCII byte at every offset 0..=15 across 8-byte SWAR boundaries.
        for offset in 0..=15 {
            let prefix = "a".repeat(offset);
            for b in 0u8..=127 {
                let text = format!("{prefix}{}🦀é{}", b as char, "z".repeat(15 - offset));
                let expected = scalar_escaped_len(&text);
                assert_eq!(escaped_len(&text, expected), Some(expected));
                assert_eq!(escaped_len(&text, expected - 1), None);
                let mut out = String::new();
                escape_str_into(&text, &mut out);
                assert_eq!(out.len(), expected);
                assert_eq!(crate::json::parse(&out).unwrap(), JsonValue::String(text));
            }
        }

        // Dense adjacent escapes (borrow/carry stress): 100% quotes, backslashes, controls.
        for pattern in [
            "\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"",
            "\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\",
            "\x00\x01\x02\x08\t\n\x0c\r\x1f\"\\a",
            "\"\\\n\"\\\n\"\\\n\"\\\n\"\\\n",
            "aaaaaaa\"aaaaaaa\\aaaaaaa\naaaaaaa\x00",
        ] {
            let expected = scalar_escaped_len(pattern);
            assert_eq!(escaped_len(pattern, expected), Some(expected));
            assert_eq!(escaped_len(pattern, expected - 1), None);
            let mut out = String::new();
            escape_str_into(pattern, &mut out);
            assert_eq!(out.len(), expected);
            assert_eq!(
                crate::json::parse(&out).unwrap(),
                JsonValue::String(pattern.into())
            );
        }
    }

    #[test]
    fn bounded_stringify_matches_stringify_and_escaped_len_at_exact_limits() {
        let obj = JsonValue::Object(vec![
            (
                "z".into(),
                JsonValue::String("line1\n\"q\"\\s\x00🦀".into()),
            ),
            ("text".into(), JsonValue::String("hello \"world\"\n".into())),
            ("a".into(), JsonValue::Number("42".into())),
            (
                "nested".into(),
                JsonValue::Array(vec![JsonValue::Null, JsonValue::Bool(false)]),
            ),
        ]);
        let expected_str = stringify(&obj);
        let expected_outer = escaped_len(&expected_str, usize::MAX).unwrap();

        let (got_str, got_outer, span) =
            stringify_as_escaped_string_bounded(&obj, Some("text"), expected_outer, 64).unwrap();
        assert_eq!(got_str, expected_str);
        assert_eq!(got_outer, expected_outer);
        let (start, end) = span.unwrap();
        assert_eq!(&got_str[start..end], r#""hello \"world\"\n""#);
        assert!(
            stringify_as_escaped_string_bounded(&obj, Some("text"), expected_outer - 1, 64)
                .is_none()
        );

        // Duplicate top-level key suppresses span so callers fall back safely.
        let dup = JsonValue::Object(vec![
            ("text".into(), JsonValue::String("first".into())),
            ("text".into(), JsonValue::String("second".into())),
        ]);
        let (_, _, dup_span) =
            stringify_as_escaped_string_bounded(&dup, Some("text"), 4096, 64).unwrap();
        assert!(dup_span.is_none());

        // Depth boundary parity with `encoded_len`: empty containers at depth_left == 0 succeed,
        // non-empty containers at depth_left == 0 fail.
        assert!(
            stringify_as_escaped_string_bounded(&JsonValue::Array(vec![]), None, 64, 0).is_some()
        );
        assert!(
            stringify_as_escaped_string_bounded(
                &JsonValue::Array(vec![JsonValue::Null]),
                None,
                64,
                0
            )
            .is_none()
        );
        assert!(
            stringify_as_escaped_string_bounded(&JsonValue::Object(vec![]), Some("text"), 64, 0)
                .is_some()
        );

        // Even a synthetic malformed Number lexeme accounts for exact outer escapes.
        let weird_num = JsonValue::Number("1\"2\\3".into());
        let weird_expected = escaped_len(&stringify(&weird_num), usize::MAX).unwrap();
        let (_, weird_outer, _) =
            stringify_as_escaped_string_bounded(&weird_num, None, weird_expected, 64).unwrap();
        assert_eq!(weird_outer, weird_expected);
    }
}
