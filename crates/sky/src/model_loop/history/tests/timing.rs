// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

use std::time::Duration;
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
                CommitLimits {
                    budget: 512_000,
                    deadline: Deadline::Unlimited,
                    cancel: &cancel,
                },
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
                CommitLimits {
                    budget: 512_000,
                    deadline: Deadline::Unlimited,
                    cancel: &cancel,
                },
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
