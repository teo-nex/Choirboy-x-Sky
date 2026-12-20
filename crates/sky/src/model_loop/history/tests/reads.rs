// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

fn read_turn(id: &str, start: u64, file_sha: &str) -> one_turn::Outcome {
    let text = format!("{start}: {}", "x".repeat(1000));
    let arguments = json::parse(&format!(r#"{{"path":"src.txt","start":{start}}}"#)).unwrap();
    let result = json::parse(&format!(
        r#"{{"id":"{id}","ok":true,"path":"src.txt","sha256":"{file_sha}","truncated":false,"revision":"{}","text":"{text}"}}"#,
        "b".repeat(64),
    )).unwrap();
    one_turn::Outcome {
        content: None,
        reasoning_content: None,
        rejected_tool_turn: None,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        error: None,
        tool_calls: vec![crate::stream_turn::ToolCall {
            index: 0,
            id: id.into(),
            name: "code_read".into(),
            arguments,
        }],
        tool_results: vec![result],
    }
}

#[test]
fn four_identical_read_turns_stop_but_progress_resets_the_count() {
    let hash = "a".repeat(64);
    let mut turns: Vec<_> = (0..4)
        .map(|id| read_turn(&id.to_string(), 1, &hash))
        .collect();
    assert!(!stalled_on_read(&turns[..3]));
    assert!(stalled_on_read(&turns));
    turns[1] = read_turn("other-page", 2, &hash);
    assert!(!stalled_on_read(&turns));
    turns[1] = read_turn("changed-file", 1, &"b".repeat(64));
    assert!(!stalled_on_read(&turns));
    turns[1].tool_calls[0].name = "code_write".into();
    assert!(!stalled_on_read(&turns));
}

#[test]
fn repeated_document_literal() {
    let hash = "a".repeat(64);
    let policy = crate::model_economy::Policy::parse(&json::parse(
        &r#"{"documents":[{"path":"src.txt","sha256":"HASH","compressed":"advisory summary"}]}"#.replace("HASH",&hash)).unwrap()).unwrap();
    let mut history = JsonValue::Array(vec![]);
    for id in ["first", "second"] {
        let mut turn = read_turn(id, 1, &hash);
        turn.tool_calls[0].arguments = json::parse(r#"{"path":"src.txt"}"#).unwrap();
        assert!(matches!(
            commit_validated_tool_turn(
                &mut BudgetNotices::default(),
                &mut history,
                &turn,
                &[],
                192000,
                Deadline::Unlimited,
                &AtomicBool::new(false)
            ),
            Ok(ToolTurn::Continue)
        ));
    }
    let mut wire = policy.project(&history, &[]);
    crate::model_wire::render_in_place(&mut wire);
    let raw = json::stringify(&wire);
    assert!(raw.contains("Use that result for the page text."));
    assert!(
        raw.contains(&"x".repeat(1000)),
        "second successful read never exposed the literal"
    );
}

#[test]
fn only_repeated_read_pages_reference_the_first_literal_and_keep_audit_receipts() {
    let sha = "a".repeat(64);
    let first = read_turn("one", 1, &sha);
    let history = candidate(&JsonValue::Array(vec![]), &first, &[]);
    let mut repeat = read_turn("two", 1, &sha);
    let same = read_turn("three", 1, &sha);
    repeat.tool_calls.extend(same.tool_calls);
    repeat.tool_results.extend(same.tool_results);
    let results = project_history_results(&history, &repeat, &[], 192000).unwrap();
    for (public, raw) in results.iter().zip(&repeat.tool_results) {
        assert!(
            public
                .get("text")
                .unwrap()
                .as_str()
                .unwrap()
                .starts_with("Same file page as earlier code_read \"one\".")
        );
        assert!(raw.get("text").unwrap().as_str().unwrap().len() > 1000);
        assert_eq!(public.get("sha256"), raw.get("sha256"));
    }
    let compact = candidate(&history, &repeat, &[]);
    assert_eq!(
        history_pair_len(&history, &repeat, &[], 192000),
        Ok(json::stringify(&compact).len())
    );
    let changed = read_turn("four", 1, &"c".repeat(64));
    let later_range = read_turn("five", 2, &sha);
    for turn in [&changed, &later_range] {
        let result = project_history_results(&compact, turn, &[], 192000).unwrap();
        assert_eq!(result[0].get("text"), turn.tool_results[0].get("text"));
    }
    let same_batch =
        project_history_results(&JsonValue::Array(vec![]), &repeat, &[], 192000).unwrap();
    assert_eq!(
        same_batch[0].get("text"),
        repeat.tool_results[0].get("text")
    );
    assert!(
        same_batch[1]
            .get("text")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("\"two\"")
    );
}

#[test]
fn implicit_and_explicit_first_line_reference_the_same_read() {
    let sha = "a".repeat(64);
    let mut first = read_turn("one", 1, &sha);
    first.tool_calls[0].arguments = json::parse(r#"{"path":"src.txt"}"#).unwrap();
    let history = candidate(&JsonValue::Array(vec![]), &first, &[]);
    let repeat = read_turn("two", 1, &sha);
    let results = project_history_results(&history, &repeat, &[], 192000).unwrap();
    assert!(
        results[0]
            .get("text")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with(REPEATED_READ_PREFIX)
    );
    assert_eq!(
        repeat.tool_results[0].get("text"),
        first.tool_results[0].get("text")
    );
}

#[test]
fn optional_budget_notice_yields_to_the_next_tool_result() {
    let mut history = json::parse(r#"[{"role":"user","content":"task"}]"#).unwrap();
    let turn = read_turn("one", 1, &"a".repeat(64));
    let results = project_history_results(&history, &turn, &[], 192_000).unwrap();
    let budget = projected_pair_len(&history, &turn, &results, 192_000).unwrap();
    let limits = Limits {
        max_turns: 32,
        max_tool_calls: 96,
        max_context_bytes: budget,
    };
    let mut notices = BudgetNotices::default();
    append_budget_notice(&mut history, &limits, 16, 16, &mut notices);
    assert_eq!(notices.indices, [1]);
    assert_eq!(
        commit_validated_tool_turn(
            &mut notices,
            &mut history,
            &turn,
            &[],
            budget,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Ok(ToolTurn::Continue)
    );
    assert!(notices.indices.is_empty());
    assert_eq!(history.as_array().unwrap().len(), 3);
}

#[test]
fn compaction_invalidates_older_duplicate_page_references() {
    let hash = "a".repeat(64);
    let mut history = JsonValue::Array(Vec::new());
    let mut notices = BudgetNotices::default();
    for name in ["first", "repeat"] {
        commit_validated_tool_turn(
            &mut notices,
            &mut history,
            &read_turn(name, 1, &hash),
            &[],
            10_000,
            Deadline::Unlimited,
            &AtomicBool::new(false),
        )
        .unwrap();
    }
    assert!(json::stringify(&history).contains(REPEATED_READ_PREFIX));
    let next = read_turn("another", 20, &hash);
    let results = project_history_results(&history, &next, &[], 10_000).unwrap();
    let limit = projected_pair_len(&history, &next, &results, 10_000).unwrap() - 1;
    commit_validated_tool_turn(
        &mut notices,
        &mut history,
        &next,
        &[],
        limit,
        Deadline::Unlimited,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!json::stringify(&history).contains(REPEATED_READ_PREFIX));
    assert!(json::stringify(&history).contains("re-read the required range"));
}

#[test]
fn compacts_oldest_code_read_when_next_turn_exceeds_context_budget() {
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let sha_c = "c".repeat(64);
    let first = read_turn("read_1", 1, &sha_a);
    let second = read_turn("read_2", 100, &sha_b);
    let third = read_turn("read_3", 200, &sha_c);

    // Fit two reads comfortably, but make three reads exceed the budget.
    let mut history = JsonValue::Array(vec![]);
    let budget = 3_500;
    assert_eq!(
        commit_validated_tool_turn(
            &mut BudgetNotices::default(),
            &mut history,
            &first,
            &[],
            budget,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Ok(ToolTurn::Continue),
    );
    assert_eq!(
        commit_validated_tool_turn(
            &mut BudgetNotices::default(),
            &mut history,
            &second,
            &[],
            budget,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Ok(ToolTurn::Continue),
    );
    // Fast path: neither read was compacted while within budget.
    let before_third = json::stringify(&history);
    assert!(!before_third.contains(COMPACTED_READ_PREFIX));

    // Third read triggers compaction of the oldest read and succeeds within budget.
    assert_eq!(
        commit_validated_tool_turn(
            &mut BudgetNotices::default(),
            &mut history,
            &third,
            &[],
            budget,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Ok(ToolTurn::Continue),
    );
    let after_third = json::stringify(&history);
    assert!(after_third.len() <= budget);
    assert!(after_third.contains(COMPACTED_READ_PREFIX));
    // Re-reading the first page later must NOT point to the compacted stub.
    let reread = read_turn("read_4", 1, &sha_a);
    let projected = project_history_results(&history, &reread, &[], 192_000).unwrap();
    assert_eq!(projected[0].get("text"), reread.tool_results[0].get("text"));
}

#[test]
fn compaction_leaves_history_unchanged_if_still_over_budget() {
    let sha_a = "a".repeat(64);
    let first = read_turn("read_1", 1, &sha_a);
    let mut history = JsonValue::Array(vec![]);
    assert_eq!(
        commit_validated_tool_turn(
            &mut BudgetNotices::default(),
            &mut history,
            &first,
            &[],
            4_000,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Ok(ToolTurn::Continue),
    );
    let snapshot = history.clone();
    // Tiny budget cannot fit the new turn even if the older read were compacted.
    let second = read_turn("read_2", 200, &"b".repeat(64));
    assert_eq!(
        commit_validated_tool_turn(
            &mut BudgetNotices::default(),
            &mut history,
            &second,
            &[],
            500,
            Deadline::Unlimited,
            &AtomicBool::new(false)
        ),
        Err(CONTEXT_LIMIT),
    );
    assert_eq!(history, snapshot);
}
