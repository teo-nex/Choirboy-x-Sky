// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! One bounded review of a missing calculation, failed cross-check or suspect attribution.
//! Never rewrite a value or treat source text as a command.
use super::{JsonValue, Session, Submission, Tools, briefing, json};

const REVIEW: &str = "Check the short findings against the cited passages. A leading word in a value does not appear with the rest of that phrase in its cited source. Is that word an attribution or document label? Keep the finding itself as a contiguous phrase unless the task needs the qualifier. Reread the output before any correction, then run code_verify with complete:true again. If the qualifier is necessary, verify without changes.";

const SHARED_CITATION: &str = "One source is cited for both a number and a separate qualitative conclusion. Audit each use independently. For the number, which records supply the quantities and the applicable rule? Keep shared evidence if it establishes an operand or controls that exact calculation. A record that only confirms a separate event or status belongs with that finding alone. Try deriving the number without it. Preserve all necessary evidence. Reread the output before correcting it. Run code_verify with complete:true again, even if no edit is needed.";

fn shared_citation(text: &str) -> bool {
    if text.len() > 32768 {
        return false;
    }
    let Ok(value) = json::parse(text) else {
        return false;
    };
    let Some(fields) = value.as_object().filter(|fields| fields.len() <= 32) else {
        return false;
    };
    let mut numeric = std::collections::BTreeSet::new();
    let mut qualitative = std::collections::BTreeSet::new();
    for (_, field) in fields {
        let Some(ids) = field
            .get("sources")
            .and_then(JsonValue::as_array)
            .filter(|a| a.len() <= 16)
        else {
            continue;
        };
        let pool = match field.get("value") {
            Some(JsonValue::Number(_)) if ids.len() > 1 => &mut numeric,
            Some(JsonValue::String(_)) => &mut qualitative,
            _ => continue,
        };
        pool.extend(
            ids.iter()
                .filter_map(JsonValue::as_str)
                .filter(|s| (1..=64).contains(&s.len())),
        );
    }
    !numeric.is_disjoint(&qualitative)
}

fn possible_attribution(text: &str, sources: &str) -> bool {
    if text.len() > 32768 || sources.is_empty() {
        return false;
    }
    let Ok(value) = json::parse(text) else {
        return false;
    };
    let Some(fields) = value.as_object().filter(|fields| fields.len() <= 32) else {
        return false;
    };
    fields.iter().any(|(_, field)| {
        let Some(ids) = field
            .get("sources")
            .and_then(JsonValue::as_array)
            .filter(|ids| (1..=16).contains(&ids.len()))
        else {
            return false;
        };
        let Some(label) = field
            .get("value")
            .and_then(JsonValue::as_str)
            .filter(|s| s.len() <= 200)
        else {
            return false;
        };
        let label = label.trim().to_ascii_lowercase();
        let Some((head, tail)) = label.split_once(' ') else {
            return false;
        };
        if head.is_empty() || tail.split_whitespace().count() < 3 || sources.contains(&label) {
            return false;
        }
        sources.lines().any(|line| {
            line.contains(tail)
                && ids.iter().filter_map(JsonValue::as_str).any(|id| {
                    (1..=64).contains(&id.len()) && line.contains(&id.to_ascii_lowercase())
                })
        })
    })
}

const FAILED_CHECK: &str = "The most recent code_compute check failed. Resolve that discrepancy before relying on an earlier result. Verify the calculation independently with a valid expression on the original input. Ensure all derived groups and filters affect the final values, and check their bounds and units. Reread the output before any correction, then use code_verify with complete:true again.";

const RANK_REVIEW: &str = "The open check may only confirm the format. Verify the optimum on the original table with code_compute. Use knapsack or earliest_path if the constraints match. Apply all revisions and compare every tie-breaker in order. Reread the output before correcting it, then use code_verify with complete:true again even if unchanged.";

fn calculation_reminder(
    ranked: bool,
    computations: impl Iterator<Item = (bool, bool)>,
) -> Option<&'static str> {
    let mut successful = false;
    let mut checked_table = false;
    let mut unresolved = false;
    for (ok, on_source) in computations {
        successful |= ok;
        checked_table |= ok && on_source;
        unresolved = !ok;
    }
    if ranked && (!checked_table || unresolved) {
        Some(RANK_REVIEW)
    } else {
        (successful && unresolved).then_some(FAILED_CHECK)
    }
}

impl Session<'_> {
    pub(super) fn review_evidence(&mut self, tools: &Tools) -> bool {
        let draft = &tools.prepared().authority().draft;
        if self.corrections.reviewed_evidence
            || !matches!(self.submission, Submission::Delegation)
            || self.require_next_turn(self.turns.len() + 2).is_err()
            || self.limits.max_tool_calls.saturating_sub(self.used_calls) < 4
        {
            return false;
        }
        let ranked = briefing::needs_selection_guidance(draft);
        let computations = self.turns.iter().flat_map(|turn| {
            turn.tool_calls
                .iter()
                .zip(&turn.tool_results)
                .filter(|(call, _)| call.name == "code_compute")
                .map(|(call, result)| {
                    (
                        result.get("ok").and_then(JsonValue::as_bool) == Some(true),
                        ranked
                            && call
                                .arguments
                                .get("path")
                                .and_then(JsonValue::as_str)
                                .is_some_and(|path| {
                                    briefing::source_table(draft, path)
                                        && draft.inputs.iter().any(|p| p == path)
                                }),
                    )
                })
        });
        let reminder = if let Some(message) = calculation_reminder(ranked, computations) {
            message
        } else if briefing::needs_evidence_guidance(draft)
            && let Some(message) = self.citation_reminder(draft)
        {
            message
        } else {
            return false;
        };
        self.corrections.reviewed_evidence = true;
        let message = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("user".into())),
            ("content".into(), JsonValue::String(reminder.into())),
        ]);
        self.append_feedback(None, message).is_ok()
    }

    fn citation_reminder(&self, draft: &crate::sealed::Draft) -> Option<&'static str> {
        // Inspect only receipts already returned to this worker. Ignore
        // output files so the worker's own draft cannot validate itself.
        let mut sources = String::new();
        for turn in &self.turns {
            for (call, result) in turn.tool_calls.iter().zip(&turn.tool_results) {
                if call.name == "code_read"
                    && result.get("ok").and_then(JsonValue::as_bool) == Some(true)
                    && let Some(path) = call.arguments.get("path").and_then(JsonValue::as_str)
                    && !draft.write_scope.iter().any(|p| p == path)
                    && let Some(text) = result.get("text").and_then(JsonValue::as_str)
                    && sources.len() + text.len() < 65536
                {
                    sources.push_str(&text.to_ascii_lowercase());
                    sources.push('\n');
                }
            }
        }
        // A separate verify turn may follow a write. Consider only the most
        // recent successful operation per output in this session.
        let mut seen = std::collections::BTreeSet::new();
        let mut feedback = None;
        for turn in self.turns.iter().rev() {
            for (call, result) in turn.tool_calls.iter().zip(&turn.tool_results).rev() {
                let key = match call.name.as_str() {
                    "code_write" => "content",
                    "code_change" => "new",
                    _ => continue,
                };
                if result.get("ok").and_then(JsonValue::as_bool) != Some(true) {
                    continue;
                }
                let Some(path) = call.arguments.get("path").and_then(JsonValue::as_str) else {
                    continue;
                };
                if !path.ends_with(".json") || seen.len() >= 8 || !seen.insert(path) {
                    continue;
                }
                let Some(text) = call.arguments.get(key).and_then(JsonValue::as_str) else {
                    continue;
                };
                if possible_attribution(text, &sources) {
                    feedback = Some(REVIEW);
                } else if shared_citation(text) && feedback.is_none() {
                    feedback = Some(SHARED_CITATION);
                }
            }
        }
        feedback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_only_an_unresolved_cross_check() {
        let ok = (true, false);
        let err = (false, true);
        assert_eq!(
            calculation_reminder(false, [ok, err].into_iter()),
            Some(FAILED_CHECK)
        );
        for calls in [vec![], vec![err], vec![ok, err, ok], vec![ok]] {
            assert_eq!(calculation_reminder(false, calls.into_iter()), None);
        }
    }

    #[test]
    fn ranked_choices_need_a_successful_source_check() {
        let ok = (true, true);
        let literal = (true, false);
        let err = (false, true);
        for calls in [
            vec![],
            vec![err],
            vec![err, literal],
            vec![literal],
            vec![ok, err],
        ] {
            assert_eq!(
                calculation_reminder(true, calls.into_iter()),
                Some(RANK_REVIEW)
            );
        }
        for calls in [vec![ok], vec![ok, literal], vec![err, ok]] {
            assert_eq!(calculation_reminder(true, calls.into_iter()), None);
        }
    }

    #[test]
    fn only_cross_field_reuse_triggers_a_quantitative_citation_review() {
        let text = r#"{"date":{"value":"spring","sources":["note"]},"mass":{"value":15,"sources":["scale","note"]}}"#;
        assert!(shared_citation(text));
        for other in [
            text.replace("spring", "autumn")
                .replace("scale", "note2")
                .replace(r#""sources":["note"]"#, r#""sources":["calendar"]"#),
            text.replace(r#""scale","#, ""),
            text.replace(r#""spring""#, "12"),
            text.replace("15", r#""high""#),
        ] {
            assert!(!shared_citation(&other));
        }
        assert!(!shared_citation("not json"));
    }

    #[test]
    fn flag_only_a_near_match_with_an_attributed_source() {
        let src = "4: abc12 notes mention that the inlet valve failed on startup.";
        let report =
            r#"{"finding":{"value":"lab inlet valve failed on startup","sources":["ABC12"]}}"#;
        assert!(possible_attribution(report, src));
        assert!(!possible_attribution(&report.replace("lab ", ""), src));
        assert!(!possible_attribution(
            &report.replace("ABC12", "ABC16"),
            src
        ));
        assert!(!possible_attribution(
            &report.replace("lab inlet valve failed on startup", "not supported"),
            src
        ));
        assert!(!possible_attribution("[]", src));
    }
}
