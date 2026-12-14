// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

// Verbatim pre-optimization (d1074a8) reference oracle for differential
// equivalence, adversarial auditing, and before-vs-after timing comparison.
#[derive(Eq, Hash, PartialEq)]
struct LegacyReadPage {
    path: String,
    range: [Option<String>; 3],
    sha256: String,
    truncated: bool,
    next: Option<String>,
    text: String,
}

impl LegacyReadPage {
    fn from_result(args: &JsonValue, result: &JsonValue) -> Option<Self> {
        if result.get("ok")?.as_bool() != Some(true) {
            return None;
        }
        let text = result.get("text")?.as_str()?;
        if text.starts_with(REPEATED_READ_PREFIX) || text.starts_with(COMPACTED_READ_PREFIX) {
            return None;
        }
        let mut range = ["start", "end", "cursor"].map(|key| args.get(key).map(json::stringify));
        if range[0].is_none() && range[2].is_none() {
            range[0] = Some("1".into());
        }
        Some(Self {
            path: result.get("path")?.as_str()?.into(),
            range,
            sha256: result.get("sha256")?.as_str()?.into(),
            truncated: result.get("truncated")?.as_bool()?,
            next: result
                .get("next")
                .and_then(JsonValue::as_str)
                .map(str::to_owned),
            text: text.into(),
        })
    }
}

fn legacy_previous_read_pages(history: &JsonValue) -> HashMap<LegacyReadPage, String> {
    let mut pages = HashMap::new();
    let mut reads = HashMap::new();
    for message in history.as_array().into_iter().flatten() {
        match message.get("role").and_then(JsonValue::as_str) {
            Some("assistant") => {
                reads.clear();
                let calls = message.get("tool_calls").and_then(JsonValue::as_array);
                for call in calls.into_iter().flatten() {
                    let Some(id) = call.get("id").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    let Some(function) = call.get("function") else {
                        continue;
                    };
                    if function.get("name").and_then(JsonValue::as_str) == Some("code_read")
                        && let Some(args) = function.get("arguments").and_then(JsonValue::as_str)
                    {
                        reads.insert(id, args);
                    }
                }
            }
            Some("tool") => {
                let Some(id) = message.get("tool_call_id").and_then(JsonValue::as_str) else {
                    continue;
                };
                let Some(args) = reads.remove(id).and_then(|raw| json::parse(raw).ok()) else {
                    continue;
                };
                let Some(content) = message.get("content").and_then(JsonValue::as_str) else {
                    continue;
                };
                let Ok(result) = json::parse(content) else {
                    continue;
                };
                if let Some(page) = LegacyReadPage::from_result(&args, &result) {
                    pages.entry(page).or_insert_with(|| id.to_owned());
                }
            }
            _ => reads.clear(),
        }
    }
    pages
}

fn legacy_project_history_results(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
) -> Result<Vec<JsonValue>, &'static str> {
    let mut pages = if turn.tool_calls.iter().any(|call| call.name == "code_read") {
        legacy_previous_read_pages(committed)
    } else {
        HashMap::new()
    };
    turn.tool_results
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let call = turn.tool_calls.get(index).ok_or(CONTEXT_LIMIT)?;
            let mut result = crate::model_tool_result::project(call, raw, public_checks, budget)?;
            if call.name == "code_read"
                && let Some(page) = LegacyReadPage::from_result(&call.arguments, &result)
            {
                if let Some(id) = pages.get(&page) {
                    let id = json::stringify(&JsonValue::String(id.clone()));
                    let reference = format!("{REPEATED_READ_PREFIX}{id}{REPEATED_READ_SUFFIX}");
                    if escaped_str_len(&reference, budget)? < escaped_str_len(&page.text, budget)?
                        && let JsonValue::Object(fields) = &mut result
                        && let Some((_, value)) = fields.iter_mut().find(|(key, _)| key == "text")
                    {
                        *value = JsonValue::String(reference);
                    }
                } else {
                    pages.insert(page, call.id.clone());
                }
            }
            Ok(result)
        })
        .collect()
}

fn legacy_invalidate_read_references(messages: &mut [JsonValue], id: &str) {
    let quoted = json::stringify(&JsonValue::String(id.to_owned()));
    let reference = format!("{REPEATED_READ_PREFIX}{quoted}{REPEATED_READ_SUFFIX}");
    for message in messages {
        if message.get("role").and_then(JsonValue::as_str) != Some("tool") {
            continue;
        }
        let JsonValue::Object(fields) = message else {
            continue;
        };
        let Some((_, JsonValue::String(content))) = fields.iter_mut().find(|(k, _)| k == "content")
        else {
            continue;
        };
        if !content.contains(REPEATED_READ_PREFIX) {
            continue;
        }
        let Ok(JsonValue::Object(mut result)) = json::parse(content) else {
            continue;
        };
        let Some((_, value)) = result.iter_mut().find(|(k, _)| k == "text") else {
            continue;
        };
        if value.as_str() == Some(&reference) {
            *value = JsonValue::String(format!(
                "{COMPACTED_READ_PREFIX}(referenced page); re-read the required range."
            ));
            *content = json::stringify(&JsonValue::Object(result));
        }
    }
}

pub(super) fn legacy_projected_pair_len(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    results: &[JsonValue],
    budget: usize,
) -> Result<usize, &'static str> {
    let mut total = canonical_json_len(committed, 0, budget)?;
    let old_count = match committed {
        JsonValue::Array(a) => a.len(),
        _ => return Err(CONTEXT_LIMIT),
    };
    let mut assistant_len: usize = 51;
    if let Some(c) = &turn.content {
        let esc = escaped_str_len(c, budget)?;
        assistant_len = assistant_len.checked_sub(4).ok_or(CONTEXT_LIMIT)?;
        assistant_len = assistant_len.checked_add(esc).ok_or(CONTEXT_LIMIT)?;
    }
    if let Some(reasoning) = &turn.reasoning_content {
        let committed = committed_reasoning(reasoning);
        assistant_len = assistant_len
            .checked_add(",\"reasoning_content\":".len())
            .ok_or(CONTEXT_LIMIT)?
            .checked_add(escaped_str_len(committed.as_ref(), budget)?)
            .ok_or(CONTEXT_LIMIT)?;
    }
    let n_calls = turn.tool_calls.len();
    if n_calls > 0 {
        assistant_len = assistant_len
            .checked_add(n_calls - 1)
            .ok_or(CONTEXT_LIMIT)?;
    }
    for call in &turn.tool_calls {
        let id_len = escaped_str_len(&call.id, budget)?;
        let name_len = escaped_str_len(&call.name, budget)?;
        let args_esc = canonical_string_len(&call.arguments, budget)?;
        let call_len = 59usize
            .checked_add(id_len)
            .and_then(|l| l.checked_add(name_len))
            .and_then(|l| l.checked_add(args_esc))
            .ok_or(CONTEXT_LIMIT)?;
        assistant_len = assistant_len.checked_add(call_len).ok_or(CONTEXT_LIMIT)?;
        if assistant_len > budget {
            return Err(CONTEXT_LIMIT);
        }
    }
    if old_count > 0 {
        total = total.checked_add(1).ok_or(CONTEXT_LIMIT)?;
    }
    total = total.checked_add(assistant_len).ok_or(CONTEXT_LIMIT)?;
    if total > budget {
        return Err(CONTEXT_LIMIT);
    }
    for (i, projected) in results.iter().enumerate() {
        total = total.checked_add(1).ok_or(CONTEXT_LIMIT)?;
        let call = turn.tool_calls.get(i).ok_or(CONTEXT_LIMIT)?;
        let id_len = escaped_str_len(&call.id, budget)?;
        let res_esc = canonical_string_len(projected, budget)?;
        let tool_len = 42usize
            .checked_add(id_len)
            .and_then(|l| l.checked_add(res_esc))
            .ok_or(CONTEXT_LIMIT)?;
        total = total.checked_add(tool_len).ok_or(CONTEXT_LIMIT)?;
        if total > budget {
            return Err(CONTEXT_LIMIT);
        }
    }
    Ok(total)
}

fn legacy_compact_older_read_history(
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    results: &[JsonValue],
    budget: usize,
    notice_indices: &mut Vec<usize>,
) -> Option<usize> {
    let mut protected_ids: HashSet<String> = HashSet::new();
    for res in results {
        if let Some(text) = res.get("text").and_then(JsonValue::as_str)
            && let Some(id) = parse_repeated_read_target(text)
        {
            protected_ids.insert(id);
        }
    }
    let mut candidate = committed.clone();
    if !notice_indices.is_empty() {
        let JsonValue::Array(messages) = &mut candidate else {
            return None;
        };
        for &idx in notice_indices.iter().rev() {
            messages.remove(idx);
        }
        if let Ok(len) = legacy_projected_pair_len(&candidate, turn, results, budget) {
            notice_indices.clear();
            *committed = candidate;
            return Some(len);
        }
    }
    let msg_count = match &candidate {
        JsonValue::Array(messages) => messages.len(),
        _ => return None,
    };
    let mut read_ids: HashSet<String> = HashSet::new();
    for idx in 0..msg_count {
        let mut did_compact = false;
        if let JsonValue::Array(messages) = &mut candidate {
            let role = messages[idx]
                .get("role")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            if role == "assistant" {
                read_ids.clear();
                if let Some(calls) = messages[idx]
                    .get("tool_calls")
                    .and_then(JsonValue::as_array)
                {
                    for call in calls {
                        let is_read = call
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(JsonValue::as_str)
                            == Some("code_read");
                        if is_read && let Some(id) = call.get("id").and_then(JsonValue::as_str) {
                            read_ids.insert(id.to_owned());
                        }
                    }
                }
                continue;
            }
            if role != "tool" {
                read_ids.clear();
                continue;
            }
            let Some(call_id) = messages[idx]
                .get("tool_call_id")
                .and_then(JsonValue::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            if !read_ids.remove(&call_id) || protected_ids.contains(&call_id) {
                continue;
            }
            let Some(old_content) = messages[idx]
                .get("content")
                .and_then(JsonValue::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            let Ok(mut parsed) = json::parse(&old_content) else {
                continue;
            };
            if parsed.get("ok").and_then(JsonValue::as_bool) != Some(true) {
                continue;
            }
            let Some(orig_text) = parsed.get("text").and_then(JsonValue::as_str) else {
                continue;
            };
            if orig_text.len() <= COMPACT_MIN_TEXT_BYTES
                || orig_text.starts_with(REPEATED_READ_PREFIX)
                || orig_text.starts_with(COMPACTED_READ_PREFIX)
            {
                continue;
            }
            let orig_bytes = orig_text.len();
            let path_label = parsed
                .get("path")
                .and_then(JsonValue::as_str)
                .map(|p| json::stringify(&JsonValue::String(p.to_owned())))
                .unwrap_or_else(|| "\"file\"".to_owned());
            let stub = format!(
                "{COMPACTED_READ_PREFIX}({orig_bytes} bytes for {path_label}) to fit context budget; re-read a specific line range if needed."
            );
            if stub.len() >= orig_bytes {
                continue;
            }
            if let JsonValue::Object(fields) = &mut parsed {
                if let Some((_, value)) = fields.iter_mut().find(|(k, _)| k == "text") {
                    *value = JsonValue::String(stub);
                } else {
                    continue;
                }
            } else {
                continue;
            }
            let new_content = json::stringify(&parsed);
            if new_content.len() >= old_content.len() {
                continue;
            }
            if let JsonValue::Object(fields) = &mut messages[idx]
                && let Some((_, value)) = fields.iter_mut().find(|(k, _)| k == "content")
            {
                *value = JsonValue::String(new_content);
            }
            legacy_invalidate_read_references(&mut messages[idx + 1..], &call_id);
            did_compact = true;
        }
        if did_compact && let Ok(len) = legacy_projected_pair_len(&candidate, turn, results, budget)
        {
            notice_indices.clear();
            *committed = candidate;
            return Some(len);
        }
    }
    None
}

pub(super) fn legacy_commit_tool_turn(
    notice_indices: &mut Vec<usize>,
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    checks: &[String],
    budget: usize,
) -> Result<ToolTurn, &'static str> {
    let complete = crate::model_completion::verified(turn, checks);
    let results =
        legacy_project_history_results(committed, turn, checks, receipt_budget(complete, budget))?;
    let len = match legacy_projected_pair_len(committed, turn, &results, budget) {
        Ok(len) => len,
        Err(CONTEXT_LIMIT) if !complete => {
            match legacy_compact_older_read_history(
                committed,
                turn,
                &results,
                budget,
                notice_indices,
            ) {
                Some(len) => len,
                None => return Err(CONTEXT_LIMIT),
            }
        }
        Err(CONTEXT_LIMIT) => {
            return Ok(ToolTurn::Verified {
                history_retained: false,
            });
        }
        Err(error) => return Err(error),
    };
    let mut tool_calls_arr = Vec::with_capacity(turn.tool_calls.len());
    for call in &turn.tool_calls {
        tool_calls_arr.push(JsonValue::Object(vec![
            ("id".into(), JsonValue::String(call.id.clone())),
            ("type".into(), JsonValue::String("function".into())),
            (
                "function".into(),
                JsonValue::Object(vec![
                    ("name".into(), JsonValue::String(call.name.clone())),
                    (
                        "arguments".into(),
                        JsonValue::String(json::stringify(&call.arguments)),
                    ),
                ]),
            ),
        ]));
    }
    let mut assistant_msg = JsonValue::Object(vec![
        ("role".into(), JsonValue::String("assistant".into())),
        (
            "content".into(),
            turn.content
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        ),
        ("tool_calls".into(), JsonValue::Array(tool_calls_arr)),
    ]);
    if let Some(reasoning) = &turn.reasoning_content
        && let JsonValue::Object(fields) = &mut assistant_msg
    {
        fields.push((
            "reasoning_content".into(),
            JsonValue::String(committed_reasoning(reasoning).into_owned()),
        ));
    }
    let mut tool_msgs = Vec::with_capacity(results.len());
    for (call, projected) in turn.tool_calls.iter().zip(results) {
        tool_msgs.push(JsonValue::Object(vec![
            ("role".into(), JsonValue::String("tool".into())),
            ("tool_call_id".into(), JsonValue::String(call.id.clone())),
            (
                "content".into(),
                JsonValue::String(json::stringify(&projected)),
            ),
        ]));
    }
    let JsonValue::Array(messages) = committed else {
        return Err(CONTEXT_LIMIT);
    };
    let old_count = messages.len();
    messages.push(assistant_msg);
    messages.extend(tool_msgs);
    let actual_len = canonical_json_len(committed, 0, budget);
    match actual_len {
        Ok(actual) if actual == len => Ok(if complete {
            ToolTurn::Verified {
                history_retained: true,
            }
        } else {
            ToolTurn::Continue
        }),
        Ok(_) => {
            if let JsonValue::Array(msgs) = committed {
                msgs.truncate(old_count);
            }
            Err(PROTOCOL_ERROR)
        }
        Err(e) => {
            if let JsonValue::Array(msgs) = committed {
                msgs.truncate(old_count);
            }
            if e == CONTEXT_LIMIT && complete {
                Ok(ToolTurn::Verified {
                    history_retained: false,
                })
            } else {
                Err(e)
            }
        }
    }
}
