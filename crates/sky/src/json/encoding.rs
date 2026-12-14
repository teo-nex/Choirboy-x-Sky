// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Canonical evidence uses sorted keys. Provider requests retain insertion order.
use super::JsonValue;

mod bounded;
pub(crate) use bounded::{EncodedString, stringify_as_escaped_string_bounded};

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

fn min_encoded_len(value: &JsonValue, depth_left: usize) -> Option<usize> {
    Some(match value {
        JsonValue::Null | JsonValue::Bool(true) => 4,
        JsonValue::Bool(false) => 5,
        JsonValue::Number(n) => n.len(),
        JsonValue::String(text) => text.len().saturating_add(2),
        JsonValue::Array(items) => {
            let mut total = 2usize.saturating_add(items.len().saturating_sub(1));
            for item in items {
                total = total.saturating_add(min_encoded_len(item, depth_left.checked_sub(1)?)?);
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
                    .saturating_add(min_encoded_len(item, depth_left.checked_sub(1)?)?);
            }
            total
        }
    })
}

#[cfg(test)]
pub(crate) fn stringify_with_capacity(value: &JsonValue, capacity: usize) -> String {
    let mut out = String::with_capacity(capacity);
    write_value::<true>(value, &mut out);
    out
}

pub fn stringify(value: &JsonValue) -> String {
    let min_len = min_encoded_len(value, usize::MAX).unwrap_or_default();
    let cap = min_len.saturating_add(min_len >> 3);
    let mut out = String::with_capacity(cap);
    write_value::<true>(value, &mut out);
    out
}

#[cfg(test)]
mod tests;
