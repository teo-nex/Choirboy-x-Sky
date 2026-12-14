// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

pub(super) fn realistic_source_page(seed: usize, lines: usize) -> String {
    let mut s = String::with_capacity(lines * 64);
    for l in 0..lines {
        s.push_str(&format!(
            "{}: fn compute_{seed}_{l}(x: &str) -> &str {{ /* café */ \"val\\\\{l}\" }}\n",
            seed * 100 + l + 1
        ));
    }
    s
}

pub(super) fn make_read_call(
    index: u64,
    id: &str,
    path: &str,
    start: u64,
    sha: &str,
    text: &str,
) -> (crate::stream_turn::ToolCall, JsonValue) {
    let call = crate::stream_turn::ToolCall {
        index,
        id: id.to_string(),
        name: "code_read".to_string(),
        arguments: JsonValue::Object(vec![
            ("path".into(), JsonValue::String(path.into())),
            ("start".into(), JsonValue::Number(start.to_string())),
        ]),
    };
    let result = JsonValue::Object(vec![
        ("id".into(), JsonValue::String(id.into())),
        ("ok".into(), JsonValue::Bool(true)),
        ("path".into(), JsonValue::String(path.into())),
        ("sha256".into(), JsonValue::String(sha.into())),
        ("truncated".into(), JsonValue::Bool(false)),
        ("revision".into(), JsonValue::String("b".repeat(64))),
        ("text".into(), JsonValue::String(text.into())),
    ]);
    (call, result)
}

pub(super) fn make_read_batch_turn(
    turn_idx: usize,
    calls_per_turn: usize,
    lines: usize,
    repeat_every: usize,
) -> one_turn::Outcome {
    let mut calls = Vec::with_capacity(calls_per_turn);
    let mut results = Vec::with_capacity(calls_per_turn);
    for c in 0..calls_per_turn {
        let seq = turn_idx * calls_per_turn + c;
        let (page_seed, path, start, sha) =
            if repeat_every > 0 && seq > 0 && seq.is_multiple_of(repeat_every) {
                let prev = seq - repeat_every;
                (
                    prev,
                    format!("src/mod_{}.rs", prev % 16),
                    (prev as u64) * 50 + 1,
                    format!("{:064x}", prev + 1),
                )
            } else {
                (
                    seq,
                    format!("src/mod_{}.rs", seq % 16),
                    (seq as u64) * 50 + 1,
                    format!("{:064x}", seq + 1),
                )
            };
        let text = realistic_source_page(page_seed, lines);
        let (call, res) =
            make_read_call(c as u64, &format!("call_{seq}"), &path, start, &sha, &text);
        calls.push(call);
        results.push(res);
    }
    one_turn::Outcome {
        content: Some(format!("Inspecting module batch {turn_idx}.")),
        reasoning_content: Some(format!(
            "Step {turn_idx}: checking callers and invariants.\n"
        )),
        rejected_tool_turn: None,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        error: None,
        tool_calls: calls,
        tool_results: results,
    }
}

pub(super) fn initial_history() -> JsonValue {
    JsonValue::Array(vec![
        JsonValue::Object(vec![
            ("role".into(), JsonValue::String("system".into())),
            (
                "content".into(),
                JsonValue::String("System workflow.\n".repeat(80)),
            ),
        ]),
        JsonValue::Object(vec![
            ("role".into(), JsonValue::String("user".into())),
            (
                "content".into(),
                JsonValue::String("Optimize the module.\n".repeat(20)),
            ),
        ]),
    ])
}

pub(super) fn assert_cache_matches_history(notices: &BudgetNotices, history: &JsonValue) {
    if let Some(cache) = &notices.cache {
        let arr = history.as_array().expect("cached history must be array");
        assert_eq!(cache.msg_count, arr.len(), "cache msg_count drift");
        let fresh_len = canonical_json_len(history, 0, usize::MAX).unwrap();
        assert_eq!(cache.canonical_len, fresh_len, "cache canonical_len drift");
    }
}

pub(super) fn candidate(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    checks: &[String],
) -> JsonValue {
    let mut items = committed.as_array().unwrap().to_vec();
    let calls = turn
        .tool_calls
        .iter()
        .map(|c| {
            JsonValue::Object(vec![
                ("id".into(), JsonValue::String(c.id.clone())),
                ("type".into(), JsonValue::String("function".into())),
                (
                    "function".into(),
                    JsonValue::Object(vec![
                        ("name".into(), JsonValue::String(c.name.clone())),
                        (
                            "arguments".into(),
                            JsonValue::String(json::stringify(&c.arguments)),
                        ),
                    ]),
                ),
            ])
        })
        .collect();
    let mut assistant = vec![
        ("role".into(), JsonValue::String("assistant".into())),
        (
            "content".into(),
            turn.content
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        ),
        ("tool_calls".into(), JsonValue::Array(calls)),
    ];
    if let Some(reasoning) = &turn.reasoning_content {
        assistant.push((
            "reasoning_content".into(),
            JsonValue::String(committed_reasoning(reasoning).into_owned()),
        ));
    }
    items.push(JsonValue::Object(assistant));
    let results = project_history_results(committed, turn, checks, 192000).unwrap();
    for (call, result) in turn.tool_calls.iter().zip(results) {
        items.push(JsonValue::Object(vec![
            ("role".into(), JsonValue::String("tool".into())),
            ("tool_call_id".into(), JsonValue::String(call.id.clone())),
            (
                "content".into(),
                JsonValue::String(json::stringify(&result)),
            ),
        ]));
    }
    JsonValue::Array(items)
}
