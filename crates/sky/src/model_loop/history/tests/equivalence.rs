// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn incremental_session_and_compaction_match_legacy_oracle_byte_for_byte() {
    let cancel = AtomicBool::new(false);
    let budget = 24_000;
    let limits = Limits {
        max_turns: 24,
        max_tool_calls: 64,
        max_context_bytes: budget,
    };

    let mut opt_hist = initial_history();
    let mut opt_notices = BudgetNotices::default();
    let mut leg_hist = initial_history();
    let mut leg_notices_stage = 0u8;
    let mut leg_notice_indices: Vec<usize> = Vec::new();
    let mut used = 0usize;

    for t in 0..20 {
        // Mix unique reads, repeated reads, protected-reference compaction, and tight budgets.
        let turn = make_read_batch_turn(t, 2, 22, 5);
        let opt_res = commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &turn,
            &[],
            budget,
            Deadline::Unlimited,
            &cancel,
        );
        let leg_res =
            legacy_commit_tool_turn(&mut leg_notice_indices, &mut leg_hist, &turn, &[], budget);
        assert_eq!(opt_res, leg_res, "turn {t} outcome diverged");
        assert_eq!(opt_hist, leg_hist, "turn {t} history bytes diverged");
        assert_eq!(
            opt_notices.indices, leg_notice_indices,
            "turn {t} notice indices diverged"
        );
        assert_cache_matches_history(&opt_notices, &opt_hist);

        used += turn.tool_calls.len();
        append_budget_notice(&mut opt_hist, &limits, t + 1, used, &mut opt_notices);
        let mut leg_wrap = BudgetNotices {
            stage: leg_notices_stage,
            indices: leg_notice_indices.clone(),
            cache: None,
        };
        append_budget_notice(&mut leg_hist, &limits, t + 1, used, &mut leg_wrap);
        leg_notices_stage = leg_wrap.stage;
        leg_notice_indices = leg_wrap.indices;

        assert_eq!(opt_hist, leg_hist, "turn {t} post-notice history diverged");
        assert_eq!(opt_notices.indices, leg_notice_indices);
        assert_cache_matches_history(&opt_notices, &opt_hist);
    }

    // Also test cold-hydrated parity on the final history with a repeated read of an early
    // compacted page AND a still-live page.
    let mut cold_notices = BudgetNotices {
        stage: opt_notices.stage,
        indices: opt_notices.indices.clone(),
        cache: None,
    };
    let mut cold_hist = opt_hist.clone();
    let probe_turn = make_read_batch_turn(19, 1, 22, 0);
    let r_warm = commit_validated_tool_turn(
        &mut opt_notices,
        &mut opt_hist,
        &probe_turn,
        &[],
        budget,
        Deadline::Unlimited,
        &cancel,
    );
    let r_cold = commit_validated_tool_turn(
        &mut cold_notices,
        &mut cold_hist,
        &probe_turn,
        &[],
        budget,
        Deadline::Unlimited,
        &cancel,
    );
    let r_leg = legacy_commit_tool_turn(
        &mut leg_notice_indices,
        &mut leg_hist,
        &probe_turn,
        &[],
        budget,
    );
    assert_eq!(r_warm, r_leg);
    assert_eq!(r_cold, r_leg);
    assert_eq!(opt_hist, leg_hist);
    assert_eq!(cold_hist, leg_hist);
    assert_cache_matches_history(&opt_notices, &opt_hist);
    assert_cache_matches_history(&cold_notices, &cold_hist);
}

#[test]
fn adversarial_duplicate_literal_in_resumed_history_promotes_second_copy_on_compaction() {
    // Resumed history containing TWO un-deduplicated literal copies of the same page ("r1", "r2").
    // When "r1" is compacted, a subsequent read of the same page must reference "r2", matching legacy.
    let sha = "a".repeat(64);
    let page_text = format!("1: {}", "z".repeat(800));
    let make_pair = |id: &str, text: &str| {
        let assistant = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("assistant".into())),
            ("content".into(), JsonValue::Null),
            (
                "tool_calls".into(),
                JsonValue::Array(vec![JsonValue::Object(vec![
                    ("id".into(), JsonValue::String(id.into())),
                    ("type".into(), JsonValue::String("function".into())),
                    (
                        "function".into(),
                        JsonValue::Object(vec![
                            ("name".into(), JsonValue::String("code_read".into())),
                            (
                                "arguments".into(),
                                JsonValue::String(r#"{"path":"dup.rs","start":1}"#.into()),
                            ),
                        ]),
                    ),
                ])]),
            ),
        ]);
        // Intentionally non-canonical whitespace & unsorted keys to exercise cold fallback too.
        let raw_content = format!(
            r#"{{ "text": "{}", "ok": true, "path": "dup.rs", "id": "{id}", "sha256": "{sha}", "truncated": false, "revision": "{}" }}"#,
            text,
            "b".repeat(64)
        );
        let tool = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("tool".into())),
            ("tool_call_id".into(), JsonValue::String(id.into())),
            ("content".into(), JsonValue::String(raw_content)),
        ]);
        (assistant, tool)
    };
    let (a1, t1) = make_pair("r1", &page_text);
    let (a2, t2) = make_pair("r2", &page_text);
    let base = JsonValue::Array(vec![a1, t1, a2, t2]);

    let (call_other, res_other) = make_read_call(
        0,
        "r3",
        "other.rs",
        1,
        &"c".repeat(64),
        &format!("1: {}", "q".repeat(750)),
    );
    let trigger_turn = one_turn::Outcome {
        content: None,
        reasoning_content: None,
        rejected_tool_turn: None,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        error: None,
        tool_calls: vec![call_other],
        tool_results: vec![res_other],
    };
    // Budget tight enough to compact ONLY "r1" (~700B freed for ~1225B turn) while keeping "r2" literal.
    let base_len = canonical_json_len(&base, 0, usize::MAX).unwrap();
    let tight_budget = base_len + 700;

    let mut opt_hist = base.clone();
    let mut opt_notices = BudgetNotices::default();
    let mut leg_hist = base;
    let mut leg_indices = Vec::new();
    let cancel = AtomicBool::new(false);

    assert_eq!(
        commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &trigger_turn,
            &[],
            tight_budget,
            Deadline::Unlimited,
            &cancel,
        ),
        legacy_commit_tool_turn(
            &mut leg_indices,
            &mut leg_hist,
            &trigger_turn,
            &[],
            tight_budget,
        )
    );
    assert_eq!(opt_hist, leg_hist);
    assert_cache_matches_history(&opt_notices, &opt_hist);

    // Next turn re-reads dup.rs: must deduplicate to "r2" (NOT "r1" and NOT literal!).
    let (call_reread, res_reread) = make_read_call(0, "r4", "dup.rs", 1, &sha, &page_text);
    let reread_turn = one_turn::Outcome {
        content: None,
        reasoning_content: None,
        rejected_tool_turn: None,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        error: None,
        tool_calls: vec![call_reread],
        tool_results: vec![res_reread],
    };
    assert_eq!(
        commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &reread_turn,
            &[],
            192_000,
            Deadline::Unlimited,
            &cancel,
        ),
        legacy_commit_tool_turn(&mut leg_indices, &mut leg_hist, &reread_turn, &[], 192_000)
    );
    assert_eq!(opt_hist, leg_hist);
    let last_content = opt_hist
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .get("content")
        .and_then(JsonValue::as_str)
        .unwrap();
    assert!(
        last_content.contains(r#"Same file page as earlier code_read \"r2\"."#),
        "expected deduplication against surviving literal r2, got: {last_content}"
    );
}
