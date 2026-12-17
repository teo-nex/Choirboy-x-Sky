//! A dynamic tool may hide Sky's MCP description, including the @exec hint.
//! Codex starts the yield timer before calling the tool. Set its fallback
//! during registration, without enabling Code Mode or overriding a choice.
use toml_edit::{DocumentMut, InlineTable, Item, Value};

const LEGACY_MS: i64 = 120_000;
const WAIT_MS: i64 = 300_000;
const KEY: &str = "default_exec_yield_time_ms";

fn replace(item: &mut Item, mut value: Value) {
    if let Some(old) = item.as_value() {
        *value.decor_mut() = old.decor().clone();
    }
    *item = Item::Value(value);
}

/// Return the original representation only when Sky added the setting.
/// Save this in the installation receipt, never in the user's TOML.
pub(super) fn install(doc: &mut DocumentMut, previous: Option<&str>) -> Option<&'static str> {
    let features = doc.get_mut("features")?.as_table_like_mut()?;
    // Code Mode Only also exposes exec even without a code_mode flag.
    let only = features.get("code_mode_only").and_then(Item::as_bool) == Some(true);
    if only && !features.contains_key("code_mode") {
        let mut table = InlineTable::new();
        table.insert(KEY, WAIT_MS.into());
        features.insert("code_mode", toml_edit::value(table));
        return Some("300000:absent");
    }
    let item = features.get_mut("code_mode")?;
    if item.as_bool() == Some(true) {
        let mut table = InlineTable::new();
        table.insert("enabled", true.into());
        table.insert(KEY, WAIT_MS.into());
        replace(item, Value::InlineTable(table));
        return Some("300000:bool");
    }
    let table = item.as_table_like_mut()?;
    if !table.get("enabled").and_then(Item::as_bool).unwrap_or(only) {
        return None;
    }
    if let Some(item) = table.get_mut(KEY) {
        // Only migrate an unchanged fallback owned by a pre-300s receipt.
        let origin = match previous {
            Some("bool") => "300000:bool",
            Some("table") => "300000:table",
            Some("absent") => "300000:absent",
            _ => return None,
        };
        if item.as_integer() != Some(LEGACY_MS) {
            return None;
        }
        replace(item, WAIT_MS.into());
        return Some(origin);
    }
    table.insert(KEY, toml_edit::value(WAIT_MS));
    Some("300000:table")
}

pub(super) fn uninstall(doc: &mut DocumentMut, original: Option<&str>) -> bool {
    let (original, expected) = match original.and_then(|s| s.strip_prefix("300000:")) {
        Some(origin) => (Some(origin), WAIT_MS),
        None => (original, LEGACY_MS),
    };
    let Some("bool" | "table" | "absent") = original else {
        return false;
    };
    let Some(features) = doc.get_mut("features").and_then(Item::as_table_like_mut) else {
        return false;
    };
    let Some(item) = features.get_mut("code_mode") else {
        return false;
    };
    let Some(table) = item.as_table_like_mut() else {
        return false;
    };
    if table.get(KEY).and_then(Item::as_integer) != Some(expected) {
        return false;
    }
    table.remove(KEY);
    if original == Some("absent") && table.is_empty() {
        features.remove("code_mode");
    } else if original == Some("bool")
        && table.len() == 1
        && table.get("enabled").and_then(Item::as_bool) == Some(true)
        && item.is_inline_table()
    {
        replace(item, true.into());
    }
    true
}

// toml_edit serializes with LF and adds a trailing newline. Keep the
// operator's line endings when the only change is the Code Mode setting.
pub(super) fn render(doc: &DocumentMut, original: &str) -> String {
    let mut text = doc.to_string();
    if !original.ends_with('\n') && text.ends_with('\n') {
        text.pop();
    }
    if original
        .lines()
        .next()
        .is_some_and(|line| original[line.len()..].starts_with("\r\n"))
    {
        text = text.replace('\n', "\r\n");
    }
    text
}
