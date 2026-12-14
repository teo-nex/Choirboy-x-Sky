// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;
#[cfg(test)]
mod exact_context_budget_tests {
    use super::*;
    #[test]
    fn canonical_string_size_matches_wire_for_source_and_unicode() {
        for text in [
            "plain source",
            "quotes\" and slash\\",
            "\n\r\t\u{0000}\u{0008}",
            "Привет 😀 é",
            "",
        ] {
            let v = JsonValue::Object(vec![("source".into(), JsonValue::String(text.repeat(200)))]);
            let expected = json::stringify(&JsonValue::String(json::stringify(&v))).len();
            assert_eq!(canonical_string_len(&v, expected), Ok(expected));
            assert_eq!(canonical_string_len(&v, expected - 1), Err(CONTEXT_LIMIT));
        }
    }
    #[test]
    fn ordinary_source_is_not_charged_twice() {
        let v = JsonValue::String("def f(): return 1; ".repeat(5000));
        let expected = json::stringify(&JsonValue::String(json::stringify(&v))).len();
        assert!(expected < 100000);
        assert_eq!(canonical_string_len(&v, 100000), Ok(expected));
        assert!(canonical_json_len(&v, 0, 100000).unwrap() * 2 > 100000);
    }
    #[test]
    fn escaping_and_oversize_still_obey_the_exact_limit() {
        let v = JsonValue::String("\u{0000}".repeat(20000));
        assert!(canonical_string_len(&v, 128000).is_err());
        let v = JsonValue::String("x".repeat(192001));
        assert_eq!(canonical_string_len(&v, 192000), Err(CONTEXT_LIMIT));
    }

    fn check_turn(passed: bool) -> one_turn::Outcome {
        let hash = "a".repeat(64);
        let capability = json::stringify(&JsonValue::String(
            crate::checks::LOCAL_CHECK_CAPABILITY.into(),
        ));
        let receipt = json::parse(&format!(r#"{{"id":"verify-1","ok":true,"revision":"{hash}","capability":{capability},"checks":[{{"contract_digest":"{hash}","operator_sha256":"{hash}","revision":"{hash}","id":"qa","effective_argv":["python3","-c","{}"],"capability":{capability},"passed":{passed},"command":{{"exit_code":{},"timed_out":false,"wall_seconds":0.1,"stdout":"assert expected 2, got 3\n","stderr":"","output_truncated":false}}}}]}}"#,
            "x".repeat(10000), if passed {0} else {1})).unwrap();
        one_turn::Outcome {
            rejected_tool_turn: None,
            content: Some("".into()),
            reasoning_content: Some("Original reasoning: Привет 😀 \"quoted\"\n".into()),
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![crate::stream_turn::ToolCall {
                index: 0,
                id: "verify-1".into(),
                name: "code_verify".into(),
                arguments: json::parse(r#"{"complete":true}"#).unwrap(),
            }],
            tool_results: vec![receipt],
        }
    }

    #[test]
    fn only_a_verified_submission_survives_full_model_history() {
        let checks = vec!["qa".into()];
        let budget = 32_000;
        let cancel = AtomicBool::new(false);
        let mut history = JsonValue::Array(vec![JsonValue::String("x".repeat(budget - 4))]);
        let original = history.clone();
        let mut turn = check_turn(true);
        assert!(
            crate::model_tool_result::validate(
                &turn.tool_calls[0],
                &turn.tool_results[0],
                &checks,
                budget
            )
            .is_ok()
        );
        let commit = |history: &mut JsonValue, turn: &one_turn::Outcome| {
            commit_validated_tool_turn(
                &mut BudgetNotices::default(),
                history,
                turn,
                &checks,
                budget,
                Deadline::Unlimited,
                &cancel,
            )
        };
        assert_eq!(
            commit(&mut history, &turn),
            Ok(ToolTurn::Verified {
                history_retained: false
            })
        );
        assert_eq!(history, original);
        assert_eq!(commit(&mut history, &check_turn(false)), Err(CONTEXT_LIMIT));

        turn.tool_calls[0].arguments = json::parse("{}").unwrap();
        assert_eq!(commit(&mut history, &turn), Err(CONTEXT_LIMIT));
        assert_eq!(history, original);
    }

    #[test]
    fn receipt_and_stop_errors_precede_verified_completion() {
        let checks = vec!["qa".into()];
        let turn = check_turn(true);
        let mut history = JsonValue::Array(vec![]);
        assert_eq!(
            commit_validated_tool_turn(
                &mut BudgetNotices::default(),
                &mut history,
                &turn,
                &checks,
                32_000,
                Deadline::Unlimited,
                &AtomicBool::new(true)
            ),
            Err(CANCELLED)
        );
        assert_eq!(
            commit_validated_tool_turn(
                &mut BudgetNotices::default(),
                &mut history,
                &turn,
                &checks,
                32_000,
                Deadline::At(Instant::now()),
                &AtomicBool::new(false)
            ),
            Err(DEADLINE_EXCEEDED)
        );
        let mut bad = check_turn(true);
        let raw = json::stringify(&bad.tool_results[0]).replacen(
            &format!(r#""revision":"{}""#, "a".repeat(64)),
            &format!(r#""revision":"{}""#, "b".repeat(64)),
            1,
        );
        bad.tool_results[0] = json::parse(&raw).unwrap();
        assert_eq!(
            commit_validated_tool_turn(
                &mut BudgetNotices::default(),
                &mut history,
                &bad,
                &checks,
                32_000,
                Deadline::Unlimited,
                &AtomicBool::new(false)
            ),
            Err(PROTOCOL_ERROR)
        );
    }

    fn candidate(committed: &JsonValue, turn: &one_turn::Outcome, checks: &[String]) -> JsonValue {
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

    #[test]
    fn near_cap_success_uses_projected_check_and_retains_the_full_receipt() {
        let turn = check_turn(true);
        let before = json::stringify(&turn.tool_results[0]);
        let committed = JsonValue::Array(vec![JsonValue::Object(vec![
            ("role".into(), JsonValue::String("user".into())),
            ("content".into(), JsonValue::String("x".repeat(189000))),
        ])]);
        let checks = vec!["qa".into()];
        let expected = json::stringify(&candidate(&committed, &turn, &checks)).len();
        assert!(expected < 192000);
        assert!(expected + before.len() > 192000);
        assert_eq!(
            history_pair_len(&committed, &turn, &checks, 192000),
            Ok(expected)
        );
        assert_eq!(
            history_pair_len(&committed, &turn, &checks, expected),
            Ok(expected)
        );
        assert_eq!(
            history_pair_len(&committed, &turn, &checks, expected - 1),
            Err(CONTEXT_LIMIT)
        );
        assert_eq!(json::stringify(&turn.tool_results[0]), before);
        assert!(crate::model_completion::verified(&turn, &checks));
    }

    #[test]
    fn reasoning_content_is_counted_including_empty_unicode_and_escaping() {
        let committed = JsonValue::Array(vec![]);
        let checks = vec!["qa".into()];
        for reasoning in [
            None,
            Some("".into()),
            Some("\u{0000}\n\tПривет 😀 \\\"".into()),
        ] {
            let mut turn = check_turn(true);
            turn.reasoning_content = reasoning;
            let expected = json::stringify(&candidate(&committed, &turn, &checks)).len();
            assert_eq!(
                history_pair_len(&committed, &turn, &checks, 192000),
                Ok(expected)
            );
        }
    }

    #[test]
    fn failed_check_diagnostics_are_counted_but_do_not_complete() {
        let turn = check_turn(false);
        let checks = vec!["qa".into()];
        let committed = JsonValue::Array(vec![]);
        let value = candidate(&committed, &turn, &checks);
        assert!(json::stringify(&value).contains("assert expected 2, got 3"));
        assert_eq!(
            history_pair_len(&committed, &turn, &checks, 192000),
            Ok(json::stringify(&value).len())
        );
        assert!(!crate::model_completion::verified(&turn, &checks));
    }

    #[test]
    fn malformed_raw_receipts_still_fail_before_history_admission() {
        let mut turn = check_turn(true);
        turn.tool_calls[0].id = "other".into();
        assert_eq!(
            history_pair_len(&JsonValue::Array(vec![]), &turn, &["qa".into()], 192000),
            Err(PROTOCOL_ERROR)
        );
    }

    #[test]
    fn oversized_reasoning_is_bounded_in_history_but_not_in_the_audit_turn() {
        let raw = "r".repeat(192000);
        let mut turn = check_turn(true);
        turn.reasoning_content = Some(raw.clone());
        let checks = ["qa".into()];
        let empty = JsonValue::Array(vec![]);
        let projected = candidate(&empty, &turn, &checks);
        let assistant = projected
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item.get("role").and_then(JsonValue::as_str) == Some("assistant"))
            .unwrap();
        let committed = assistant
            .get("reasoning_content")
            .and_then(JsonValue::as_str)
            .unwrap();
        let committed_wire_len = json::stringify(&JsonValue::String(committed.to_string())).len();
        assert_eq!(committed_wire_len, COMMITTED_REASONING_MAX_BYTES);
        assert!(committed.starts_with(REASONING_ELISION));
        assert_eq!(turn.reasoning_content.as_deref(), Some(raw.as_str()));
        assert_eq!(
            history_pair_len(&empty, &turn, &checks, 192000),
            Ok(json::stringify(&projected).len())
        );

        let unicode_raw = "😀".repeat(5000);
        let unicode = committed_reasoning(&unicode_raw);
        assert!(
            json::stringify(&JsonValue::String(unicode.to_string())).len()
                <= COMMITTED_REASONING_MAX_BYTES
        );
        assert!(unicode.ends_with('😀'));
        assert!(!unicode.contains('\u{fffd}'));

        let control_raw = "\u{0000}".repeat(5000);
        let controls = committed_reasoning(&control_raw);
        assert!(controls.len() < COMMITTED_REASONING_MAX_BYTES / 2);
        assert!(
            json::stringify(&JsonValue::String(controls.to_string())).len()
                <= COMMITTED_REASONING_MAX_BYTES
        );
    }
}

#[cfg(test)]
mod correction_accounting_tests {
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
}

#[cfg(test)]
mod history_append_accounting_tests {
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
        let mut nonarray =
            JsonValue::Object(vec![("role".into(), JsonValue::String("user".into()))]);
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
        let loose_projected =
            projected_pair_len(&committed_with_items, &turn, &[], 192_000).unwrap();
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
}

#[cfg(test)]
mod budget_notice_tests {
    use super::*;
    #[test]
    fn bounded_reminders_are_append_only_and_leave_short_runs_untouched() {
        let mut history = json::parse(r#"[{"role":"user","content":"task"}]"#).unwrap();
        let mut stage = BudgetNotices::default();
        let mut limits = Limits {
            max_turns: 32,
            max_tool_calls: 96,
            max_context_bytes: 4096,
        };
        let original = history.clone();
        append_budget_notice(&mut history, &limits, 5, 23, &mut stage);
        assert_eq!(history, original);
        append_budget_notice(&mut history, &limits, 6, 48, &mut stage);
        let first = history.clone();
        assert_eq!(first.as_array().unwrap().len(), 2);
        append_budget_notice(&mut history, &limits, 9, 60, &mut stage);
        assert_eq!(history, first);
        append_budget_notice(&mut history, &limits, 26, 70, &mut stage);
        assert_eq!(&history.as_array().unwrap()[..2], first.as_array().unwrap());
        limits.max_context_bytes = 16;
        let mut limited = original.clone();
        append_budget_notice(&mut limited, &limits, 29, 90, &mut BudgetNotices::default());
        assert_eq!(limited, original);
    }
}

#[cfg(test)]
mod incremental_history_equivalence_and_perf_tests {
    use super::*;
    use std::time::{Duration, Instant};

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
            let mut range =
                ["start", "end", "cursor"].map(|key| args.get(key).map(json::stringify));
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
                            && let Some(args) =
                                function.get("arguments").and_then(JsonValue::as_str)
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
                let mut result =
                    crate::model_tool_result::project(call, raw, public_checks, budget)?;
                if call.name == "code_read"
                    && let Some(page) = LegacyReadPage::from_result(&call.arguments, &result)
                {
                    if let Some(id) = pages.get(&page) {
                        let id = json::stringify(&JsonValue::String(id.clone()));
                        let reference = format!("{REPEATED_READ_PREFIX}{id}{REPEATED_READ_SUFFIX}");
                        if escaped_str_len(&reference, budget)?
                            < escaped_str_len(&page.text, budget)?
                            && let JsonValue::Object(fields) = &mut result
                            && let Some((_, value)) =
                                fields.iter_mut().find(|(key, _)| key == "text")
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
            let Some((_, JsonValue::String(content))) =
                fields.iter_mut().find(|(k, _)| k == "content")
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

    fn legacy_projected_pair_len(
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
                            if is_read && let Some(id) = call.get("id").and_then(JsonValue::as_str)
                            {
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
            if did_compact
                && let Ok(len) = legacy_projected_pair_len(&candidate, turn, results, budget)
            {
                notice_indices.clear();
                *committed = candidate;
                return Some(len);
            }
        }
        None
    }

    fn legacy_commit_tool_turn(
        notice_indices: &mut Vec<usize>,
        committed: &mut JsonValue,
        turn: &one_turn::Outcome,
        checks: &[String],
        budget: usize,
    ) -> Result<ToolTurn, &'static str> {
        let complete = crate::model_completion::verified(turn, checks);
        let results = legacy_project_history_results(
            committed,
            turn,
            checks,
            receipt_budget(complete, budget),
        )?;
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

    fn realistic_source_page(seed: usize, lines: usize) -> String {
        let mut s = String::with_capacity(lines * 64);
        for l in 0..lines {
            s.push_str(&format!(
                "{}: fn compute_{seed}_{l}(x: &str) -> &str {{ /* café */ \"val\\\\{l}\" }}\n",
                seed * 100 + l + 1
            ));
        }
        s
    }

    fn make_read_call(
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

    fn make_read_batch_turn(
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
                if repeat_every > 0 && seq > 0 && seq % repeat_every == 0 {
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

    fn initial_history() -> JsonValue {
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

    fn assert_cache_matches_history(notices: &BudgetNotices, history: &JsonValue) {
        if let Some(cache) = &notices.cache {
            let arr = history.as_array().expect("cached history must be array");
            assert_eq!(cache.msg_count, arr.len(), "cache msg_count drift");
            let fresh_len = canonical_json_len(history, 0, usize::MAX).unwrap();
            assert_eq!(cache.canonical_len, fresh_len, "cache canonical_len drift");
        }
    }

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

    #[test]
    fn adversarial_boundaries_min_bytes_out_of_order_ref_and_failed_batch_rollback() {
        let cancel = AtomicBool::new(false);

        // 1. Exact COMPACT_MIN_TEXT_BYTES (256 vs 257) boundary:
        //    256 bytes is NEVER compacted; 257 bytes IS compacted.
        let sha_short = "1".repeat(64);
        let sha_long = "2".repeat(64);
        let text_256 = "a".repeat(COMPACT_MIN_TEXT_BYTES);
        let text_257 = "b".repeat(COMPACT_MIN_TEXT_BYTES + 1);
        let (c1, r1) = make_read_call(0, "short256", "s.rs", 1, &sha_short, &text_256);
        let (c2, r2) = make_read_call(1, "long257", "l.rs", 1, &sha_long, &text_257);
        let first_turn = one_turn::Outcome {
            content: None,
            reasoning_content: None,
            rejected_tool_turn: None,
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![c1, c2],
            tool_results: vec![r1, r2],
        };
        let (c3, r3) = make_read_call(0, "next", "n.rs", 1, &"3".repeat(64), &"c".repeat(400));
        let next_turn = one_turn::Outcome {
            content: None,
            reasoning_content: None,
            rejected_tool_turn: None,
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![c3],
            tool_results: vec![r3],
        };

        let mut opt_hist = JsonValue::Array(vec![]);
        let mut opt_notices = BudgetNotices::default();
        let mut leg_hist = JsonValue::Array(vec![]);
        let mut leg_indices = Vec::new();
        commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &first_turn,
            &[],
            192_000,
            Deadline::Unlimited,
            &cancel,
        )
        .unwrap();
        legacy_commit_tool_turn(&mut leg_indices, &mut leg_hist, &first_turn, &[], 192_000)
            .unwrap();

        let full_next_len =
            legacy_projected_pair_len(&leg_hist, &next_turn, &next_turn.tool_results, 192_000)
                .unwrap();
        // Force compaction by shrinking budget 10 bytes below uncompacted total.
        let tight = full_next_len - 10;
        let r_opt = commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &next_turn,
            &[],
            tight,
            Deadline::Unlimited,
            &cancel,
        );
        let r_leg =
            legacy_commit_tool_turn(&mut leg_indices, &mut leg_hist, &next_turn, &[], tight);
        assert_eq!(r_opt, r_leg);
        assert_eq!(opt_hist, leg_hist);
        assert_cache_matches_history(&opt_notices, &opt_hist);
        // Verify short256 remained literal while long257 compacted.
        let msgs = opt_hist.as_array().unwrap();
        assert!(
            msgs[1]
                .get("content")
                .unwrap()
                .as_str()
                .unwrap()
                .contains(&text_256)
        );
        assert!(
            msgs[2]
                .get("content")
                .unwrap()
                .as_str()
                .unwrap()
                .contains(COMPACTED_READ_PREFIX)
        );

        // 2. Failed multi-read batch rollback MUST NOT pollute HistoryCache with uncommitted pages.
        let before_hist = opt_hist.clone();
        let (cb1, rb1) = make_read_call(0, "rb1", "ghost.rs", 1, &"9".repeat(64), &"g".repeat(600));
        let (cb2, rb2) = make_read_call(1, "rb2", "ghost.rs", 1, &"9".repeat(64), &"g".repeat(600));
        let doomed = one_turn::Outcome {
            content: None,
            reasoning_content: None,
            rejected_tool_turn: None,
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![cb1, cb2],
            tool_results: vec![rb1, rb2],
        };
        assert_eq!(
            commit_validated_tool_turn(
                &mut opt_notices,
                &mut opt_hist,
                &doomed,
                &[],
                400,
                Deadline::Unlimited,
                &cancel,
            ),
            Err(CONTEXT_LIMIT)
        );
        assert_eq!(opt_hist, before_hist);
        // Now commit the same ghost.rs page under a generous budget: must be literal (NOT referencing "rb1").
        let (cg, rg) = make_read_call(
            0,
            "real_g",
            "ghost.rs",
            1,
            &"9".repeat(64),
            &"g".repeat(600),
        );
        let real_turn = one_turn::Outcome {
            content: None,
            reasoning_content: None,
            rejected_tool_turn: None,
            finish_reason: Some("tool_calls".into()),
            usage: None,
            error: None,
            tool_calls: vec![cg],
            tool_results: vec![rg],
        };
        commit_validated_tool_turn(
            &mut opt_notices,
            &mut opt_hist,
            &real_turn,
            &[],
            192_000,
            Deadline::Unlimited,
            &cancel,
        )
        .unwrap();
        let last = opt_hist
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .get("content")
            .unwrap()
            .as_str()
            .unwrap();
        assert!(!last.contains(REPEATED_READ_PREFIX));
        assert!(last.contains(&"g".repeat(600)));

        // 3. Synthetic out-of-order reference (before target) must NOT be rewritten on compaction.
        let earlier_ref = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("tool".into())),
            ("tool_call_id".into(), JsonValue::String("early_ref".into())),
            (
                "content".into(),
                JsonValue::String(format!(
                    r#"{{"id":"early_ref","ok":true,"text":"{REPEATED_READ_PREFIX}\"target\"{REPEATED_READ_SUFFIX}"}}"#
                )),
            ),
        ]);
        let target_a = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("assistant".into())),
            ("content".into(), JsonValue::Null),
            (
                "tool_calls".into(),
                JsonValue::Array(vec![JsonValue::Object(vec![
                    ("id".into(), JsonValue::String("target".into())),
                    ("type".into(), JsonValue::String("function".into())),
                    (
                        "function".into(),
                        JsonValue::Object(vec![
                            ("name".into(), JsonValue::String("code_read".into())),
                            (
                                "arguments".into(),
                                JsonValue::String(r#"{"path":"t.rs","start":1}"#.into()),
                            ),
                        ]),
                    ),
                ])]),
            ),
        ]);
        let target_t = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("tool".into())),
            ("tool_call_id".into(), JsonValue::String("target".into())),
            (
                "content".into(),
                JsonValue::String(format!(
                    r#"{{"id":"target","ok":true,"path":"t.rs","revision":"{}","sha256":"{}","text":"{}","truncated":false}}"#,
                    "b".repeat(64),
                    "4".repeat(64),
                    "t".repeat(900),
                )),
            ),
        ]);
        let mut ooo_opt = JsonValue::Array(vec![earlier_ref, target_a, target_t]);
        let mut ooo_leg = ooo_opt.clone();
        let mut ooo_notices = BudgetNotices::default();
        let mut ooo_leg_idx = Vec::new();
        let ooo_limit = canonical_json_len(&ooo_opt, 0, usize::MAX).unwrap() + 100;
        let ro = commit_validated_tool_turn(
            &mut ooo_notices,
            &mut ooo_opt,
            &next_turn,
            &[],
            ooo_limit,
            Deadline::Unlimited,
            &cancel,
        );
        let rl =
            legacy_commit_tool_turn(&mut ooo_leg_idx, &mut ooo_leg, &next_turn, &[], ooo_limit);
        assert_eq!(ro, rl);
        assert_eq!(ooo_opt, ooo_leg);
        assert!(
            ooo_opt.as_array().unwrap()[0]
                .get("content")
                .unwrap()
                .as_str()
                .unwrap()
                .contains(REPEATED_READ_PREFIX)
        );
    }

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
        legacy_commit_tool_turn(&mut leg_indices, &mut leg_history, &short_turn, &[], budget)
            .unwrap();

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
            let rl =
                legacy_commit_tool_turn(&mut leg_indices, &mut leg_history, &turn, &[], budget);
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
        let exact =
            used + usize::from(count > 0) + canonical_json_len(&feedback, 0, 192_000).unwrap();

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
        append_feedback_tracked(&mut notices, &mut history, Some(partial), feedback, exact)
            .unwrap();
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
                192_000,
                Deadline::Unlimited,
                &cancel,
            );
            assert_eq!(res_proj, res_val);
            assert_eq!(h_proj, h_val);
            assert_cache_matches_history(&n_proj, &h_proj);
        }
    }

    fn median_us(mut samples: Vec<Duration>) -> (f64, f64, f64) {
        samples.sort();
        let to_us = |d: Duration| d.as_secs_f64() * 1_000_000.0;
        (
            to_us(samples[0]),
            to_us(samples[samples.len() / 2]),
            to_us(samples[samples.len() - 1]),
        )
    }

    #[test]
    fn timing_comparison_legacy_vs_incremental_history() {
        let cancel = AtomicBool::new(false);
        let rounds = if cfg!(debug_assertions) { 1 } else { 7 };

        // W1: 40-turn session, 3 code_reads/turn (120 calls), 512 KiB budget
        let w1_turns: Vec<_> = (0..40)
            .map(|t| make_read_batch_turn(t, 3, 42, 10))
            .collect();
        let w1_limits = Limits {
            max_turns: 40,
            max_tool_calls: 128,
            max_context_bytes: 512_000,
        };

        // Warm up CPU frequency and allocator outside timed samples.
        for turn in &w1_turns {
            for (c, r) in turn.tool_calls.iter().zip(&turn.tool_results) {
                let p = crate::model_tool_result::project(c, r, &[], 512_000).unwrap();
                std::hint::black_box(p);
            }
        }

        // Measure W1: legacy vs optimized (commit_validated_tool_turn, Session::consume,
        // and direct history-only commit_projected_tool_turn on pre-projected inputs) +
        // read-only external `model_tool_result::project` floor.
        let mut proj_samples = Vec::new();
        let mut leg_w1 = Vec::new();
        let mut opt_w1 = Vec::new();
        let mut opt_w1_session = Vec::new();
        let mut opt_w1_history_only = Vec::new();
        let mut leg_w1_hist = JsonValue::Null;
        let mut opt_w1_hist = JsonValue::Null;
        let mut ses_w1_hist = JsonValue::Null;

        for _ in 0..rounds {
            let mut preprojected: Vec<Vec<JsonValue>> = Vec::with_capacity(w1_turns.len());
            let tp = Instant::now();
            for turn in &w1_turns {
                let mut batch = Vec::with_capacity(turn.tool_calls.len());
                for (c, r) in turn.tool_calls.iter().zip(&turn.tool_results) {
                    batch.push(crate::model_tool_result::project(c, r, &[], 512_000).unwrap());
                }
                preprojected.push(batch);
            }
            proj_samples.push(tp.elapsed());

            let mut lh = initial_history();
            let mut li = Vec::new();
            let mut ls = 0u8;
            let mut lu = 0usize;
            let t0 = Instant::now();
            for (idx, turn) in w1_turns.iter().enumerate() {
                for (c, r) in turn.tool_calls.iter().zip(&turn.tool_results) {
                    crate::model_tool_result::validate(c, r, &[], 512_000).unwrap();
                }
                legacy_commit_tool_turn(&mut li, &mut lh, turn, &[], 512_000).unwrap();
                lu += turn.tool_calls.len();
                let mut wrap = BudgetNotices {
                    stage: ls,
                    indices: li.clone(),
                    cache: None,
                };
                append_budget_notice(&mut lh, &w1_limits, idx + 1, lu, &mut wrap);
                ls = wrap.stage;
                li = wrap.indices;
            }
            leg_w1.push(t0.elapsed());
            leg_w1_hist = lh;

            let mut oh = initial_history();
            let mut on = BudgetNotices::default();
            let mut ou = 0usize;
            let t1 = Instant::now();
            for (idx, turn) in w1_turns.iter().enumerate() {
                commit_validated_tool_turn(
                    &mut on,
                    &mut oh,
                    turn,
                    &[],
                    512_000,
                    Deadline::Unlimited,
                    &cancel,
                )
                .unwrap();
                ou += turn.tool_calls.len();
                append_budget_notice(&mut oh, &w1_limits, idx + 1, ou, &mut on);
            }
            opt_w1.push(t1.elapsed());
            opt_w1_hist = oh;

            let mut sh = initial_history();
            let mut sn = BudgetNotices::default();
            let mut su = 0usize;
            let t2 = Instant::now();
            for (idx, turn) in w1_turns.iter().enumerate() {
                let mut projected = Vec::with_capacity(turn.tool_calls.len());
                for (c, r) in turn.tool_calls.iter().zip(&turn.tool_results) {
                    projected.push(crate::model_tool_result::project(c, r, &[], 512_000).unwrap());
                }
                commit_projected_tool_turn(
                    &mut sn,
                    &mut sh,
                    turn,
                    projected,
                    false,
                    512_000,
                    Deadline::Unlimited,
                    &cancel,
                )
                .unwrap();
                su += turn.tool_calls.len();
                append_budget_notice(&mut sh, &w1_limits, idx + 1, su, &mut sn);
            }
            opt_w1_session.push(t2.elapsed());
            ses_w1_hist = sh;

            // Direct measurement of history-owned admission/dedup/serialization/indexing only.
            let mut hh = initial_history();
            let mut hn = BudgetNotices::default();
            let mut hu = 0usize;
            let t3 = Instant::now();
            for (idx, (turn, projected)) in w1_turns.iter().zip(preprojected).enumerate() {
                commit_projected_tool_turn(
                    &mut hn,
                    &mut hh,
                    turn,
                    projected,
                    false,
                    512_000,
                    Deadline::Unlimited,
                    &cancel,
                )
                .unwrap();
                hu += turn.tool_calls.len();
                append_budget_notice(&mut hh, &w1_limits, idx + 1, hu, &mut hn);
            }
            opt_w1_history_only.push(t3.elapsed());
            assert_eq!(hh, leg_w1_hist, "W1 history-only diverged");
        }
        assert_eq!(opt_w1_hist, leg_w1_hist, "W1 history diverged");
        assert_eq!(ses_w1_hist, leg_w1_hist, "W1 session history diverged");

        let (_, proj_med, _) = median_us(proj_samples);
        let (_, l1, _) = median_us(leg_w1);
        let (_, o1, _) = median_us(opt_w1);
        let (_, s1, _) = median_us(opt_w1_session);
        let (_, h1, _) = median_us(opt_w1_history_only);
        let final_bytes = canonical_json_len(&opt_w1_hist, 0, usize::MAX).unwrap();
        eprintln!(
            "TIMING W1 (40t x 3 reads, {final_bytes}B): legacy_with_new_json={l1:.1}us opt_commit={o1:.1}us ({:.1}x) opt_session={s1:.1}us ({:.1}x) | project_floor={proj_med:.1}us | history_only_direct={h1:.1}us",
            l1 / o1,
            l1 / s1
        );

        // W2 (Compaction ~45 reads) & W3 (Failed compaction over 76 reads)
        let build_limits = Limits {
            max_turns: 40,
            max_tool_calls: 128,
            max_context_bytes: 512_000,
        };
        let build_warm = || {
            let mut h = initial_history();
            let mut n = BudgetNotices::default();
            let mut u = 0usize;
            for t in 0..38 {
                let turn = make_read_batch_turn(t, 2, 60, 12);
                commit_validated_tool_turn(
                    &mut n,
                    &mut h,
                    &turn,
                    &[],
                    512_000,
                    Deadline::Unlimited,
                    &cancel,
                )
                .unwrap();
                u += turn.tool_calls.len();
                append_budget_notice(&mut h, &build_limits, t + 1, u, &mut n);
            }
            (h, n)
        };
        let (base_h, base_n) = build_warm();
        let base_bytes = canonical_json_len(&base_h, 0, usize::MAX).unwrap();
        let big_turn = make_read_batch_turn(100, 12, 160, 0);
        let fail_turn = make_read_batch_turn(200, 1, 150, 0);

        let mut leg_w2 = Vec::new();
        let mut warm_w2 = Vec::new();
        let mut cold_w2 = Vec::new();
        let mut leg_w3 = Vec::new();
        let mut warm_w3 = Vec::new();
        let mut cold_w3 = Vec::new();

        for _ in 0..rounds {
            let mut lh = base_h.clone();
            let mut li = base_n.indices.clone();
            let t0 = Instant::now();
            legacy_commit_tool_turn(&mut li, &mut lh, &big_turn, &[], base_bytes).unwrap();
            leg_w2.push(t0.elapsed());

            let (mut wh, mut wn) = build_warm();
            let t1 = Instant::now();
            commit_validated_tool_turn(
                &mut wn,
                &mut wh,
                &big_turn,
                &[],
                base_bytes,
                Deadline::Unlimited,
                &cancel,
            )
            .unwrap();
            warm_w2.push(t1.elapsed());
            assert_eq!(wh, lh, "W2-warm diverged from legacy");

            let mut ch = base_h.clone();
            let mut cn = BudgetNotices {
                stage: base_n.stage,
                indices: base_n.indices.clone(),
                cache: None,
            };
            let t2 = Instant::now();
            commit_validated_tool_turn(
                &mut cn,
                &mut ch,
                &big_turn,
                &[],
                base_bytes,
                Deadline::Unlimited,
                &cancel,
            )
            .unwrap();
            cold_w2.push(t2.elapsed());
            assert_eq!(ch, lh, "W2-cold diverged from legacy");

            // W3 failed compaction
            let mut flh = base_h.clone();
            let mut fli = base_n.indices.clone();
            let t3 = Instant::now();
            assert_eq!(
                legacy_commit_tool_turn(&mut fli, &mut flh, &fail_turn, &[], 32_000),
                Err(CONTEXT_LIMIT)
            );
            leg_w3.push(t3.elapsed());

            let (mut fwh, mut fwn) = build_warm();
            let t4 = Instant::now();
            assert_eq!(
                commit_validated_tool_turn(
                    &mut fwn,
                    &mut fwh,
                    &fail_turn,
                    &[],
                    32_000,
                    Deadline::Unlimited,
                    &cancel,
                ),
                Err(CONTEXT_LIMIT)
            );
            warm_w3.push(t4.elapsed());
            assert_eq!(fwh, base_h);

            let mut fch = base_h.clone();
            let mut fcn = BudgetNotices {
                stage: base_n.stage,
                indices: base_n.indices.clone(),
                cache: None,
            };
            let t5 = Instant::now();
            assert_eq!(
                commit_validated_tool_turn(
                    &mut fcn,
                    &mut fch,
                    &fail_turn,
                    &[],
                    32_000,
                    Deadline::Unlimited,
                    &cancel,
                ),
                Err(CONTEXT_LIMIT)
            );
            cold_w3.push(t5.elapsed());
            assert_eq!(fch, base_h);
        }

        let (_, lw2, _) = median_us(leg_w2);
        let (_, ww2, _) = median_us(warm_w2);
        let (_, cw2, _) = median_us(cold_w2);
        let (_, lw3, _) = median_us(leg_w3);
        let (_, ww3, _) = median_us(warm_w3);
        let (_, cw3, _) = median_us(cold_w3);
        eprintln!(
            "TIMING W2 (compact ~45 reads, base={base_bytes}B): legacy_with_new_json={lw2:.1}us warm={ww2:.1}us ({:.1}x) cold={cw2:.1}us ({:.1}x)",
            lw2 / ww2,
            lw2 / cw2
        );
        eprintln!(
            "TIMING W3 (failed compaction, 76 reads, base={base_bytes}B): legacy_with_new_json={lw3:.1}us warm={ww3:.1}us ({:.1}x) cold={cw3:.1}us ({:.1}x)",
            lw3 / ww3,
            lw3 / cw3
        );

        // W4 JSON primitives
        let raw_hist = json::stringify(&opt_w1_hist);
        let mut p_s = Vec::new();
        let mut e_s = Vec::new();
        let mut s_s = Vec::new();
        for _ in 0..rounds {
            let t0 = Instant::now();
            let p = json::parse_control(&raw_hist).unwrap();
            p_s.push(t0.elapsed());
            std::hint::black_box(&p);

            let t1 = Instant::now();
            let l = json::encoded_len(&opt_w1_hist, usize::MAX, 64).unwrap();
            e_s.push(t1.elapsed());
            std::hint::black_box(l);

            let t2 = Instant::now();
            let s = json::stringify(&opt_w1_hist);
            s_s.push(t2.elapsed());
            std::hint::black_box(s);
        }
        let (_, pm, _) = median_us(p_s);
        let (_, em, _) = median_us(e_s);
        let (_, sm, _) = median_us(s_s);
        eprintln!(
            "TIMING W4 ({}B): parse={pm:.1}us encoded_len={em:.1}us stringify={sm:.1}us",
            raw_hist.len()
        );
    }
}
