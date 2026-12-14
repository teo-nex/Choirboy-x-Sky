// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Project validated receipts and replace repeated file pages with references.

use super::*;

pub(super) fn deduplicate_projected_results(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    projected_results: Vec<JsonValue>,
    budget: usize,
    notices: Option<&mut BudgetNotices>,
) -> Result<Vec<(JsonValue, Option<ReadPageMeta>)>, &'static str> {
    let has_read = turn.tool_calls.iter().any(|call| call.name == "code_read");
    let mut scratch;
    let cache_ref = if has_read && let Some(items) = committed.as_array() {
        // Projection can run without persistent notices. Never consult a stale
        // index if measuring the current history failed.
        let cache = match notices.and_then(|n| ensure_len_cache(committed, n).ok()) {
            Some(cache) => cache,
            None => {
                scratch = HistoryCache::with_len(items.len(), 0);
                &mut scratch
            }
        };
        cache.ensure_reads_hydrated(committed);
        Some(&*cache)
    } else {
        None
    };

    // Track pages introduced earlier in this same turn batch without mutating
    // the persistent cache before commit succeeds. Only populated when the
    // turn actually has multiple `code_read` calls.
    let multi_read_batch = has_read && turn.tool_calls.len() > 1;
    let mut batch_pages: HashMap<ReadPageMeta, Vec<(String, String)>> = HashMap::new();

    projected_results
        .into_iter()
        .enumerate()
        .map(|(index, mut result)| {
            let call = turn.tool_calls.get(index).ok_or(CONTEXT_LIMIT)?;
            let mut literal_meta = None;
            if call.name == "code_read"
                && let Some((meta, text)) = ReadPageMeta::from_result(&call.arguments, &result)
            {
                let existing_id = cache_ref
                    .and_then(|c| c.find_read_page(&meta, text))
                    .or_else(|| {
                        batch_pages
                            .get(&meta)?
                            .iter()
                            .find(|(_, prev_text)| prev_text == text)
                            .map(|(id, _)| id.as_str())
                    });
                if let Some(id) = existing_id {
                    let quoted = json::stringify(&JsonValue::String(id.to_owned()));
                    let reference = format!("{REPEATED_READ_PREFIX}{quoted}{REPEATED_READ_SUFFIX}");
                    if escaped_str_len(&reference, budget)? < escaped_str_len(text, budget)? {
                        if let JsonValue::Object(fields) = &mut result
                            && let Some((_, value)) =
                                fields.iter_mut().find(|(key, _)| key == "text")
                        {
                            *value = JsonValue::String(reference);
                        }
                    } else {
                        literal_meta = Some(meta);
                    }
                } else {
                    if multi_read_batch {
                        batch_pages
                            .entry(meta.clone())
                            .or_default()
                            .push((call.id.clone(), text.to_owned()));
                    }
                    literal_meta = Some(meta);
                }
            }
            Ok((result, literal_meta))
        })
        .collect()
}

pub(super) fn project_history_results_with_cache(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
    notices: Option<&mut BudgetNotices>,
) -> Result<Vec<(JsonValue, Option<ReadPageMeta>)>, &'static str> {
    let mut projected = Vec::with_capacity(turn.tool_results.len());
    for (index, raw) in turn.tool_results.iter().enumerate() {
        let call = turn.tool_calls.get(index).ok_or(CONTEXT_LIMIT)?;
        projected.push(crate::model_tool_result::project(
            call,
            raw,
            public_checks,
            budget,
        )?);
    }
    deduplicate_projected_results(committed, turn, projected, budget, notices)
}

#[cfg(test)]
pub(super) fn project_history_results(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
) -> Result<Vec<JsonValue>, &'static str> {
    project_history_results_with_cache(committed, turn, public_checks, budget, None)
        .map(|pairs| pairs.into_iter().map(|(val, _)| val).collect())
}
