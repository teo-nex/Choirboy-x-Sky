// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

// The pre-optimization measurement: deep-clone committed, append the
// partial into the clone when possible, then measure the clone. Kept as
// the oracle proving the by-reference arithmetic is byte-exact.
fn legacy_correction_measure(
    committed: &JsonValue,
    partial: Option<&JsonValue>,
    budget: usize,
) -> Result<(usize, usize), &'static str> {
    let mut pending = committed.clone();
    if let Some(p) = partial
        && let JsonValue::Array(items) = &mut pending
    {
        items.push(p.clone());
    }
    let len = canonical_json_len(&pending, 0, budget)?;
    let count = match &pending {
        JsonValue::Array(a) => a.len(),
        _ => 0,
    };
    Ok((len, count))
}

fn sample_partial() -> JsonValue {
    JsonValue::Object(vec![
        ("role".into(), JsonValue::String("assistant".into())),
        (
            "content".into(),
            JsonValue::String("partial \"quoted\" é😀 \u{0001}".into()),
        ),
        (
            "reasoning_content".into(),
            JsonValue::String("tail\nreasoning".into()),
        ),
    ])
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
                    JsonValue::String("sys\n\t\u{0000} café".into()),
                ),
            ]),
            JsonValue::Object(vec![
                ("role".into(), JsonValue::String("user".into())),
                ("content".into(), JsonValue::String("x".repeat(500))),
            ]),
            JsonValue::Object(vec![
                ("role".into(), JsonValue::String("assistant".into())),
                ("content".into(), JsonValue::Null),
                ("tool_calls".into(), JsonValue::Array(vec![])),
            ]),
        ]),
        // Never produced by the loop; the legacy quirk is pinned anyway.
        JsonValue::Object(vec![("role".into(), JsonValue::String("user".into()))]),
    ]
}

#[test]
fn correction_measure_matches_clone_based_legacy_exactly() {
    let partial = sample_partial();
    for committed in sample_committed() {
        for partial_arg in [None, Some(&partial)] {
            // Loose budget: exact value and element count must agree.
            assert_eq!(
                correction_committed_len(&committed, partial_arg, 192000),
                legacy_correction_measure(&committed, partial_arg, 192000),
                "loose budget divergence"
            );
            // Tight budgets: scan the boundary so both sides cross
            // CONTEXT_LIMIT at exactly the same byte.
            if let Ok((len, _)) = legacy_correction_measure(&committed, partial_arg, 192000) {
                for budget in [len, len + 1] {
                    assert_eq!(
                        correction_committed_len(&committed, partial_arg, budget),
                        legacy_correction_measure(&committed, partial_arg, budget),
                        "boundary budget {budget} divergence"
                    );
                }
                if len > 0 {
                    assert_eq!(
                        correction_committed_len(&committed, partial_arg, len - 1),
                        legacy_correction_measure(&committed, partial_arg, len - 1),
                        "below-boundary divergence"
                    );
                    assert_eq!(
                        correction_committed_len(&committed, partial_arg, len - 1),
                        Err(CONTEXT_LIMIT),
                    );
                }
            }
        }
    }
}

#[test]
fn correction_measure_matches_constructed_array_wire_length() {
    // The invariant the enforcement relies on: when the accounting says
    // the correction fits, the actual constructed array's canonical length
    // equals the accounted total exactly.
    let partial = sample_partial();
    let feedback = JsonValue::Object(vec![
        ("role".into(), JsonValue::String("user".into())),
        ("content".into(), JsonValue::String("feedback text".into())),
    ]);
    for committed in sample_committed() {
        // The constructed-array invariant only applies when committed is
        // an array, which the loop invariant guarantees; the non-array
        // fixture exists above only to pin the legacy measurement quirk.
        if !matches!(committed, JsonValue::Array(_)) {
            continue;
        }
        for partial_arg in [None, Some(&partial)] {
            let budget = 192000;
            let Ok((committed_len, old_count)) =
                correction_committed_len(&committed, partial_arg, budget)
            else {
                continue;
            };
            let feedback_len = canonical_json_len(&feedback, 0, budget).unwrap();
            let sep_len = if old_count > 0 { 1usize } else { 0usize };
            let total = committed_len + sep_len + feedback_len;
            if total > budget {
                continue;
            }
            // Construct exactly as the loop does: committed items, then
            // the partial when committed is an array, then the feedback.
            let mut items = match &committed {
                JsonValue::Array(arr) => arr.clone(),
                _ => Vec::new(),
            };
            if matches!(committed, JsonValue::Array(_))
                && let Some(p) = partial_arg
            {
                items.push(p.clone());
            }
            items.push(feedback.clone());
            let final_len = canonical_json_len(&JsonValue::Array(items), 0, budget).unwrap();
            assert_eq!(
                final_len, total,
                "constructed wire length diverged from accounting"
            );
        }
    }
}
