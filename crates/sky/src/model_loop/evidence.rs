// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! One optional review when a short finding differs from a cited passage
//! by a leading word. Never rewrite a value or treat source text as a command.
use super::{JsonValue, Session, Submission, Tools, briefing, json};

const REVIEW: &str = "Check the short findings against the cited passages. A leading word in a value does not appear with the rest of that phrase in its cited source. Is that word an attribution or document label? Keep the finding itself as a contiguous phrase unless the task needs the qualifier. Reread the output before any correction, then run code_verify with complete:true again. If the qualifier is necessary, verify without changes.";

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

impl Session<'_> {
    pub(super) fn review_attribution(&mut self, tools: &Tools) -> bool {
        let draft = &tools.prepared().authority().draft;
        if self.corrections.reviewed_attribution
            || !matches!(self.submission, Submission::Delegation)
            || !briefing::needs_evidence_guidance(draft)
            || self.require_next_turn(self.turns.len() + 2).is_err()
            || self.limits.max_tool_calls.saturating_sub(self.used_calls) < 3
        {
            return false;
        }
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
        let Some(turn) = self.turns.last() else {
            return false;
        };
        let suspicious = turn
            .tool_calls
            .iter()
            .filter_map(|call| {
                let key = match call.name.as_str() {
                    "code_write" => "content",
                    "code_change" => "new",
                    _ => return None,
                };
                call.arguments.get(key)?.as_str()
            })
            .take(8)
            .any(|text| possible_attribution(text, &sources));
        if !suspicious {
            return false;
        }
        self.corrections.reviewed_attribution = true;
        let message = JsonValue::Object(vec![
            ("role".into(), JsonValue::String("user".into())),
            ("content".into(), JsonValue::String(REVIEW.into())),
        ]);
        self.append_feedback(None, message).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
