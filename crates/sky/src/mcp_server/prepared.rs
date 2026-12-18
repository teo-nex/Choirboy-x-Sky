// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Operator-supplied request binding. Only the single verified in-memory
//! snapshot is used, including for follow-up calls and cancellation.
use super::{JsonValue, exact_keys, object, parse_json, sha256, valid_request_id, valid_task};
use std::path::Path;

pub(super) struct Request {
    pub id: String,
    pub task: String,
}

impl Request {
    pub fn load(path: &Path, digest: &str, policy_sha: &str) -> Result<Self, String> {
        let text = crate::contract::read_control_file(path)?;
        Self::parse(&text, digest, policy_sha)
    }

    fn parse(text: &str, digest: &str, policy_sha: &str) -> Result<Self, String> {
        if sha256::hex(text.as_bytes()) != digest {
            return Err("Prepared request SHA-256 mismatch".into());
        }
        let value = parse_json(text)?;
        if !exact_keys(&value, &["policy_sha256", "request_id", "task"])
            || value.get("policy_sha256").and_then(JsonValue::as_str) != Some(policy_sha)
        {
            return Err("Expected request_id, task and the matching policy_sha256".into());
        }
        let id = value
            .get("request_id")
            .and_then(JsonValue::as_str)
            .filter(|s| valid_request_id(s))
            .ok_or("Invalid prepared request_id")?;
        let task = value
            .get("task")
            .and_then(JsonValue::as_str)
            .filter(|s| valid_task(s))
            .ok_or("Invalid prepared task")?;
        Ok(Self {
            id: id.into(),
            task: task.into(),
        })
    }

    pub fn bind(&self, name: &str, args: &JsonValue) -> Result<JsonValue, String> {
        if !exact_keys(args, &[]) {
            return Err("Prepared tools take no arguments".into());
        }
        let id = ("request_id", JsonValue::String(self.id.clone()));
        match name {
            "sky_run" => Ok(object(vec![
                id,
                ("task", JsonValue::String(self.task.clone())),
                ("summary_only", JsonValue::Bool(true)),
            ])),
            "sky_status" | "sky_result" | "sky_cancel" => Ok(object(vec![id])),
            "sky_policy" => Ok(object(vec![])),
            _ => Err("Tool unavailable for a prepared request".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"{"policy_sha256":"pin","request_id":"r-1","task":"Write output"}"#;
    fn parse(text: &str) -> Result<Request, String> {
        Request::parse(text, &sha256::hex(text.as_bytes()), "pin")
    }

    #[test]
    fn exact_verified_request_only() {
        assert!(Request::parse(TEXT, "stale", "pin").is_err());
        for bad in [
            TEXT.replace("pin", "other"),
            TEXT.replace("r-1", "../x"),
            TEXT.replace("Write output", "  "),
            TEXT.replace(
                "Write output",
                &"x".repeat(super::super::MAX_TASK_CHARS + 1),
            ),
            TEXT.replace('}', r#","model":"other"}"#),
            TEXT.replace('}', r#","task":"second"}"#),
            TEXT.replace(r#""r-1""#, "false"),
        ] {
            assert!(parse(&bad).is_err());
        }
    }

    #[test]
    fn exposed_tools_are_bound_and_never_accept_overrides() {
        let spec = parse(TEXT).unwrap();
        let empty = object(vec![]);
        let run = spec.bind("sky_run", &empty).unwrap();
        assert_eq!(
            super::super::submission_from_arguments("sky_run", &run).unwrap(),
            ("r-1".into(), "Write output".into(), true)
        );
        let tools = super::super::schema::prepared_tools();
        let tools = tools.get("tools").unwrap().as_array().unwrap();
        assert_eq!(tools.len(), 5);
        for tool in tools {
            let name = tool.get("name").unwrap().as_str().unwrap();
            let args = spec.bind(name, &empty).unwrap();
            if name != "sky_policy" {
                assert_eq!(args.get("request_id").unwrap().as_str(), Some("r-1"));
            }
            assert!(spec.bind(name, &run).is_err());
            assert!(spec.bind(name, &JsonValue::Null).is_err());
        }
        for denied in [
            "sky_run_plan",
            "sky_submit",
            "sky_delegate",
            "sky_apply",
            "",
        ] {
            assert!(spec.bind(denied, &empty).is_err());
        }
    }
}
