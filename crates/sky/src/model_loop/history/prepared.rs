// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Serialize each tool exchange once and account for its exact wire size.

use super::*;

mod append;
pub(super) use append::append_prepared_history;

enum PreparedReadMeta {
    Literal {
        meta: ReadPageMeta,
        text: String,
        path_label: String,
    },
    CompactableOnly {
        orig_text_len: usize,
        path_label: String,
    },
    Reference {
        target_id: String,
    },
}

struct PreparedResult {
    res_canonical: String,
    res_esc_len: usize,
    text_val_range: Option<(usize, usize)>,
    read_meta: Option<PreparedReadMeta>,
}

/// Pre-serialized, pre-measured incoming turn constructed once per commit so
/// neither the fast path nor compaction ever serializes arguments/results
/// more than once.
pub(super) struct PreparedTurn<'a> {
    reasoning: Option<Cow<'a, str>>,
    args_canonical: Vec<String>,
    results: Vec<PreparedResult>,
    assistant_len: usize,
    tools_len: usize,
}

impl<'a> PreparedTurn<'a> {
    pub(super) fn from_projected(
        turn: &'a one_turn::Outcome,
        results: Vec<(JsonValue, Option<ReadPageMeta>)>,
        budget: usize,
    ) -> Result<Self, &'static str> {
        // Base object: {"role":"assistant","content":null,"tool_calls":[]} -> 51 bytes
        let mut assistant_len: usize = 51;
        if let Some(c) = &turn.content {
            let esc = escaped_str_len(c, budget)?;
            assistant_len = assistant_len.checked_sub(4).ok_or(CONTEXT_LIMIT)?;
            assistant_len = assistant_len.checked_add(esc).ok_or(CONTEXT_LIMIT)?;
        }
        let reasoning = if let Some(raw) = &turn.reasoning_content {
            let cr = committed_reasoning(raw);
            assistant_len = assistant_len
                .checked_add(",\"reasoning_content\":".len())
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(escaped_str_len(cr.as_ref(), budget)?)
                .ok_or(CONTEXT_LIMIT)?;
            Some(cr)
        } else {
            None
        };

        let n_calls = turn.tool_calls.len();
        if n_calls > 0 {
            assistant_len = assistant_len
                .checked_add(n_calls - 1)
                .ok_or(CONTEXT_LIMIT)?;
        }

        let mut args_canonical = Vec::with_capacity(n_calls);
        for call in &turn.tool_calls {
            let id_len = escaped_str_len(&call.id, budget)?;
            let name_len = escaped_str_len(&call.name, budget)?;
            let json::EncodedString {
                serialized,
                escaped_len: args_esc,
                ..
            } = json::stringify_as_escaped_string_bounded(&call.arguments, None, budget, 64)
                .ok_or(CONTEXT_LIMIT)?;

            let call_len = 59usize
                .checked_add(id_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(name_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(args_esc)
                .ok_or(CONTEXT_LIMIT)?;

            assistant_len = assistant_len.checked_add(call_len).ok_or(CONTEXT_LIMIT)?;
            if assistant_len > budget {
                return Err(CONTEXT_LIMIT);
            }
            args_canonical.push(serialized);
        }

        let mut tools_len: usize = 0;
        let mut prepared_results = Vec::with_capacity(results.len());
        for (i, (mut projected, literal_meta)) in results.into_iter().enumerate() {
            let call = turn.tool_calls.get(i).ok_or(CONTEXT_LIMIT)?;
            let id_len = escaped_str_len(&call.id, budget)?;

            let text_is_ref = projected
                .get("text")
                .and_then(JsonValue::as_str)
                .is_some_and(|t| t.starts_with(REPEATED_READ_PREFIX));
            let need_span = call.name == "code_read" || text_is_ref;

            let json::EncodedString {
                serialized: res_canonical,
                escaped_len: res_esc_len,
                field_span: text_val_range,
            } = json::stringify_as_escaped_string_bounded(
                &projected,
                need_span.then_some("text"),
                budget,
                64,
            )
            .ok_or(CONTEXT_LIMIT)?;

            let tool_len = 42usize
                .checked_add(id_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(res_esc_len)
                .ok_or(CONTEXT_LIMIT)?;

            tools_len = tools_len
                .checked_add(1)
                .and_then(|t| t.checked_add(tool_len))
                .ok_or(CONTEXT_LIMIT)?;
            if 2usize
                .checked_add(assistant_len)
                .and_then(|t| t.checked_add(tools_len))
                .is_none_or(|t| t > budget)
            {
                return Err(CONTEXT_LIMIT);
            }

            // Move the owned `text` String out of `projected` without cloning.
            let read_meta = if let Some(meta) = literal_meta {
                let path_label = json::stringify(&JsonValue::String(meta.path.clone()));
                let moved_text = if let JsonValue::Object(fields) = &mut projected
                    && let Some((_, JsonValue::String(s))) =
                        fields.iter_mut().find(|(k, _)| k == "text")
                {
                    std::mem::take(s)
                } else {
                    String::new()
                };
                Some(PreparedReadMeta::Literal {
                    meta,
                    text: moved_text,
                    path_label,
                })
            } else if let Some(text) = projected.get("text").and_then(JsonValue::as_str) {
                if let Some(target_id) = exact_canonical_reference(text) {
                    Some(PreparedReadMeta::Reference { target_id })
                } else if call.name == "code_read"
                    && projected.get("ok").and_then(JsonValue::as_bool) == Some(true)
                    && text.len() > COMPACT_MIN_TEXT_BYTES
                    && !text.starts_with(REPEATED_READ_PREFIX)
                    && !text.starts_with(COMPACTED_READ_PREFIX)
                {
                    let path_label = projected
                        .get("path")
                        .and_then(JsonValue::as_str)
                        .map(|p| json::stringify(&JsonValue::String(p.to_owned())))
                        .unwrap_or_else(|| "\"file\"".to_owned());
                    Some(PreparedReadMeta::CompactableOnly {
                        orig_text_len: text.len(),
                        path_label,
                    })
                } else {
                    None
                }
            } else {
                None
            };

            prepared_results.push(PreparedResult {
                res_canonical,
                res_esc_len,
                text_val_range,
                read_meta,
            });
        }

        Ok(Self {
            reasoning,
            args_canonical,
            results: prepared_results,
            assistant_len,
            tools_len,
        })
    }

    #[cfg(test)]
    pub(super) fn from_slices(
        turn: &'a one_turn::Outcome,
        results: &[JsonValue],
        budget: usize,
    ) -> Result<Self, &'static str> {
        let pairs = results.iter().cloned().map(|v| (v, None)).collect();
        Self::from_projected(turn, pairs, budget)
    }

    pub(super) fn total_for(
        &self,
        base_len: usize,
        old_count: usize,
        budget: usize,
    ) -> Result<usize, &'static str> {
        if base_len > budget {
            return Err(CONTEXT_LIMIT);
        }
        let comma = usize::from(old_count > 0);
        base_len
            .checked_add(comma)
            .and_then(|t| t.checked_add(self.assistant_len))
            .and_then(|t| t.checked_add(self.tools_len))
            .filter(|&t| t <= budget)
            .ok_or(CONTEXT_LIMIT)
    }
}
