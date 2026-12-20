// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Shared test helpers and independent reference implementation.

use super::*;

mod append;
mod boundaries;
mod context;
mod corrections;
mod equivalence;
mod fixtures;
mod legacy;
mod notices;
mod reads;
mod retention;
mod timing;

use fixtures::*;
use legacy::{legacy_commit_tool_turn, legacy_projected_pair_len};

fn history_pair_len(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
) -> Result<usize, &'static str> {
    let results = project_history_results(committed, turn, public_checks, budget)?;
    projected_pair_len(committed, turn, &results, budget)
}

fn projected_pair_len(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    results: &[JsonValue],
    budget: usize,
) -> Result<usize, &'static str> {
    let base_len = canonical_json_len(committed, 0, budget)?;
    let old_count = match committed {
        JsonValue::Array(a) => a.len(),
        _ => return Err(CONTEXT_LIMIT),
    };
    let prepared = PreparedTurn::from_slices(turn, results, budget)?;
    prepared.total_for(base_len, old_count, budget)
}

// Construct and admit the assistant/tool history pair without deep-cloning
// the committed history. Retained as the direct test entry point for
// append_accounting tests.
fn append_projected_history(
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    results: Vec<JsonValue>,
    budget: usize,
    projected_len: usize,
) -> Result<(), &'static str> {
    let mut notices = BudgetNotices::default();
    let prepared = PreparedTurn::from_slices(turn, &results, budget)?;
    append_prepared_history(
        committed,
        turn,
        prepared,
        budget,
        projected_len,
        &mut notices,
    )
}
