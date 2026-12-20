// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

fn rich_json() -> JsonValue {
    JsonValue::Object(vec![
        ("plain".into(), JsonValue::String("text é😀".into())),
        (
            "escaped".into(),
            JsonValue::String("quote\" slash\\ line\n\u{0000}".into()),
        ),
        (
            "nested".into(),
            JsonValue::Array(vec![
                JsonValue::Null,
                JsonValue::Bool(true),
                JsonValue::Number("-12.50".into()),
                JsonValue::Object(vec![(
                    "key".into(),
                    JsonValue::String("value\t Привет".into()),
                )]),
            ]),
        ),
    ])
}

fn tool_call(index: u64, id: &str, arguments: JsonValue) -> crate::stream_turn::ToolCall {
    crate::stream_turn::ToolCall {
        index,
        id: id.into(),
        name: "code_test".into(),
        arguments,
    }
}

fn turn_with(
    content: Option<String>,
    reasoning: Option<String>,
    tool_calls: Vec<crate::stream_turn::ToolCall>,
) -> one_turn::Outcome {
    one_turn::Outcome {
        rejected_tool_turn: None,
        content,
        reasoning_content: reasoning,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        tool_results: vec![JsonValue::Null; tool_calls.len()],
        tool_calls,
        error: None,
    }
}

fn sample_committed() -> Vec<JsonValue> {
    vec![
        JsonValue::Array(vec![]),
        JsonValue::Array(vec![JsonValue::Object(vec![
            ("role".into(), JsonValue::String("user".into())),
            ("content".into(), JsonValue::String("task".into())),
        ])]),
        JsonValue::Array(vec![
            JsonValue::Object(vec![
                ("role".into(), JsonValue::String("system".into())),
                (
                    "content".into(),
                    JsonValue::String("sys\n\t\u{0000} café 😀".into()),
                ),
            ]),
            JsonValue::Object(vec![
                ("role".into(), JsonValue::String("user".into())),
                ("content".into(), JsonValue::String("x".repeat(500))),
                ("meta".into(), rich_json()),
            ]),
            JsonValue::Object(vec![
                ("role".into(), JsonValue::String("assistant".into())),
                ("content".into(), JsonValue::Null),
                ("tool_calls".into(), JsonValue::Array(vec![])),
            ]),
        ]),
    ]
}

fn sample_turns() -> Vec<(one_turn::Outcome, Vec<JsonValue>)> {
    let one = tool_call(0, "call-é\"", rich_json());
    let two = tool_call(
        1,
        "second\n",
        JsonValue::Array(vec![
            JsonValue::String("arg😀".into()),
            JsonValue::Bool(false),
        ]),
    );
    let long_reasoning = format!("{}{}", "r".repeat(COMMITTED_REASONING_MAX_BYTES), "tail😀");
    vec![
        (
            turn_with(Some("ordinary text é😀".into()), None, vec![]),
            vec![],
        ),
        (turn_with(None, None, vec![one.clone()]), vec![rich_json()]),
        (
            turn_with(
                Some("".into()),
                Some("".into()),
                vec![one.clone(), two.clone()],
            ),
            vec![
                rich_json(),
                JsonValue::Array(vec![JsonValue::String("result\u{0000}".into())]),
            ],
        ),
        (
            turn_with(
                Some("content \"quoted\" \\ \n\u{0001} café😀".into()),
                Some(long_reasoning),
                vec![one, two],
            ),
            vec![JsonValue::Null, rich_json()],
        ),
    ]
}

// Clone-based oracle for the implementation being replaced, including its
// already-present projected pre-measurement and post-construction canonical
// budget check. The oracle intentionally clones; production must not.
fn legacy_append(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    results: &[JsonValue],
    budget: usize,
) -> Result<(JsonValue, usize), &'static str> {
    let projected_len = projected_pair_len(committed, turn, results, budget)?;

    let mut tool_calls_arr = Vec::with_capacity(turn.tool_calls.len());
    for call in &turn.tool_calls {
        let args_canonical = json::stringify(&call.arguments);
        let func_obj = JsonValue::Object(vec![
            ("name".to_string(), JsonValue::String(call.name.clone())),
            ("arguments".to_string(), JsonValue::String(args_canonical)),
        ]);
        tool_calls_arr.push(JsonValue::Object(vec![
            ("id".to_string(), JsonValue::String(call.id.clone())),
            (
                "type".to_string(),
                JsonValue::String("function".to_string()),
            ),
            ("function".to_string(), func_obj),
        ]));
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
    if let Some(reasoning) = &turn.reasoning_content
        && let JsonValue::Object(fields) = &mut assistant_msg
    {
        fields.push((
            "reasoning_content".to_string(),
            JsonValue::String(committed_reasoning(reasoning).into_owned()),
        ));
    }

    let mut candidate_msgs = match committed {
        JsonValue::Array(arr) => arr.clone(),
        _ => Vec::new(),
    };
    candidate_msgs.push(assistant_msg);
    for (call, projected) in turn.tool_calls.iter().zip(results) {
        candidate_msgs.push(JsonValue::Object(vec![
            ("role".to_string(), JsonValue::String("tool".to_string())),
            (
                "tool_call_id".to_string(),
                JsonValue::String(call.id.clone()),
            ),
            (
                "content".to_string(),
                JsonValue::String(json::stringify(projected)),
            ),
        ]));
    }
    let candidate = JsonValue::Array(candidate_msgs);
    canonical_json_len(&candidate, 0, budget)?;
    Ok((candidate, projected_len))
}

fn assert_same_append_behavior(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    results: &[JsonValue],
    budget: usize,
) {
    let legacy = legacy_append(committed, turn, results, budget);
    let projected = projected_pair_len(committed, turn, results, budget);
    let original = committed.clone();
    let mut actual = committed.clone();
    let optimized = projected.and_then(|projected_len| {
        append_projected_history(&mut actual, turn, results.to_vec(), budget, projected_len)
    });

    match (legacy, optimized) {
        (Ok((expected, projected_len)), Ok(())) => {
            assert_eq!(
                actual, expected,
                "constructed history diverged at budget {budget}"
            );
            assert_eq!(
                canonical_json_len(&actual, 0, budget),
                Ok(projected_len),
                "post-construction length diverged from projection at budget {budget}",
            );
        }
        (Err(legacy_error), Err(optimized_error)) => {
            assert_eq!(
                legacy_error, optimized_error,
                "error kind diverged at budget {budget}"
            );
            assert_eq!(
                actual, original,
                "failed append did not restore committed history"
            );
        }
        (legacy_result, optimized_result) => {
            panic!(
                "legacy/optimized outcome divergence at budget {budget}: {legacy_result:?} vs {optimized_result:?}"
            )
        }
    }
}

#[test]
fn append_accounting_matches_clone_based_legacy_at_exact_budget_boundaries() {
    for committed in sample_committed() {
        for (turn, results) in sample_turns() {
            let loose = 192_000;
            let baseline = projected_pair_len(&committed, &turn, &results, loose);
            let mut budgets = vec![0, 1, 2, loose];
            if let Ok(len) = baseline {
                budgets.extend([len / 2, len.saturating_sub(1), len, len + 1]);
            }
            for budget in budgets {
                assert_same_append_behavior(&committed, &turn, &results, budget);
            }
        }
    }
}

#[test]
fn append_accounting_handles_deep_values_and_nonarray_failclosed() {
    fn nested(depth: usize) -> JsonValue {
        let mut value = JsonValue::String("leaf".into());
        for _ in 0..depth {
            value = JsonValue::Array(vec![value]);
        }
        value
    }

    let committed = JsonValue::Array(vec![]);
    for depth in [0, 60, 63, 64, 65, 80] {
        let call = tool_call(0, "deep", nested(depth));
        let turn = turn_with(None, None, vec![call]);
        let results = vec![nested(depth)];
        for budget in [1_000, 192_000] {
            assert_same_append_behavior(&committed, &turn, &results, budget);
        }
    }

    let turn = turn_with(None, None, vec![]);
    let mut nonarray = JsonValue::Object(vec![("role".into(), JsonValue::String("user".into()))]);
    let before = nonarray.clone();
    assert_eq!(
        append_projected_history(&mut nonarray, &turn, vec![], 192_000, 0),
        Err(CONTEXT_LIMIT),
    );
    assert_eq!(nonarray, before);

    // The production caller never invokes the helper after a failed
    // projection. Exercise the restoration path directly anyway: both a
    // post-construction budget failure and an intentionally inconsistent
    // projected length must leave the moved-out committed history intact.
    let committed_with_items = sample_committed().pop().unwrap();
    let loose_projected = projected_pair_len(&committed_with_items, &turn, &[], 192_000).unwrap();
    let mut restored = committed_with_items.clone();
    assert_eq!(
        append_projected_history(
            &mut restored,
            &turn,
            vec![],
            loose_projected - 1,
            loose_projected
        ),
        Err(CONTEXT_LIMIT),
    );
    assert_eq!(restored, committed_with_items);
    assert_eq!(
        append_projected_history(&mut restored, &turn, vec![], 192_000, loose_projected - 1),
        Err(PROTOCOL_ERROR),
    );
    assert_eq!(restored, committed_with_items);
}
