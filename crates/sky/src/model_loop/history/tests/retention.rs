// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn memory_retention_compacted_pages_and_refs_reclaim_across_generations() {
    // Sound lifecycle test (adversarial-audit.md): keep the newest generation live,
    // probe superseded compacted ReadPageMeta allocations via Weak pointers, mix
    // permanent short reads with 70 generations of compacted large reads + references,
    // and verify bounded cache cardinality + byte-exact oracle parity.
    let cancel = AtomicBool::new(false);
    let budget = 24_000;
    let mut history = initial_history();
    let mut notices = BudgetNotices::default();
    let mut leg_history = initial_history();
    let mut leg_indices = Vec::new();

    // Permanent short read (<= 256 B) that must remain live forever.
    let (cs, rs) = make_read_call(0, "perm_short", "short.rs", 1, &"f".repeat(64), "tiny\n");
    let short_turn = one_turn::Outcome {
        content: None,
        reasoning_content: None,
        rejected_tool_turn: None,
        finish_reason: Some("tool_calls".into()),
        usage: None,
        error: None,
        tool_calls: vec![cs],
        tool_results: vec![rs],
    };
    commit_validated_tool_turn(
        &mut notices,
        &mut history,
        &short_turn,
        &[],
        budget,
        Deadline::Unlimited,
        &cancel,
    )
    .unwrap();
    legacy_commit_tool_turn(&mut leg_indices, &mut leg_history, &short_turn, &[], budget).unwrap();

    let mut early_probes: Vec<std::sync::Weak<ReadPageMeta>> = Vec::new();
    for g in 0..70 {
        // Alternating large read + occasional duplicate reference to the immediately prior read.
        let turn = make_read_batch_turn(g, 1, 24, 3);
        let ro = commit_validated_tool_turn(
            &mut notices,
            &mut history,
            &turn,
            &[],
            budget,
            Deadline::Unlimited,
            &cancel,
        );
        let rl = legacy_commit_tool_turn(&mut leg_indices, &mut leg_history, &turn, &[], budget);
        assert_eq!(ro, rl, "generation {g} outcome diverged");
        assert_cache_matches_history(&notices, &history);

        if g < 5
            && let Some(cache) = &notices.cache
            && let Some(last_idx) = history.as_array().unwrap().len().checked_sub(1)
            && let Some(arc) = cache.page_by_msg.get(&last_idx)
        {
            early_probes.push(Arc::downgrade(arc));
        }
    }

    // Keep newest generation explicitly live while inspecting weak probes.
    let cache = notices.cache.as_ref().expect("cache must be live");
    assert!(
        !early_probes.is_empty(),
        "must have captured weak probes on early reads"
    );
    for (i, probe) in early_probes.iter().enumerate() {
        assert!(
            probe.upgrade().is_none(),
            "superseded compacted ReadPageMeta #{i} remained pinned in HistoryCache"
        );
    }
    // Cache cardinality must stay bounded by live uncompacted reads (well below 70 generations).
    assert!(
        cache.page_index.len() <= 20,
        "page_index leaked across generations: {}",
        cache.page_index.len()
    );
    assert!(
        cache.compactable_reads.len() <= 20,
        "compactable_reads leaked across generations: {}",
        cache.compactable_reads.len()
    );
    assert!(
        cache.read_refs.len() <= 20,
        "read_refs leaked across generations: {}",
        cache.read_refs.len()
    );
    // Permanent short read is still present and discoverable.
    assert!(cache.page_by_msg.contains_key(&3));
    std::hint::black_box(&notices);

    // Positive control: final history is byte-for-byte identical to the cold oracle.
    assert_eq!(history, leg_history);
}

#[test]
fn append_feedback_tracked_matches_legacy_and_keeps_cache_synced() {
    let mut history = initial_history();
    let mut notices = BudgetNotices::default();
    let cancel = AtomicBool::new(false);
    let t0 = make_read_batch_turn(0, 1, 10, 0);
    commit_validated_tool_turn(
        &mut notices,
        &mut history,
        &t0,
        &[],
        192_000,
        Deadline::Unlimited,
        &cancel,
    )
    .unwrap();
    assert_cache_matches_history(&notices, &history);

    let partial = JsonValue::Object(vec![
        ("role".into(), JsonValue::String("assistant".into())),
        ("content".into(), JsonValue::String("partial \"é\"".into())),
    ]);
    let feedback = JsonValue::Object(vec![
        ("role".into(), JsonValue::String("user".into())),
        ("content".into(), JsonValue::String("retry cleanly".into())),
    ]);
    let (used, count) = correction_committed_len(&history, Some(&partial), 192_000).unwrap();
    let exact = used + usize::from(count > 0) + canonical_json_len(&feedback, 0, 192_000).unwrap();

    // One byte short -> atomic CONTEXT_LIMIT, history & cache untouched.
    let before = history.clone();
    assert_eq!(
        append_feedback_tracked(
            &mut notices,
            &mut history,
            Some(partial.clone()),
            feedback.clone(),
            exact - 1,
        ),
        Err(CONTEXT_LIMIT)
    );
    assert_eq!(history, before);
    assert_cache_matches_history(&notices, &history);

    // Exact boundary -> succeeds and updates cache accurately.
    append_feedback_tracked(&mut notices, &mut history, Some(partial), feedback, exact).unwrap();
    assert_cache_matches_history(&notices, &history);
    assert_eq!(notices.cache.as_ref().unwrap().canonical_len, exact);
}

#[test]
fn commit_projected_tool_turn_matches_commit_validated_tool_turn_for_reads_and_verify() {
    let cancel = AtomicBool::new(false);
    let checks = vec!["qa".into()];
    let hash = "a".repeat(64);
    let capability = json::stringify(&JsonValue::String(
        crate::checks::LOCAL_CHECK_CAPABILITY.into(),
    ));
    let make_verify_turn = |id: &str, passed: bool, complete: bool| {
        let receipt = json::parse(&format!(
            r#"{{"id":"{id}","ok":true,"revision":"{hash}","capability":{capability},"checks":[{{"contract_digest":"{hash}","operator_sha256":"{hash}","revision":"{hash}","id":"qa","effective_argv":["python3","-c","pass"],"capability":{capability},"passed":{passed},"command":{{"exit_code":{},"timed_out":false,"wall_seconds":0.1,"stdout":"failure trace\n","stderr":"","output_truncated":false}}}}]}}"#,
            if passed { 0 } else { 1 }
        ))
        .unwrap();
        let args = if complete {
            json::parse(r#"{"complete":true}"#).unwrap()
        } else {
            json::parse("{}").unwrap()
        };
        one_turn::Outcome {
            rejected_tool_turn: None,
            content: Some("checking".into()),
            reasoning_content: None,
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![crate::stream_turn::ToolCall {
                index: 0,
                id: id.into(),
                name: "code_verify".into(),
                arguments: args,
            }],
            tool_results: vec![receipt],
        }
    };

    let turns = vec![
        make_read_batch_turn(0, 2, 12, 0),
        make_verify_turn("v_fail", false, false),
        make_read_batch_turn(1, 2, 12, 2),
        make_verify_turn("v_pass", true, true),
    ];

    let mut h_val = initial_history();
    let mut n_val = BudgetNotices::default();
    let mut h_proj = initial_history();
    let mut n_proj = BudgetNotices::default();

    for turn in &turns {
        let complete = crate::model_completion::verified(turn, &checks);
        let r_budget = receipt_budget(complete, 192_000);
        let projected: Vec<JsonValue> = turn
            .tool_calls
            .iter()
            .zip(&turn.tool_results)
            .map(|(c, r)| crate::model_tool_result::project(c, r, &checks, r_budget).unwrap())
            .collect();

        let res_val = commit_validated_tool_turn(
            &mut n_val,
            &mut h_val,
            turn,
            &checks,
            192_000,
            Deadline::Unlimited,
            &cancel,
        );
        let res_proj = commit_projected_tool_turn(
            &mut n_proj,
            &mut h_proj,
            turn,
            projected,
            complete,
            CommitLimits {
                budget: 192_000,
                deadline: Deadline::Unlimited,
                cancel: &cancel,
            },
        );
        assert_eq!(res_proj, res_val);
        assert_eq!(h_proj, h_val);
        assert_cache_matches_history(&n_proj, &h_proj);
    }
}
