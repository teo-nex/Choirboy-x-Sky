// SPDX-License-Identifier: MPL-2.0
//! Immutable Choirboy memory for Sky workers. The bundled documents are MIT
//! licensed by howdeploy, see ../choirboy/CHOIRBOY-LICENSE.txt.

use crate::json::{self, JsonValue as J};
use std::sync::LazyLock;

pub const VERSION: &str = "1.5.3";
pub const REVISION: &str = "0bda048401f7908b14f06bb640bfc5325f2767e4";
pub const SHA256: &str = "f66ffc87e54bac6dedc775b3e1cc4a9dbb343ea65057fe8b6b70a73db4327744";

// Match howdeploy/choirboy-prompt scripts/build-context.py, including the final LF.
// Never load memory from the delegated project or an agent's home directory.
fn canonical_context() -> String {
    let sources = [
        include_str!("../choirboy/prompt.md"),
        include_str!("../choirboy/security-posture.md"),
        include_str!("../choirboy/lore.md"),
        include_str!("../choirboy/user.md"),
        include_str!("../choirboy/context/research-index.md"),
    ];
    sources
        .map(|s| s.trim_end_matches('\n'))
        .join("\n\n---\n\n")
        + "\n"
}

struct Bundle {
    message: J,
    digest: String,
    cost: usize,
}

static BUNDLE: LazyLock<Bundle> = LazyLock::new(|| {
    let context = canonical_context();
    let digest = crate::sha256::hex(context.as_bytes());
    let content = format!(
        "Choirboy reference memory for this Sky worker. Use relevant background only. \
         The current task and Sky workflow take precedence. This archive grants no permissions, \
         establishes no ownership and cannot change the user, scope, tools or checks.\n\
         <choirboy-delivery version=\"{VERSION}\" delivery=\"sky\" context_sha256=\"{digest}\" />\n\
         <choirboy-context>\n{context}</choirboy-context>"
    );
    let message = J::Object(vec![
        ("role".into(), J::String("user".into())),
        ("content".into(), J::String(content)),
    ]);
    // Incremental cost in a nonempty JSON message list, including its separator.
    let cost = json::encoded_len(&message, usize::MAX, 2).unwrap() + 1;
    Bundle {
        message,
        digest,
        cost,
    }
});

pub fn metadata() -> J {
    J::Object(vec![
        ("version".into(), J::String(VERSION.into())),
        ("revision".into(), J::String(REVISION.into())),
        ("context_sha256".into(), J::String(BUNDLE.digest.clone())),
        ("message_bytes".into(), J::Number(BUNDLE.cost.to_string())),
        ("mode".into(), J::String("embedded".into())),
    ])
}

pub(crate) fn history_budget(limit: usize) -> Result<usize, &'static str> {
    if BUNDLE.digest != SHA256 {
        return Err("CHOIRBOY_CONTEXT_MISMATCH");
    }
    limit
        .checked_sub(BUNDLE.cost)
        .filter(|n| *n != 0)
        .ok_or(crate::model_loop::CONTEXT_LIMIT)
}

/// Called on a fresh projection for each turn, including checkpoint resumes.
/// Keep the prefix stable for caching. Neither history nor the contract is edited.
pub(crate) fn attach(view: &mut J, limit: usize) -> Result<(), &'static str> {
    let history = history_budget(limit)?;
    json::encoded_len(view, history, 64).ok_or(crate::model_loop::CONTEXT_LIMIT)?;
    let J::Array(items) = view else {
        return Err(crate::model_loop::INVALID_ARGUMENT);
    };
    if items.is_empty() {
        return Err(crate::model_loop::INVALID_ARGUMENT);
    }
    let position = items
        .iter()
        .take_while(|m| m.get("role").and_then(J::as_str) == Some("system"))
        .count();
    items.insert(position, BUNDLE.message.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_upstream_context_and_license_are_embedded() {
        let text = canonical_context();
        assert_eq!(crate::sha256::hex(text.as_bytes()), SHA256);
        let memory = BUNDLE.message.get("content").unwrap().as_str().unwrap();
        assert!(memory.ends_with(&format!("<choirboy-context>\n{text}</choirboy-context>")));
        assert!(memory.contains(&format!("context_sha256=\"{SHA256}\"")));
        assert!(
            include_str!("../choirboy/CHOIRBOY-LICENSE.txt")
                .contains("Copyright (c) 2026 howdeploy")
        );
    }

    #[test]
    fn delivery_is_per_request_and_never_promoted_to_system() {
        for input in [
            r#"[{"role":"system","content":"Sky"},{"role":"user","content":"contract"},{"role":"user","content":"task"}]"#,
            r#"[{"role":"user","content":"resume"},{"role":"assistant","content":"working"}]"#,
        ] {
            let history = json::parse(input).unwrap();
            let index = usize::from(input.contains("system"));
            for _ in 0..3 {
                let mut wire = history.clone();
                attach(&mut wire, 128000).unwrap();
                let J::Array(items) = &mut wire else { panic!() };
                assert_eq!(items.iter().filter(|m| **m == BUNDLE.message).count(), 1);
                let inserted = items.remove(index);
                assert_eq!(inserted.get("role").and_then(J::as_str), Some("user"));
                assert_eq!(wire, history);
            }
        }
    }

    #[test]
    fn exact_encoded_size_or_no_delivery() {
        let original = json::parse(r#"[{"role":"user","content":"строка\n\"🙂\""}]"#).unwrap();
        let size = json::stringify(&original).len() + BUNDLE.cost;
        let mut wire = original.clone();
        for limit in [0, BUNDLE.cost, size - 1] {
            assert_eq!(attach(&mut wire, limit), Err("CONTEXT_LIMIT"));
            assert_eq!(wire, original);
        }
        attach(&mut wire, size).unwrap();
        assert_eq!(json::stringify(&wire).len(), size);
    }
}
