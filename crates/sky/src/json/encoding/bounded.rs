// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Serialize JSON embedded in a string under a byte budget.
use super::*;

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
            JsonValue::Object(fields) => self.write_object(fields, depth_left, None, &mut None),
        }
    }

    fn write_object<'a>(
        &mut self,
        fields: &'a [(String, JsonValue)],
        depth_left: usize,
        target: Option<&str>,
        span: &mut Option<(usize, usize)>,
    ) -> Option<()> {
        self.push_plain_byte('{')?;
        let mut previous = None;
        let mut duplicate = false;
        let mut emit = |(key, value): &'a (String, JsonValue)| {
            if previous.is_some() {
                self.push_plain_byte(',')?;
            }
            duplicate |= previous == Some(key.as_str());
            previous = Some(key.as_str());
            self.push_escaped_str(key)?;
            self.push_plain_byte(':')?;
            let start = self.out.len();
            self.write_value(value, depth_left.checked_sub(1)?)?;
            if target == Some(key.as_str()) {
                *span = Some((start, self.out.len()));
            }
            Some(())
        };
        if fields.is_sorted_by(|a, b| a.0 <= b.0) {
            fields.iter().try_for_each(&mut emit)?;
        } else {
            let mut ordered: Vec<_> = fields.iter().collect();
            ordered.sort_by(|a, b| a.0.cmp(&b.0));
            ordered.into_iter().try_for_each(emit)?;
        }
        // Duplicate keys make byte-range substitution ambiguous.
        if duplicate {
            *span = None;
        }
        self.push_plain_byte('}')
    }
}

pub(crate) struct EncodedString {
    pub serialized: String,
    pub escaped_len: usize,
    pub field_span: Option<(usize, usize)>,
}

/// Canonical `stringify` + exact `escaped_len(&serialized)` + optional top-level
/// field byte span in a single bounded pass, returning `None` if `depth_left`
/// or `budget` is exceeded.
pub(crate) fn stringify_as_escaped_string_bounded(
    value: &JsonValue,
    field: Option<&str>,
    budget: usize,
    depth_left: usize,
) -> Option<EncodedString> {
    let min_len = min_encoded_len(value, depth_left)?;
    if min_len.checked_add(2)? > budget {
        return None;
    }
    let cap = min_len.saturating_add(min_len >> 3);
    let mut writer = BoundedStringWriter::new(budget, cap)?;

    let mut span = None;
    if let (Some(target), JsonValue::Object(fields)) = (field, value) {
        writer.write_object(fields, depth_left, Some(target), &mut span)?;
    } else {
        writer.write_value(value, depth_left)?;
    }

    let outer_esc_len = budget - writer.outer_left;
    Some(EncodedString {
        serialized: writer.out,
        escaped_len: outer_esc_len,
        field_span: span,
    })
}
