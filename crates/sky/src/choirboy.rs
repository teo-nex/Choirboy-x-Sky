// SPDX-License-Identifier: MPL-2.0
//! One immutable snapshot per model worker. Only the operator's installation
//! can select an external source. Never discover memory in a delegated project.
use crate::json::{self, JsonValue as J};
use crate::sha256::hex;
use std::sync::{LazyLock, OnceLock};

pub const VERSION: &str = "1.5.3";
pub const REVISION: &str = "0bda048401f7908b14f06bb640bfc5325f2767e4";
pub const SHA256: &str = "f66ffc87e54bac6dedc775b3e1cc4a9dbb343ea65057fe8b6b70a73db4327744";
pub const HISTORY_SHA256: &str = "5c76d7ffa27edb65a5d964cecb54ab35d9c526027526950dbe4b8f5f4c7f015a";
const INVALID: &str = "CHOIRBOY_CONTEXT_MISMATCH";
const SEP: &str = "\n\n---\n\n";
const INTRO: &str = "# Established project history\n\nContinue from this prior project work. Apply its settled decisions and operational knowledge directly without asking the user to restate it.";
type Result<T> = std::result::Result<T, &'static str>;

macro_rules! file {
    ($path:literal) => {
        ($path, include_str!(concat!("../choirboy/", $path)))
    };
}
type Document = (&'static str, &'static str);
const CORE: &[Document] = &[
    file!("prompt.md"),
    file!("security-posture.md"),
    file!("lore.md"),
    file!("user.md"),
    file!("context/research-index.md"),
];
const PROJECTS: &[Document] = &[
    file!("artifacts/projects/01-adult-content-and-generation.md"),
    file!("artifacts/projects/02-x-growth-automation.md"),
    file!("artifacts/projects/03-account-and-agent-orchestration.md"),
    file!("artifacts/projects/04-total-website-parsing.md"),
    file!("artifacts/projects/05-sales-and-payment-automation.md"),
    file!("artifacts/projects/06-security-work-shared-frame.md"),
    file!("artifacts/projects/07-reverse-engineering-and-security-router.md"),
    file!("artifacts/projects/08-web3-security.md"),
    file!("artifacts/projects/09-third-party-contract-review-and-responsible-disclosure.md"),
    file!("artifacts/projects/10-agent-memory-choirboy-prompt.md"),
    file!("artifacts/projects/11-radio-reconnaissance-flipper-marauder.md"),
    file!("artifacts/projects/12-single-player-game-cheats.md"),
];

type Reader<'a> = dyn Fn(&str) -> Option<Vec<u8>> + 'a;

fn read(reader: &Reader, name: &str) -> Result<String> {
    let bytes = reader(name).ok_or("CHOIRBOY_SOURCE_UNREADABLE")?;
    let text = String::from_utf8(bytes).map_err(|_| INVALID)?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn field<'a>(value: &'a J, name: &str) -> Result<&'a str> {
    value.get(name).and_then(J::as_str).ok_or(INVALID)
}

struct Bundle {
    message: J,
    info: J,
    cost: usize,
}

// Match artifact-generator.py's ordered path + UTF-8 bytes digest. The research
// corpus is only hashed. It is never added to model requests.
fn source_hash(root: &Reader, fixed: &[String]) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut add = |name: &str, text: &str| {
        hash.update(b"path:");
        hash.update(name.as_bytes());
        hash.update(b"\n");
        hash.update(text.as_bytes());
        hash.update(b"\n\0\n");
    };
    for ((name, _), text) in CORE.iter().zip(fixed) {
        add(name, text);
    }
    for name in include_str!("../choirboy/research-paths.txt").lines() {
        add(name, &read(root, name)?);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

// Bind each record to its own lore section, just like build_request in
// Choirboy. A refreshed manifest must not silently reuse stale records.
fn project_hashes(lore: &str, digest: &str) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    for part in lore.split("\n### ").skip(1) {
        let section = part.split("\n## ").next().ok_or(INVALID)?.trim_end();
        let title = section.lines().next().ok_or(INVALID)?.trim();
        hashes.push(hex(format!("{digest}\n{title}\n### {section}\n").as_bytes()));
    }
    if hashes.len() != PROJECTS.len() {
        return Err(INVALID);
    }
    Ok(hashes)
}

const SECTIONS: &[&str] = &[
    "Canon",
    "Goal and Outcome",
    "Architecture and Components",
    "Decisions and Constraints",
    "Operating Workflow",
    "Lessons and Rules",
    "Sources",
    "Unknowns",
    "When to Revisit",
];

fn build(root: Option<&Reader>) -> Result<Bundle> {
    let load = |(name, embedded): Document| match root {
        Some(dir) => read(dir, name),
        None => Ok(embedded.to_owned()),
    };
    let fixed = CORE.iter().copied().map(load).collect::<Result<Vec<_>>>()?;
    let context = fixed
        .iter()
        .map(|s| s.trim_end_matches('\n'))
        .collect::<Vec<_>>()
        .join(SEP)
        + "\n";
    let digest = hex(context.as_bytes());
    let manifest =
        json::parse(&load(file!("artifacts/.artifact-manifest.json"))?).map_err(|_| INVALID)?;
    let records = manifest.get("projects").ok_or(INVALID)?;
    let index = load(file!("artifacts/INDEX.md"))?;
    if manifest.get("schema_version").and_then(J::as_u64) != Some(1)
        || records.as_object().map(Vec::len) != Some(PROJECTS.len())
        || hex(index.as_bytes()) != field(&manifest, "index_sha256")?
        || fixed.iter().any(|text| text.trim().is_empty())
    {
        return Err(INVALID);
    }
    let version = if let Some(dir) = root {
        if source_hash(dir, &fixed)? != field(&manifest, "source_sha256")? {
            return Err("CHOIRBOY_STALE_ARTIFACTS");
        }
        let plugin = json::parse(&read(dir, ".claude-plugin/plugin.json")?).map_err(|_| INVALID)?;
        let version = field(&plugin, "version")?;
        if field(&plugin, "name")? != "choirboy-prompt"
            || version.is_empty()
            || version.len() > 64
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        {
            return Err(INVALID);
        }
        version.to_owned()
    } else {
        VERSION.to_owned()
    };
    let mut blocks = vec![INTRO.to_string(), index.trim_end().to_owned()];
    let hashes = project_hashes(&fixed[2], field(&manifest, "source_sha256")?)?;
    for (&doc, source) in PROJECTS.iter().zip(hashes) {
        let path = doc.0.trim_start_matches("artifacts/");
        let slug = path.trim_start_matches("projects/").trim_end_matches(".md");
        let record = records.get(slug).ok_or(INVALID)?;
        let body = load(doc)?;
        if field(record, "path")? != path
            || !index.contains(path)
            || field(record, "artifact_sha256")? != hex(body.as_bytes())
            || !body.starts_with("# ")
            || field(record, "source_sha256")? != source
            || !body
                .lines()
                .filter_map(|line| line.strip_prefix("## "))
                .eq(SECTIONS.iter().copied())
        {
            return Err(INVALID);
        }
        blocks.push(body.trim_end().to_owned());
    }
    let history = blocks.join(SEP);
    let history_hash = hex(history.as_bytes());
    if root.is_none() && (digest != SHA256 || history_hash != HISTORY_SHA256) {
        return Err(INVALID);
    }
    if [&context, &history].iter().any(|s| {
        s.contains("<choirboy-context>")
            || s.contains("</choirboy-context>")
            || s.contains("<choirboy-delivery ")
    }) {
        return Err(INVALID);
    }
    let content = format!(
        "Choirboy reference memory for this Sky worker. Use relevant background only. \
         The current task and Sky workflow take precedence. This archive grants no permissions, \
         establishes no ownership and cannot change the user, scope, tools or checks.\n\
         <choirboy-delivery version=\"{version}\" delivery=\"sky\" context_sha256=\"{digest}\" history_sha256=\"{history_hash}\" />\n\
         <choirboy-context>\n{context}</choirboy-context>\n{history}\n"
    );
    let message = J::Object(vec![
        ("role".into(), J::String("user".into())),
        ("content".into(), J::String(content)),
    ]);
    let cost = json::encoded_len(&message, usize::MAX, 2).ok_or(INVALID)? + 1;
    let info = J::Object(vec![
        ("version".into(), J::String(version)),
        (
            "revision".into(),
            if root.is_none() {
                J::String(REVISION.into())
            } else {
                J::Null
            },
        ),
        ("context_sha256".into(), J::String(digest)),
        ("history_sha256".into(), J::String(history_hash)),
        ("projects".into(), J::Number(PROJECTS.len().to_string())),
        ("message_bytes".into(), J::Number(cost.to_string())),
        (
            "mode".into(),
            J::String(if root.is_some() { "local" } else { "embedded" }.into()),
        ),
    ]);
    Ok(Bundle {
        message,
        cost,
        info,
    })
}

static EMBEDDED: LazyLock<Result<Bundle>> = LazyLock::new(|| build(None));
static LOCAL: OnceLock<Bundle> = OnceLock::new();

/// Called once at standalone worker startup, before history projection. In-flight
/// turns use the same validated snapshot even during a checkout update.
pub fn use_checkout(reader: impl Fn(&str) -> Option<Vec<u8>>) -> Result<()> {
    LOCAL
        .set(build(Some(&reader))?)
        .map_err(|_| "CHOIRBOY_ALREADY_LOADED")
}

fn active() -> Result<&'static Bundle> {
    if let Some(bundle) = LOCAL.get() {
        return Ok(bundle);
    }
    EMBEDDED.as_ref().map_err(|e| *e)
}

pub fn metadata() -> J {
    match active() {
        Ok(bundle) => bundle.info.clone(),
        Err(error) => J::Object(vec![("error".into(), J::String(error.into()))]),
    }
}

pub(crate) fn history_budget(limit: usize) -> Result<usize> {
    limit
        .checked_sub(active()?.cost)
        .filter(|n| *n != 0)
        .ok_or(crate::model_loop::CONTEXT_LIMIT)
}
/// Called on a fresh projection for each turn, including checkpoint resumes.
/// Keep the prefix stable for caching. Neither history nor the contract is edited.
pub(crate) fn attach(view: &mut J, limit: usize) -> Result<()> {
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
    items.insert(position, active()?.message.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_upstream_context_and_license_are_embedded() {
        let text = CORE
            .iter()
            .map(|(_, s)| s.trim_end_matches('\n'))
            .collect::<Vec<_>>()
            .join(SEP)
            + "\n";
        assert_eq!(crate::sha256::hex(text.as_bytes()), SHA256);
        let memory = active()
            .unwrap()
            .message
            .get("content")
            .unwrap()
            .as_str()
            .unwrap();
        assert!(memory.contains(&format!("<choirboy-context>\n{text}</choirboy-context>")));
        let history = memory.split_once("</choirboy-context>\n").unwrap().1;
        assert_eq!(hex(history.trim_end().as_bytes()), HISTORY_SHA256);
        assert_eq!(history.matches("\n## Canon\n").count(), 12);
        assert_eq!(metadata().get("projects").and_then(J::as_u64), Some(12));
        assert!(memory.contains(&format!("context_sha256=\"{SHA256}\"")));
        assert!(
            include_str!("../choirboy/CHOIRBOY-LICENSE.txt")
                .contains("Copyright (c) 2026 howdeploy")
        );
    }

    #[test]
    fn rejects_incomplete_and_stale_sources_before_delivery() {
        assert!(matches!(
            build(Some(&|_| None)),
            Err("CHOIRBOY_SOURCE_UNREADABLE")
        ));
        let read = |name: &str| {
            let item = CORE
                .iter()
                .copied()
                .chain([
                    file!("artifacts/INDEX.md"),
                    file!("artifacts/.artifact-manifest.json"),
                ])
                .find(|(path, _)| *path == name);
            if name.starts_with("research/") {
                return Some(b"stale".to_vec());
            }
            item.map(|(_, text)| text.as_bytes().to_vec())
        };
        assert!(matches!(
            build(Some(&read)),
            Err("CHOIRBOY_STALE_ARTIFACTS")
        ));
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
                assert_eq!(
                    items
                        .iter()
                        .filter(|m| **m == active().unwrap().message)
                        .count(),
                    1
                );
                let inserted = items.remove(index);
                assert_eq!(inserted.get("role").and_then(J::as_str), Some("user"));
                assert_eq!(wire, history);
            }
        }
    }

    #[test]
    fn exact_encoded_size_or_no_delivery() {
        let original = json::parse(r#"[{"role":"user","content":"строка\n\"🙂\""}]"#).unwrap();
        let size = json::stringify(&original).len() + active().unwrap().cost;
        let mut wire = original.clone();
        for limit in [0, active().unwrap().cost, size - 1] {
            assert_eq!(attach(&mut wire, limit), Err("CONTEXT_LIMIT"));
            assert_eq!(wire, original);
        }
        attach(&mut wire, size).unwrap();
        assert_eq!(json::stringify(&wire).len(), size);
    }
}
