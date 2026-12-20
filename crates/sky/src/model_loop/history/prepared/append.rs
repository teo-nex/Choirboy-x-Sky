// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Publish prepared messages and update the read index after admission.

use super::*;

struct PendingRead {
    msg_idx: usize,
    call_id: String,
    res_esc_len: usize,
    text_val_range: Option<(usize, usize)>,
    meta: PreparedReadMeta,
}

pub(in crate::model_loop::history) fn append_prepared_history(
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    prepared: PreparedTurn<'_>,
    budget: usize,
    projected_len: usize,
    notices: &mut BudgetNotices,
) -> Result<(), &'static str> {
    let (base_len, old_count) = {
        let cache = ensure_len_cache(committed, notices)?;
        if cache.canonical_len > budget {
            return Err(CONTEXT_LIMIT);
        }
        (cache.canonical_len, cache.msg_count)
    };

    let mut tool_calls_arr = Vec::with_capacity(turn.tool_calls.len());
    for (call, args_canonical) in turn.tool_calls.iter().zip(prepared.args_canonical) {
        let func_obj = JsonValue::Object(vec![
            ("name".to_string(), JsonValue::String(call.name.clone())),
            ("arguments".to_string(), JsonValue::String(args_canonical)),
        ]);
        let tc_obj = JsonValue::Object(vec![
            ("id".to_string(), JsonValue::String(call.id.clone())),
            (
                "type".to_string(),
                JsonValue::String("function".to_string()),
            ),
            ("function".to_string(), func_obj),
        ]);
        tool_calls_arr.push(tc_obj);
    }

    let assistant_content = match &turn.content {
        Some(c) => JsonValue::String(c.clone()),
        None => JsonValue::Null,
    };

    let mut assistant_msg = JsonValue::Object(vec![
        (
            "role".to_string(),
            JsonValue::String("assistant".to_string()),
        ),
        ("content".to_string(), assistant_content),
        ("tool_calls".to_string(), JsonValue::Array(tool_calls_arr)),
    ]);

    if let Some(reasoning) = prepared.reasoning
        && let JsonValue::Object(fields) = &mut assistant_msg
    {
        fields.push((
            "reasoning_content".to_string(),
            JsonValue::String(reasoning.into_owned()),
        ));
    }

    let mut tool_msgs = Vec::with_capacity(prepared.results.len());
    let mut pending_meta = Vec::with_capacity(prepared.results.len());
    let first_tool_msg_idx = old_count + 1;

    for (offset, (call, res)) in turn.tool_calls.iter().zip(prepared.results).enumerate() {
        let tool_msg = JsonValue::Object(vec![
            ("role".to_string(), JsonValue::String("tool".to_string())),
            (
                "tool_call_id".to_string(),
                JsonValue::String(call.id.clone()),
            ),
            ("content".to_string(), JsonValue::String(res.res_canonical)),
        ]);
        tool_msgs.push(tool_msg);
        if let Some(meta) = res.read_meta {
            pending_meta.push(PendingRead {
                msg_idx: first_tool_msg_idx + offset,
                call_id: call.id.clone(),
                res_esc_len: res.res_esc_len,
                text_val_range: res.text_val_range,
                meta,
            });
        }
    }

    // Exact canonical length of the constructed array: `PreparedTurn` measured
    // every fixed schema key and every serialized argument/result string in its
    // single bounded pass, so combining `base_len + comma + assistant_len +
    // tools_len` avoids rescanning the newly built suffix a second time while
    // keeping the exact CONTEXT_LIMIT and PROTOCOL_ERROR invariants.
    let actual_len = base_len
        .checked_add(usize::from(old_count > 0))
        .and_then(|t| t.checked_add(prepared.assistant_len))
        .and_then(|t| t.checked_add(prepared.tools_len))
        .filter(|&t| t <= budget)
        .ok_or(CONTEXT_LIMIT)?;
    if actual_len != projected_len {
        return Err(PROTOCOL_ERROR);
    }

    let JsonValue::Array(messages) = committed else {
        return Err(CONTEXT_LIMIT);
    };
    messages.push(assistant_msg);
    messages.extend(tool_msgs);
    let new_count = messages.len();

    if let Some(cache) = &mut notices.cache {
        cache.msg_count = new_count;
        cache.canonical_len = actual_len;
        if cache.reads_hydrated {
            for read in pending_meta {
                cache.record_read(read);
            }
        }
    }
    Ok(())
}

impl HistoryCache {
    fn record_read(&mut self, read: PendingRead) {
        let PendingRead {
            msg_idx,
            call_id,
            res_esc_len,
            text_val_range,
            meta,
        } = read;
        let (orig_text_len, path_label) = match meta {
            PreparedReadMeta::Literal {
                meta,
                text,
                path_label,
            } => {
                let len = text.len();
                self.insert_read_page(msg_idx, call_id.clone(), meta, text);
                if len <= COMPACT_MIN_TEXT_BYTES {
                    return;
                }
                (len, path_label)
            }
            PreparedReadMeta::CompactableOnly {
                orig_text_len,
                path_label,
            } => (orig_text_len, path_label),
            PreparedReadMeta::Reference { target_id } => {
                self.read_refs
                    .entry(target_id)
                    .or_default()
                    .push(ReadRefEntry {
                        msg_idx,
                        text_val_range,
                        old_content_esc_len: res_esc_len,
                    });
                return;
            }
        };
        self.compactable_reads.push(CompactableRead {
            msg_idx,
            call_id,
            orig_text_len,
            path_label,
            text_val_range,
            old_content_esc_len: res_esc_len,
        });
    }
}
