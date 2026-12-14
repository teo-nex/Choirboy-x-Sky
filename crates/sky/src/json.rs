// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use std::fmt;

pub const MAX_DEPTH: usize = 64;
pub const MAX_JSON_BYTES: usize = 256_000;
pub const MAX_CONTROL_JSON_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn as_object(&self) -> Option<&Vec<(String, JsonValue)>> {
        match self {
            JsonValue::Object(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<JsonValue>> {
        match self {
            JsonValue::Array(arr) => Some(arr),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_integer_lexeme(&self) -> Option<&str> {
        match self {
            JsonValue::Number(s) => {
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    Some(s.as_str())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(n) => n.parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Number(n) => {
                if !n.contains('.') && !n.contains('e') && !n.contains('E') {
                    n.parse::<i64>().ok()
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            JsonValue::Number(n) => {
                if !n.contains('.') && !n.contains('e') && !n.contains('E') {
                    n.parse::<u64>().ok()
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(map) => {
                for (k, v) in map {
                    if k == key {
                        return Some(v);
                    }
                }
                None
            }
            _ => None,
        }
    }
}

mod encoding;
#[cfg(test)]
pub(crate) use encoding::stringify_with_capacity;
pub(crate) use encoding::{
    EncodedString, escape_str_into, stringify_as_escaped_string_bounded, write_request,
};
pub use encoding::{encoded_len, escaped_len, stringify};

impl fmt::Display for JsonValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&stringify(self))
    }
}

mod parser;
pub use parser::Parser;
pub(crate) fn parse_project_file(input: &str) -> Result<JsonValue, String> {
    Parser::bounded(input, crate::patch_text::MAX_BYTES)?.parse()
}

pub fn parse(input: &str) -> Result<JsonValue, String> {
    Parser::new(input)?.parse()
}

/// Only opaque provider metadata may use the extra space in a chat event.
pub fn parse_model_event(input: &str) -> Result<JsonValue, String> {
    if input.len() <= MAX_JSON_BYTES {
        return parse(input);
    }
    let event = Parser::bounded(input, crate::sse::MAX_MODEL_EVENT_BYTES)?.parse()?;
    let mut ordinary_bytes = input.len();
    if let Some(choices) = event.get("choices").and_then(JsonValue::as_array) {
        for choice in choices {
            let Some(details) = choice
                .get("delta")
                .and_then(|delta| delta.get("reasoning_details"))
                .and_then(JsonValue::as_array)
            else {
                continue;
            };
            for detail in details {
                if detail.get("type").and_then(JsonValue::as_str) == Some("reasoning.encrypted")
                    && let Some(data) = detail.get("data").and_then(JsonValue::as_str)
                {
                    // A decoded JSON string occupies at most its original wire bytes.
                    ordinary_bytes -= data.len();
                }
            }
        }
    }
    if ordinary_bytes > MAX_JSON_BYTES {
        return Err("model event exceeds the ordinary JSON size limit".into());
    }
    Ok(event)
}

/// Larger operator-authored contracts and sealed envelopes only. Model output
/// and tool arguments must continue to use `parse` and its smaller limit.
pub fn parse_control(input: &str) -> Result<JsonValue, String> {
    Parser::bounded(input, MAX_CONTROL_JSON_BYTES)?.parse()
}

/// Maximum JSONL record size accepted from the benchmark parent Codex CLI.
pub const MAX_CODEX_EVENT_BYTES: usize = 2_000_000;
pub fn parse_codex_event(input: &str) -> Result<JsonValue, String> {
    Parser::bounded(input, MAX_CODEX_EVENT_BYTES)?.parse()
}

/// Local project integration receipts contain base64 backups of two 1 MiB inputs.
pub const MAX_INTEGRATION_RECEIPT_BYTES: usize = 4 * 1024 * 1024;
pub fn parse_integration_receipt(input: &str) -> Result<JsonValue, String> {
    Parser::bounded(input, MAX_INTEGRATION_RECEIPT_BYTES)?.parse()
}

/// Terminal worker responses only. The worker-side emit contract caps its own
/// output at 4 MiB (model_cli encode budget); the runner must be able to parse
/// up to that exact boundary — everything the worker can legally emit.
/// Raw model output and tool arguments must still use `parse`.
pub const MAX_WORKER_OUTPUT_JSON_BYTES: usize = 4_194_304 + 2;
pub fn parse_worker_output(input: &str) -> Result<JsonValue, String> {
    Parser::bounded(input, MAX_WORKER_OUTPUT_JSON_BYTES)?.parse()
}

#[cfg(test)]
mod tests;
