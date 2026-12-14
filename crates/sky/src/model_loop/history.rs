// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\t' | '\n' | '\x0C' | '\r' => 2,
        c if (c as u32) <= 0x1f => 6,
        c => c.len_utf8(),
    }
}

fn escaped_str_len(s: &str, remaining: usize) -> Result<usize, &'static str> {
    crate::json::escaped_len(s, remaining).ok_or(CONTEXT_LIMIT)
}

// Providers that use plaintext reasoning need it back for tool-calling
// continuity, but one uncontrolled chain-of-thought field may not consume the
// whole 192 KiB history in a few turns. The raw turn remains in `turns` for
// audit; committed history keeps a bounded tail because the end is what leads
// into the assistant content and tool calls. ChatGPT Responses continuity does
// not consume this plaintext field: responses.rs reinjects encrypted reasoning
// items independently, keyed by the function-call id.
const COMMITTED_REASONING_MAX_BYTES: usize = 16 * 1024;
const REASONING_ELISION: &str = "[earlier reasoning omitted]\n";

pub(super) fn committed_reasoning(reasoning: &str) -> Cow<'_, str> {
    if escaped_str_len(reasoning, COMMITTED_REASONING_MAX_BYTES).is_ok() {
        return Cow::Borrowed(reasoning);
    }

    // COMMITTED_REASONING_MAX_BYTES is a serialized-string budget, including
    // the surrounding quotes and JSON escaping. Otherwise a control-heavy
    // chain could occupy up to six times its raw UTF-8 length in history.
    let marker_cost: usize = REASONING_ELISION.chars().map(escaped_char_len).sum();
    let mut suffix_cost = 0usize;
    let mut start = reasoning.len();
    for (index, ch) in reasoning.char_indices().rev() {
        let cost = escaped_char_len(ch);
        if 2 + marker_cost + suffix_cost + cost > COMMITTED_REASONING_MAX_BYTES {
            break;
        }
        suffix_cost += cost;
        start = index;
    }
    Cow::Owned(format!("{}{}", REASONING_ELISION, &reasoning[start..]))
}

pub(super) fn canonical_json_len(
    val: &JsonValue,
    depth: usize,
    budget: usize,
) -> Result<usize, &'static str> {
    let remaining = 64usize.checked_sub(depth).ok_or(CONTEXT_LIMIT)?;
    crate::json::encoded_len(val, budget, remaining).ok_or(CONTEXT_LIMIT)
}

// Count the JSON string actually sent in function arguments/tool content. A
// blanket 2x bound rejects valid histories rich in ordinary source text. First
// bound the temporary serialization by the existing history cap; only then
// allocate at most that many bytes and count its exact JSON escaping. The final
// whole-history check and authority/result validation remain unchanged.
#[cfg(test)]
fn canonical_string_len(value: &JsonValue, budget: usize) -> Result<usize, &'static str> {
    let inner_len = canonical_json_len(value, 0, budget)?;
    let serialized = json::stringify_with_capacity(value, inner_len);
    escaped_str_len(&serialized, budget)
}

pub(crate) const REPEATED_READ_PREFIX: &str = "Same file page as earlier code_read ";
pub(crate) const COMPACTED_READ_PREFIX: &str = "Earlier code_read compacted ";
const REPEATED_READ_SUFFIX: &str = ". Use that result for the page text.";
const COMPACT_MIN_TEXT_BYTES: usize = 256;

#[derive(Clone, Eq, Hash, PartialEq)]
struct ReadPageMeta {
    path: String,
    range: [Option<String>; 3],
    sha256: String,
    truncated: bool,
    next: Option<String>,
}

impl ReadPageMeta {
    fn from_result<'a>(args: &JsonValue, result: &'a JsonValue) -> Option<(Self, &'a str)> {
        if result.get("ok")?.as_bool() != Some(true) {
            return None;
        }
        let text = result.get("text")?.as_str()?;
        if text.starts_with(REPEATED_READ_PREFIX) || text.starts_with(COMPACTED_READ_PREFIX) {
            return None;
        }
        let mut range = ["start", "end", "cursor"].map(|key| args.get(key).map(json::stringify));
        if range[0].is_none() && range[2].is_none() {
            range[0] = Some("1".into());
        }
        Some((
            Self {
                path: result.get("path")?.as_str()?.into(),
                range,
                sha256: result.get("sha256")?.as_str()?.into(),
                truncated: result.get("truncated")?.as_bool()?,
                next: result
                    .get("next")
                    .and_then(JsonValue::as_str)
                    .map(str::to_owned),
            },
            text,
        ))
    }
}

fn parse_repeated_read_target(text: &str) -> Option<String> {
    let rest = text.strip_prefix(REPEATED_READ_PREFIX)?;
    let quoted = rest.strip_suffix(REPEATED_READ_SUFFIX)?;
    match json::parse(quoted) {
        Ok(JsonValue::String(id)) => Some(id),
        _ => None,
    }
}

/// Exact inverse of `invalidate_read_references`: matches only the canonical
/// quoted reference string that `invalidate_read_references` would rewrite.
fn exact_canonical_reference(text: &str) -> Option<String> {
    let rest = text.strip_prefix(REPEATED_READ_PREFIX)?;
    let quoted = rest.strip_suffix(REPEATED_READ_SUFFIX)?;
    let Ok(JsonValue::String(id)) = json::parse(quoted) else {
        return None;
    };
    let canonical = json::stringify(&JsonValue::String(id.clone()));
    (canonical == quoted).then_some(id)
}

/// Four consecutive turns spent reading only the same unchanged page.
pub(super) fn stalled_on_read(turns: &[one_turn::Outcome]) -> bool {
    fn page(turn: &one_turn::Outcome) -> Option<(ReadPageMeta, &str)> {
        let [call] = turn.tool_calls.as_slice() else {
            return None;
        };
        let [result] = turn.tool_results.as_slice() else {
            return None;
        };
        if turn.error.is_some() || call.name != "code_read" {
            return None;
        }
        ReadPageMeta::from_result(&call.arguments, result)
    }
    let Some(last) = turns.last_chunk::<4>() else {
        return false;
    };
    let Some(first) = page(&last[0]) else {
        return false;
    };
    last[1..]
        .iter()
        .all(|turn| page(turn).as_ref() == Some(&first))
}

struct ReadPageEntry {
    msg_idx: usize,
    call_id: String,
    text: String,
}

struct CompactableRead {
    msg_idx: usize,
    call_id: String,
    orig_text_len: usize,
    path_label: String,
    text_val_range: Option<(usize, usize)>,
    old_content_esc_len: usize,
}

struct ReadRefEntry {
    msg_idx: usize,
    text_val_range: Option<(usize, usize)>,
    old_content_esc_len: usize,
}

/// Incremental metadata index for the committed message array owned by one
/// `model_loop` session (or resumed loop). Eliminates per-turn full-history
/// JSON re-parsing, redundant full-history canonical byte scans, and quadratic
/// compaction re-measurement while keeping every cached entry strictly scoped
/// to live uncompacted messages.
struct HistoryCache {
    msg_count: usize,
    canonical_len: usize,
    reads_hydrated: bool,
    page_index: HashMap<Arc<ReadPageMeta>, Vec<ReadPageEntry>>,
    page_by_msg: HashMap<usize, Arc<ReadPageMeta>>,
    compactable_reads: Vec<CompactableRead>,
    read_refs: HashMap<String, Vec<ReadRefEntry>>,
}

impl HistoryCache {
    fn with_len(msg_count: usize, canonical_len: usize) -> Self {
        Self {
            msg_count,
            canonical_len,
            reads_hydrated: msg_count == 0,
            page_index: HashMap::new(),
            page_by_msg: HashMap::new(),
            compactable_reads: Vec::new(),
            read_refs: HashMap::new(),
        }
    }

    fn find_read_page(&self, meta: &ReadPageMeta, text: &str) -> Option<&str> {
        self.page_index
            .get(meta)?
            .iter()
            .find(|entry| entry.text == text)
            .map(|entry| entry.call_id.as_str())
    }

    fn insert_read_page(
        &mut self,
        msg_idx: usize,
        call_id: String,
        meta: ReadPageMeta,
        text: String,
    ) {
        let key = Arc::new(meta);
        self.page_by_msg.insert(msg_idx, Arc::clone(&key));
        self.page_index.entry(key).or_default().push(ReadPageEntry {
            msg_idx,
            call_id,
            text,
        });
    }

    fn remove_read_page(&mut self, msg_idx: usize) {
        let Some(key) = self.page_by_msg.remove(&msg_idx) else {
            return;
        };
        if let Some(entries) = self.page_index.get_mut(&key) {
            entries.retain(|entry| entry.msg_idx != msg_idx);
            if entries.is_empty() {
                self.page_index.remove(&key);
            }
        }
    }

    fn ensure_reads_hydrated(&mut self, committed: &JsonValue) {
        if self.reads_hydrated {
            return;
        }
        self.page_index.clear();
        self.page_by_msg.clear();
        self.compactable_reads.clear();
        self.read_refs.clear();

        let Some(messages) = committed.as_array() else {
            self.reads_hydrated = true;
            return;
        };

        // Mirrors the exact assistant -> tool pairing of both `previous_read_pages`
        // and `compact_older_read_history`: `Some(raw_args)` when arguments is a
        // string, `None` when a `code_read` call lacked a string `arguments` field
        // (still eligible for compaction, not for `ReadPage` deduplication).
        let mut pending_reads: HashMap<&str, Option<&str>> = HashMap::new();
        for (msg_idx, message) in messages.iter().enumerate() {
            match message.get("role").and_then(JsonValue::as_str) {
                Some("assistant") => {
                    pending_reads.clear();
                    let calls = message.get("tool_calls").and_then(JsonValue::as_array);
                    for call in calls.into_iter().flatten() {
                        let Some(id) = call.get("id").and_then(JsonValue::as_str) else {
                            continue;
                        };
                        let Some(function) = call.get("function") else {
                            continue;
                        };
                        if function.get("name").and_then(JsonValue::as_str) == Some("code_read") {
                            let args = function.get("arguments").and_then(JsonValue::as_str);
                            pending_reads.insert(id, args);
                        }
                    }
                }
                Some("tool") => {
                    let Some(content) = message.get("content").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    let matched_read = message
                        .get("tool_call_id")
                        .and_then(JsonValue::as_str)
                        .and_then(|id| pending_reads.remove(id).map(|args| (id, args)));
                    let maybe_ref = content.contains(REPEATED_READ_PREFIX);
                    if matched_read.is_none() && !maybe_ref {
                        continue;
                    }
                    let Ok(parsed) = json::parse(content) else {
                        continue;
                    };
                    if maybe_ref
                        && let Some(text) = parsed.get("text").and_then(JsonValue::as_str)
                        && let Some(target_id) = exact_canonical_reference(text)
                        && let Some(old_esc) = crate::json::escaped_len(content, usize::MAX)
                    {
                        self.read_refs
                            .entry(target_id)
                            .or_default()
                            .push(ReadRefEntry {
                                msg_idx,
                                text_val_range: None,
                                old_content_esc_len: old_esc,
                            });
                    }
                    let Some((call_id, raw_args_opt)) = matched_read else {
                        continue;
                    };
                    if parsed.get("ok").and_then(JsonValue::as_bool) != Some(true) {
                        continue;
                    }
                    let Some(orig_text) = parsed.get("text").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    if orig_text.starts_with(REPEATED_READ_PREFIX)
                        || orig_text.starts_with(COMPACTED_READ_PREFIX)
                    {
                        continue;
                    }
                    if orig_text.len() > COMPACT_MIN_TEXT_BYTES
                        && let Some(old_esc) = crate::json::escaped_len(content, usize::MAX)
                    {
                        let path_label = parsed
                            .get("path")
                            .and_then(JsonValue::as_str)
                            .map(|p| json::stringify(&JsonValue::String(p.to_owned())))
                            .unwrap_or_else(|| "\"file\"".to_owned());
                        self.compactable_reads.push(CompactableRead {
                            msg_idx,
                            call_id: call_id.to_owned(),
                            orig_text_len: orig_text.len(),
                            path_label,
                            text_val_range: None,
                            old_content_esc_len: old_esc,
                        });
                    }
                    if let Some(args) = raw_args_opt.and_then(|raw| json::parse(raw).ok())
                        && let Some((meta, text)) = ReadPageMeta::from_result(&args, &parsed)
                    {
                        self.insert_read_page(msg_idx, call_id.to_owned(), meta, text.to_owned());
                    }
                }
                _ => pending_reads.clear(),
            }
        }
        self.reads_hydrated = true;
    }

    fn shift_indices_after_removals(&mut self, removed_sorted: &[usize]) {
        if removed_sorted.is_empty() || !self.reads_hydrated {
            return;
        }
        let shift = |idx: usize| -> Option<usize> {
            match removed_sorted.binary_search(&idx) {
                Ok(_) => None,
                Err(before) => Some(idx - before),
            }
        };
        self.compactable_reads.retain_mut(|entry| {
            let Some(next) = shift(entry.msg_idx) else {
                return false;
            };
            entry.msg_idx = next;
            true
        });
        self.read_refs.retain(|_, entries| {
            entries.retain_mut(|entry| {
                let Some(next) = shift(entry.msg_idx) else {
                    return false;
                };
                entry.msg_idx = next;
                true
            });
            !entries.is_empty()
        });
        self.page_index.retain(|_, entries| {
            entries.retain_mut(|entry| {
                let Some(next) = shift(entry.msg_idx) else {
                    return false;
                };
                entry.msg_idx = next;
                true
            });
            !entries.is_empty()
        });
        let old_by_msg = std::mem::take(&mut self.page_by_msg);
        self.page_by_msg.reserve(old_by_msg.len());
        for (old_idx, meta) in old_by_msg {
            if let Some(next) = shift(old_idx) {
                self.page_by_msg.insert(next, meta);
            }
        }
    }
}

fn ensure_len_cache<'a>(
    committed: &JsonValue,
    notices: &'a mut BudgetNotices,
) -> Result<&'a mut HistoryCache, &'static str> {
    let JsonValue::Array(items) = committed else {
        notices.cache = None;
        return Err(CONTEXT_LIMIT);
    };
    let valid = notices
        .cache
        .as_ref()
        .is_some_and(|c| c.msg_count == items.len());
    if !valid {
        let len = canonical_json_len(committed, 0, usize::MAX)?;
        notices.cache = Some(HistoryCache::with_len(items.len(), len));
    }
    Ok(notices.cache.as_mut().expect("cache just initialized"))
}

fn deduplicate_projected_results(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    projected_results: Vec<JsonValue>,
    budget: usize,
    notices: Option<&mut BudgetNotices>,
) -> Result<Vec<(JsonValue, Option<ReadPageMeta>)>, &'static str> {
    let has_read = turn.tool_calls.iter().any(|call| call.name == "code_read");
    let temp_cache: HistoryCache;
    let cache_ref: Option<&HistoryCache> = if has_read {
        match notices {
            Some(n) => {
                if let JsonValue::Array(items) = committed {
                    let valid = n.cache.as_ref().is_some_and(|c| c.msg_count == items.len());
                    if !valid && let Ok(len) = canonical_json_len(committed, 0, usize::MAX) {
                        n.cache = Some(HistoryCache::with_len(items.len(), len));
                    }
                    if let Some(cache) = &mut n.cache {
                        cache.ensure_reads_hydrated(committed);
                        Some(&*cache)
                    } else {
                        let mut c = HistoryCache::with_len(items.len(), 0);
                        c.reads_hydrated = false;
                        c.ensure_reads_hydrated(committed);
                        temp_cache = c;
                        Some(&temp_cache)
                    }
                } else {
                    None
                }
            }
            None => {
                let mut c = HistoryCache::with_len(committed.as_array().map_or(0, Vec::len), 0);
                c.reads_hydrated = false;
                c.ensure_reads_hydrated(committed);
                temp_cache = c;
                Some(&temp_cache)
            }
        }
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

fn project_history_results_with_cache(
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
fn project_history_results(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
) -> Result<Vec<JsonValue>, &'static str> {
    project_history_results_with_cache(committed, turn, public_checks, budget, None)
        .map(|pairs| pairs.into_iter().map(|(val, _)| val).collect())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ToolTurn {
    Continue,
    Verified { history_retained: bool },
}

// A terminal receipt is runtime evidence. Verify it under the same hard
// raw-result bound as resume, independently of space for model history.
pub(super) fn receipt_budget(verified: bool, history_budget: usize) -> usize {
    if verified {
        crate::sealed::MAX_CONTEXT_BUDGET as usize
    } else {
        history_budget
    }
}

fn replace_text_in_content(
    old_content: &str,
    text_val_range: Option<(usize, usize)>,
    replacement_text: &str,
) -> Option<String> {
    if let Some((start, end)) = text_val_range {
        debug_assert!(start <= end && end <= old_content.len());
        let esc_len = crate::json::escaped_len(replacement_text, usize::MAX)?;
        let mut out = String::with_capacity(start + esc_len + (old_content.len() - end));
        out.push_str(&old_content[..start]);
        crate::json::escape_str_into(replacement_text, &mut out);
        out.push_str(&old_content[end..]);
        return Some(out);
    }
    let Ok(JsonValue::Object(mut fields)) = json::parse(old_content) else {
        return None;
    };
    let (_, value) = fields.iter_mut().find(|(k, _)| k == "text")?;
    *value = JsonValue::String(replacement_text.to_owned());
    Some(json::stringify(&JsonValue::Object(fields)))
}

enum PreparedReadMeta {
    Literal {
        meta: ReadPageMeta,
        text: String,
        path_label: String,
    },
    CompactableOnly {
        orig_text_len: usize,
        path_label: String,
    },
    Reference {
        target_id: String,
    },
}

struct PreparedResult {
    res_canonical: String,
    res_esc_len: usize,
    text_val_range: Option<(usize, usize)>,
    read_meta: Option<PreparedReadMeta>,
}

/// Pre-serialized, pre-measured incoming turn constructed once per commit so
/// neither the fast path nor compaction ever serializes arguments/results
/// more than once.
struct PreparedTurn<'a> {
    reasoning: Option<Cow<'a, str>>,
    args_canonical: Vec<String>,
    results: Vec<PreparedResult>,
    assistant_len: usize,
    tools_len: usize,
}

impl<'a> PreparedTurn<'a> {
    fn from_projected(
        turn: &'a one_turn::Outcome,
        results: Vec<(JsonValue, Option<ReadPageMeta>)>,
        budget: usize,
    ) -> Result<Self, &'static str> {
        // Base object: {"role":"assistant","content":null,"tool_calls":[]} -> 51 bytes
        let mut assistant_len: usize = 51;
        if let Some(c) = &turn.content {
            let esc = escaped_str_len(c, budget)?;
            assistant_len = assistant_len.checked_sub(4).ok_or(CONTEXT_LIMIT)?;
            assistant_len = assistant_len.checked_add(esc).ok_or(CONTEXT_LIMIT)?;
        }
        let reasoning = if let Some(raw) = &turn.reasoning_content {
            let cr = committed_reasoning(raw);
            assistant_len = assistant_len
                .checked_add(",\"reasoning_content\":".len())
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(escaped_str_len(cr.as_ref(), budget)?)
                .ok_or(CONTEXT_LIMIT)?;
            Some(cr)
        } else {
            None
        };

        let n_calls = turn.tool_calls.len();
        if n_calls > 0 {
            assistant_len = assistant_len
                .checked_add(n_calls - 1)
                .ok_or(CONTEXT_LIMIT)?;
        }

        let mut args_canonical = Vec::with_capacity(n_calls);
        for call in &turn.tool_calls {
            let id_len = escaped_str_len(&call.id, budget)?;
            let name_len = escaped_str_len(&call.name, budget)?;
            let (serialized, args_esc, _) =
                json::stringify_as_escaped_string_bounded(&call.arguments, None, budget, 64)
                    .ok_or(CONTEXT_LIMIT)?;

            let call_len = 59usize
                .checked_add(id_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(name_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(args_esc)
                .ok_or(CONTEXT_LIMIT)?;

            assistant_len = assistant_len.checked_add(call_len).ok_or(CONTEXT_LIMIT)?;
            if assistant_len > budget {
                return Err(CONTEXT_LIMIT);
            }
            args_canonical.push(serialized);
        }

        let mut tools_len: usize = 0;
        let mut prepared_results = Vec::with_capacity(results.len());
        for (i, (mut projected, literal_meta)) in results.into_iter().enumerate() {
            let call = turn.tool_calls.get(i).ok_or(CONTEXT_LIMIT)?;
            let id_len = escaped_str_len(&call.id, budget)?;

            let text_is_ref = projected
                .get("text")
                .and_then(JsonValue::as_str)
                .is_some_and(|t| t.starts_with(REPEATED_READ_PREFIX));
            let need_span = call.name == "code_read" || text_is_ref;

            let (res_canonical, res_esc_len, text_val_range) =
                json::stringify_as_escaped_string_bounded(
                    &projected,
                    need_span.then_some("text"),
                    budget,
                    64,
                )
                .ok_or(CONTEXT_LIMIT)?;

            let tool_len = 42usize
                .checked_add(id_len)
                .ok_or(CONTEXT_LIMIT)?
                .checked_add(res_esc_len)
                .ok_or(CONTEXT_LIMIT)?;

            tools_len = tools_len
                .checked_add(1)
                .and_then(|t| t.checked_add(tool_len))
                .ok_or(CONTEXT_LIMIT)?;
            if 2usize
                .checked_add(assistant_len)
                .and_then(|t| t.checked_add(tools_len))
                .is_none_or(|t| t > budget)
            {
                return Err(CONTEXT_LIMIT);
            }

            // Move the owned `text` String out of `projected` without cloning.
            let read_meta = if let Some(meta) = literal_meta {
                let path_label = json::stringify(&JsonValue::String(meta.path.clone()));
                let moved_text = if let JsonValue::Object(fields) = &mut projected
                    && let Some((_, JsonValue::String(s))) =
                        fields.iter_mut().find(|(k, _)| k == "text")
                {
                    std::mem::take(s)
                } else {
                    String::new()
                };
                Some(PreparedReadMeta::Literal {
                    meta,
                    text: moved_text,
                    path_label,
                })
            } else if let Some(text) = projected.get("text").and_then(JsonValue::as_str) {
                if let Some(target_id) = exact_canonical_reference(text) {
                    Some(PreparedReadMeta::Reference { target_id })
                } else if call.name == "code_read"
                    && projected.get("ok").and_then(JsonValue::as_bool) == Some(true)
                    && text.len() > COMPACT_MIN_TEXT_BYTES
                    && !text.starts_with(REPEATED_READ_PREFIX)
                    && !text.starts_with(COMPACTED_READ_PREFIX)
                {
                    let path_label = projected
                        .get("path")
                        .and_then(JsonValue::as_str)
                        .map(|p| json::stringify(&JsonValue::String(p.to_owned())))
                        .unwrap_or_else(|| "\"file\"".to_owned());
                    Some(PreparedReadMeta::CompactableOnly {
                        orig_text_len: text.len(),
                        path_label,
                    })
                } else {
                    None
                }
            } else {
                None
            };

            prepared_results.push(PreparedResult {
                res_canonical,
                res_esc_len,
                text_val_range,
                read_meta,
            });
        }

        Ok(Self {
            reasoning,
            args_canonical,
            results: prepared_results,
            assistant_len,
            tools_len,
        })
    }

    #[cfg(test)]
    fn from_slices(
        turn: &'a one_turn::Outcome,
        results: &[JsonValue],
        budget: usize,
    ) -> Result<Self, &'static str> {
        let pairs = results.iter().cloned().map(|v| (v, None)).collect();
        Self::from_projected(turn, pairs, budget)
    }

    fn total_for(
        &self,
        base_len: usize,
        old_count: usize,
        budget: usize,
    ) -> Result<usize, &'static str> {
        if base_len > budget {
            return Err(CONTEXT_LIMIT);
        }
        let comma = usize::from(old_count > 0);
        base_len
            .checked_add(comma)
            .and_then(|t| t.checked_add(self.assistant_len))
            .and_then(|t| t.checked_add(self.tools_len))
            .filter(|&t| t <= budget)
            .ok_or(CONTEXT_LIMIT)
    }
}

// When appending the next tool turn would exceed the context budget, replace
// the body text of the oldest committed `code_read` tool messages with short
// stubs until the new exchange fits. Leaves system/user messages, mutations,
// verification receipts, and any read page referenced by the current turn
// intact. Never runs when the turn already fits, preserving prompt-cache
// prefixes on the fast path.
//
// Operates without cloning `committed`: tracks exact canonical byte deltas in
// O(1) per compacted message and stages edits in memory, mutating `committed`
// and `notices.cache` in place only once the final history fits within budget.
fn compact_older_read_history(
    committed: &mut JsonValue,
    prepared: &PreparedTurn<'_>,
    protected_ids: &HashSet<String>,
    budget: usize,
    notices: &mut BudgetNotices,
) -> Option<usize> {
    let base_len = {
        let cache = ensure_len_cache(committed, notices).ok()?;
        cache.canonical_len
    };
    let orig_count = match committed {
        JsonValue::Array(messages) => messages.len(),
        _ => return None,
    };

    let mut cand_len = base_len;
    let mut cand_count = orig_count;

    // 1. Account for removing optional budget notices without mutating yet.
    let mut removed_notices = notices.indices.clone();
    removed_notices.sort_unstable();
    removed_notices.dedup();
    if !removed_notices.is_empty() {
        let JsonValue::Array(messages) = &*committed else {
            return None;
        };
        let mut notices_bytes = 0usize;
        for &idx in &removed_notices {
            let msg = messages.get(idx)?;
            let msg_len = canonical_json_len(msg, 1, usize::MAX).ok()?;
            notices_bytes = notices_bytes.checked_add(msg_len)?;
        }
        let next_count = orig_count.checked_sub(removed_notices.len())?;
        let removed_commas = orig_count
            .saturating_sub(1)
            .checked_sub(next_count.saturating_sub(1))?;
        cand_len = cand_len
            .checked_sub(notices_bytes)?
            .checked_sub(removed_commas)?;
        cand_count = next_count;

        if let Ok(final_len) = prepared.total_for(cand_len, cand_count, budget) {
            if let JsonValue::Array(messages) = committed {
                for &idx in removed_notices.iter().rev() {
                    messages.remove(idx);
                }
            }
            if let Some(cache) = &mut notices.cache {
                cache.msg_count = cand_count;
                cache.canonical_len = cand_len;
                cache.shift_indices_after_removals(&removed_notices);
            }
            notices.indices.clear();
            return Some(final_len);
        }
    }

    // 2. Ensure the read/reference index is hydrated, then stage compactions in
    // ascending message-index order with O(1) exact canonical byte deltas.
    {
        let cache = notices.cache.as_mut()?;
        cache.ensure_reads_hydrated(committed);
    }

    let JsonValue::Array(messages) = &*committed else {
        return None;
    };
    let cache = notices.cache.as_ref()?;

    let mut staged_edits: Vec<(usize, String)> = Vec::new();
    let mut compacted_positions: Vec<usize> = Vec::new(); // indices into cache.compactable_reads
    let mut compacted_msg_indices: Vec<usize> = Vec::new();
    let mut invalidated_targets: Vec<(String, usize)> = Vec::new();
    let mut compacted_reads: usize = 0;
    let mut saved_bytes: usize = 0;

    let ref_stub = format!("{COMPACTED_READ_PREFIX}(referenced page); re-read the required range.");

    for (pos, entry) in cache.compactable_reads.iter().enumerate() {
        if protected_ids.contains(&entry.call_id) {
            continue;
        }
        let stub = format!(
            "{COMPACTED_READ_PREFIX}({} bytes for {}) to fit context budget; re-read a specific line range if needed.",
            entry.orig_text_len, entry.path_label
        );
        if stub.len() >= entry.orig_text_len {
            continue;
        }
        let Some(old_content) = messages[entry.msg_idx]
            .get("content")
            .and_then(JsonValue::as_str)
        else {
            continue;
        };
        let Some(new_content) = replace_text_in_content(old_content, entry.text_val_range, &stub)
        else {
            continue;
        };
        if new_content.len() >= old_content.len() {
            continue;
        }
        let new_content_esc_len = crate::json::escaped_len(&new_content, usize::MAX)?;
        let delta = old_content.len() - new_content.len();

        cand_len = cand_len
            .checked_sub(entry.old_content_esc_len)?
            .checked_add(new_content_esc_len)?;
        staged_edits.push((entry.msg_idx, new_content));
        compacted_positions.push(pos);
        compacted_msg_indices.push(entry.msg_idx);
        compacted_reads += 1;
        saved_bytes += delta;

        // Invalidate only later tool messages that reference `entry.call_id`.
        if let Some(refs) = cache.read_refs.get(&entry.call_id) {
            let mut any_invalidated = false;
            for r in refs {
                if r.msg_idx <= entry.msg_idx {
                    continue;
                }
                let Some(old_ref_content) = messages[r.msg_idx]
                    .get("content")
                    .and_then(JsonValue::as_str)
                else {
                    continue;
                };
                let Some(new_ref_content) =
                    replace_text_in_content(old_ref_content, r.text_val_range, &ref_stub)
                else {
                    continue;
                };
                let new_ref_esc_len = crate::json::escaped_len(&new_ref_content, usize::MAX)?;
                cand_len = cand_len
                    .checked_sub(r.old_content_esc_len)?
                    .checked_add(new_ref_esc_len)?;
                staged_edits.push((r.msg_idx, new_ref_content));
                any_invalidated = true;
            }
            if any_invalidated {
                invalidated_targets.push((entry.call_id.clone(), entry.msg_idx));
            }
        }

        if let Ok(final_len) = prepared.total_for(cand_len, cand_count, budget) {
            // Commit staged edits in place BEFORE removing notice indices so
            // pre-removal indices remain valid.
            if let JsonValue::Array(messages_mut) = committed {
                for (msg_idx, new_content) in staged_edits {
                    if let JsonValue::Object(fields) = &mut messages_mut[msg_idx]
                        && let Some((_, value)) = fields.iter_mut().find(|(k, _)| k == "content")
                    {
                        *value = JsonValue::String(new_content);
                    }
                }
                for &idx in removed_notices.iter().rev() {
                    messages_mut.remove(idx);
                }
            }

            if let Some(cache_mut) = &mut notices.cache {
                // Remove compacted entries in reverse positional order.
                for pos in compacted_positions.into_iter().rev() {
                    cache_mut.compactable_reads.remove(pos);
                }
                for msg_idx in compacted_msg_indices {
                    cache_mut.remove_read_page(msg_idx);
                }
                for (target_id, after_idx) in invalidated_targets {
                    if let Some(refs) = cache_mut.read_refs.get_mut(&target_id) {
                        refs.retain(|r| r.msg_idx <= after_idx);
                        if refs.is_empty() {
                            cache_mut.read_refs.remove(&target_id);
                        }
                    }
                }
                cache_mut.msg_count = cand_count;
                cache_mut.canonical_len = cand_len;
                cache_mut.shift_indices_after_removals(&removed_notices);
            }

            notices.indices.clear();
            crate::telemetry::emit(
                "history_compacted",
                &[
                    ("compacted_reads", crate::telemetry::number(compacted_reads)),
                    ("saved_bytes", crate::telemetry::number(saved_bytes)),
                ],
            );
            return Some(final_len);
        }
    }

    None
}

fn commit_deduplicated_results(
    notices: &mut BudgetNotices,
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    complete: bool,
    results: Result<Vec<(JsonValue, Option<ReadPageMeta>)>, &'static str>,
    budget: usize,
    deadline: Deadline,
    cancel: &AtomicBool,
) -> Result<ToolTurn, &'static str> {
    let append = results.and_then(|results| {
        let (base_len, old_count) = {
            let cache = ensure_len_cache(committed, notices)?;
            (cache.canonical_len, cache.msg_count)
        };
        // Capture protected reference targets before `results` is moved into `PreparedTurn`.
        let mut protected_ids: HashSet<String> = HashSet::new();
        for (res, _) in &results {
            if let Some(text) = res.get("text").and_then(JsonValue::as_str)
                && let Some(id) = parse_repeated_read_target(text)
            {
                protected_ids.insert(id);
            }
        }
        let prepared = PreparedTurn::from_projected(turn, results, budget)?;
        let len = match prepared.total_for(base_len, old_count, budget) {
            Ok(len) => len,
            Err(CONTEXT_LIMIT) if !complete => {
                compact_older_read_history(committed, &prepared, &protected_ids, budget, notices)
                    .ok_or(CONTEXT_LIMIT)?
            }
            Err(error) => return Err(error),
        };
        append_prepared_history(committed, turn, prepared, budget, len, notices)
    });
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    if Instant::now() >= deadline {
        return Err(DEADLINE_EXCEEDED);
    }
    match append {
        Ok(()) if complete => Ok(ToolTurn::Verified {
            history_retained: true,
        }),
        Ok(()) => Ok(ToolTurn::Continue),
        Err(CONTEXT_LIMIT) if complete => Ok(ToolTurn::Verified {
            history_retained: false,
        }),
        Err(error) => Err(error),
    }
}

/// Commit a turn whose raw tool receipts have ALREADY been validated and
/// projected via `model_tool_result::project` under `receipt_budget(complete, budget)`.
/// Eliminates the second redundant `model_tool_result::validate` pass in `Session::consume`.
pub(super) fn commit_projected_tool_turn(
    notices: &mut BudgetNotices,
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    projected_results: Vec<JsonValue>,
    complete: bool,
    budget: usize,
    deadline: Deadline,
    cancel: &AtomicBool,
) -> Result<ToolTurn, &'static str> {
    let results = deduplicate_projected_results(
        committed,
        turn,
        projected_results,
        receipt_budget(complete, budget),
        Some(notices),
    );
    commit_deduplicated_results(
        notices, committed, turn, complete, results, budget, deadline, cancel,
    )
}

// Call only after validating the raw receipts, matching call IDs, and
// checking the tool session. The raw turn is always retained for audit and
// delivery. Only a next model request needs the projected exchange to fit.
pub(super) fn commit_validated_tool_turn(
    notices: &mut BudgetNotices,
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    checks: &[String],
    budget: usize,
    deadline: Deadline,
    cancel: &AtomicBool,
) -> Result<ToolTurn, &'static str> {
    let complete = crate::model_completion::verified(turn, checks);
    let results = project_history_results_with_cache(
        committed,
        turn,
        checks,
        receipt_budget(complete, budget),
        Some(notices),
    );
    commit_deduplicated_results(
        notices, committed, turn, complete, results, budget, deadline, cancel,
    )
}

pub(super) fn report_history_limit(history: &JsonValue, limit: usize) {
    if let Ok(history_bytes) = canonical_json_len(history, 0, limit) {
        crate::live_log::eprint_line(&format!(
            "{{\"event\":\"context_limit\",\"stage\":\"append_tool_history\",\"limit_bytes\":{limit},\"history_bytes\":{history_bytes}}}"
        ));
    }
}

// Exact serialized-length accounting for the correction history without
// cloning it. Appending one element to a JSON array adds exactly the element's
// canonical length plus one separator comma when the array is non-empty, so
// measuring the array that would result from appending `partial` to
// `committed` can be done by reference with identical arithmetic. Mirrors the
// legacy clone-then-measure path exactly, including its quirks: the partial is
// appended only when committed is an array (committed always is one here), and
// any length above the budget is CONTEXT_LIMIT. Returns the combined canonical
// length and the resulting element count.
#[cfg(test)]
pub(super) fn correction_committed_len(
    committed: &JsonValue,
    partial: Option<&JsonValue>,
    budget: usize,
) -> Result<(usize, usize), &'static str> {
    let base_len = canonical_json_len(committed, 0, budget)?;
    let base_count = match committed {
        JsonValue::Array(a) => a.len(),
        _ => 0,
    };
    let Some(partial) = partial else {
        return Ok((base_len, base_count));
    };
    if !matches!(committed, JsonValue::Array(_)) {
        return Ok((base_len, base_count));
    }
    let partial_len = canonical_json_len(partial, 0, budget)?;
    let comma = if base_count > 0 { 1usize } else { 0usize };
    let combined = base_len
        .checked_add(comma)
        .and_then(|l| l.checked_add(partial_len))
        .filter(|&l| l <= budget)
        .ok_or(CONTEXT_LIMIT)?;
    Ok((combined, base_count + 1))
}

/// Atomically validate and append an optional partial assistant message plus a
/// feedback message while maintaining the incremental `HistoryCache` in O(|new|).
pub(super) fn append_feedback_tracked(
    notices: &mut BudgetNotices,
    committed: &mut JsonValue,
    partial: Option<JsonValue>,
    feedback: JsonValue,
    budget: usize,
) -> Result<(), &'static str> {
    let (base_len, base_count) = if matches!(committed, JsonValue::Array(_)) {
        let cache = ensure_len_cache(committed, notices)?;
        if cache.canonical_len > budget {
            return Err(CONTEXT_LIMIT);
        }
        (cache.canonical_len, cache.msg_count)
    } else {
        let base_len = canonical_json_len(committed, 0, budget)?;
        (base_len, 0)
    };

    let (used, count) = if let Some(p) = &partial
        && matches!(committed, JsonValue::Array(_))
    {
        let partial_len = canonical_json_len(p, 0, budget)?;
        let comma = usize::from(base_count > 0);
        let combined = base_len
            .checked_add(comma)
            .and_then(|l| l.checked_add(partial_len))
            .filter(|&l| l <= budget)
            .ok_or(CONTEXT_LIMIT)?;
        (combined, base_count + 1)
    } else {
        (base_len, base_count)
    };

    let needed = canonical_json_len(&feedback, 0, budget)?;
    let final_len = used
        .checked_add(usize::from(count > 0))
        .and_then(|n| n.checked_add(needed))
        .filter(|&n| n <= budget)
        .ok_or(CONTEXT_LIMIT)?;

    let JsonValue::Array(messages) = committed else {
        return Err(PROTOCOL_ERROR);
    };
    messages.extend(partial);
    messages.push(feedback);
    if let Some(cache) = &mut notices.cache {
        cache.msg_count = messages.len();
        cache.canonical_len = final_len;
    }
    Ok(())
}

#[cfg(test)]
fn history_pair_len(
    committed: &JsonValue,
    turn: &one_turn::Outcome,
    public_checks: &[String],
    budget: usize,
) -> Result<usize, &'static str> {
    let results = project_history_results(committed, turn, public_checks, budget)?;
    projected_pair_len(committed, turn, &results, budget)
}

#[cfg(test)]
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

fn append_prepared_history(
    committed: &mut JsonValue,
    turn: &one_turn::Outcome,
    prepared: PreparedTurn<'_>,
    budget: usize,
    projected_len: usize,
    notices: &mut BudgetNotices,
) -> Result<(), &'static str> {
    let (base_len, old_count) = {
        let cache = ensure_len_cache(committed, notices)?;
        if cache.canonical_len > budget {
            return Err(CONTEXT_LIMIT);
        }
        (cache.canonical_len, cache.msg_count)
    };

    let mut tool_calls_arr = Vec::with_capacity(turn.tool_calls.len());
    for (call, args_canonical) in turn.tool_calls.iter().zip(prepared.args_canonical) {
        let func_obj = JsonValue::Object(vec![
            ("name".to_string(), JsonValue::String(call.name.clone())),
            ("arguments".to_string(), JsonValue::String(args_canonical)),
        ]);
        let tc_obj = JsonValue::Object(vec![
            ("id".to_string(), JsonValue::String(call.id.clone())),
            (
                "type".to_string(),
                JsonValue::String("function".to_string()),
            ),
            ("function".to_string(), func_obj),
        ]);
        tool_calls_arr.push(tc_obj);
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

    if let Some(reasoning) = prepared.reasoning
        && let JsonValue::Object(fields) = &mut assistant_msg
    {
        fields.push((
            "reasoning_content".to_string(),
            JsonValue::String(reasoning.into_owned()),
        ));
    }

    let mut tool_msgs = Vec::with_capacity(prepared.results.len());
    let mut pending_meta: Vec<(
        usize,
        String,
        usize,
        Option<(usize, usize)>,
        Option<PreparedReadMeta>,
    )> = Vec::with_capacity(prepared.results.len());
    let first_tool_msg_idx = old_count + 1;

    for (offset, (call, res)) in turn.tool_calls.iter().zip(prepared.results).enumerate() {
        let tool_msg = JsonValue::Object(vec![
            ("role".to_string(), JsonValue::String("tool".to_string())),
            (
                "tool_call_id".to_string(),
                JsonValue::String(call.id.clone()),
            ),
            ("content".to_string(), JsonValue::String(res.res_canonical)),
        ]);
        tool_msgs.push(tool_msg);
        if res.read_meta.is_some() {
            pending_meta.push((
                first_tool_msg_idx + offset,
                call.id.clone(),
                res.res_esc_len,
                res.text_val_range,
                res.read_meta,
            ));
        }
    }

    // Exact canonical length of the constructed array: `PreparedTurn` measured
    // every fixed schema key and every serialized argument/result string in its
    // single bounded pass, so combining `base_len + comma + assistant_len +
    // tools_len` avoids rescanning the newly built suffix a second time while
    // keeping the exact CONTEXT_LIMIT and PROTOCOL_ERROR invariants.
    let actual_len = base_len
        .checked_add(usize::from(old_count > 0))
        .and_then(|t| t.checked_add(prepared.assistant_len))
        .and_then(|t| t.checked_add(prepared.tools_len))
        .filter(|&t| t <= budget)
        .ok_or(CONTEXT_LIMIT)?;
    if actual_len != projected_len {
        return Err(PROTOCOL_ERROR);
    }

    let JsonValue::Array(messages) = committed else {
        return Err(CONTEXT_LIMIT);
    };
    messages.push(assistant_msg);
    messages.extend(tool_msgs);
    let new_count = messages.len();

    if let Some(cache) = &mut notices.cache {
        cache.msg_count = new_count;
        cache.canonical_len = actual_len;
        if cache.reads_hydrated {
            for (msg_idx, call_id, res_esc_len, text_val_range, meta) in pending_meta {
                match meta {
                    Some(PreparedReadMeta::Literal {
                        meta,
                        text,
                        path_label,
                    }) => {
                        let orig_text_len = text.len();
                        cache.insert_read_page(msg_idx, call_id.clone(), meta, text);
                        if orig_text_len > COMPACT_MIN_TEXT_BYTES {
                            cache.compactable_reads.push(CompactableRead {
                                msg_idx,
                                call_id,
                                orig_text_len,
                                path_label,
                                text_val_range,
                                old_content_esc_len: res_esc_len,
                            });
                        }
                    }
                    Some(PreparedReadMeta::CompactableOnly {
                        orig_text_len,
                        path_label,
                    }) => {
                        cache.compactable_reads.push(CompactableRead {
                            msg_idx,
                            call_id,
                            orig_text_len,
                            path_label,
                            text_val_range,
                            old_content_esc_len: res_esc_len,
                        });
                    }
                    Some(PreparedReadMeta::Reference { target_id }) => {
                        cache
                            .read_refs
                            .entry(target_id)
                            .or_default()
                            .push(ReadRefEntry {
                                msg_idx,
                                text_val_range,
                                old_content_esc_len: res_esc_len,
                            });
                    }
                    None => {}
                }
            }
        }
    }
    Ok(())
}

// Construct and admit the assistant/tool history pair without deep-cloning
// the committed history. Retained as the direct test entry point for
// append_accounting tests.
#[cfg(test)]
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

// Two append-only reminders for long jobs. A reminder is optional: it cannot
// displace task evidence, change the contract, or prevent a legal tool call.
fn budget_stage(used: usize, limit: usize, minimum: usize) -> u8 {
    if limit < minimum || limit == usize::MAX {
        return 0;
    }
    if used >= limit - limit / 5 {
        2
    } else if used >= limit.div_ceil(2) {
        1
    } else {
        0
    }
}

#[derive(Default)]
pub(super) struct BudgetNotices {
    stage: u8,
    // These are positions of notices inserted by this run. User input is never identified by text.
    indices: Vec<usize>,
    cache: Option<HistoryCache>,
}

impl BudgetNotices {
    pub(super) fn invalidate_cache(&mut self) {
        self.cache = None;
    }
}

pub(super) fn append_budget_notice(
    history: &mut JsonValue,
    limits: &Limits,
    turns: usize,
    calls: usize,
    notices: &mut BudgetNotices,
) {
    let stage = budget_stage(turns, limits.max_turns, 12).max(budget_stage(
        calls,
        limits.max_tool_calls,
        24,
    ));
    if stage <= notices.stage {
        return;
    }
    notices.stage = stage;
    let mut remaining = Vec::new();
    if limits.max_turns > 0 {
        remaining.push(format!(
            "{} model turns",
            limits.max_turns.saturating_sub(turns)
        ));
    }
    if limits.max_tool_calls != usize::MAX {
        remaining.push(format!(
            "{} tool calls",
            limits.max_tool_calls.saturating_sub(calls)
        ));
    }
    let note = JsonValue::Object(vec![
        ("role".into(), JsonValue::String("user".into())),
        (
            "content".into(),
            JsonValue::String(format!(
                "Sky budget remaining: {}. Use evidence already collected. Narrow any further reads to missing facts and reserve calls to deliver and verify the requested result.",
                remaining.join(", ")
            )),
        ),
    ]);
    let Ok(note_len) = canonical_json_len(&note, 1, limits.max_context_bytes) else {
        return;
    };
    let Ok(cache) = ensure_len_cache(history, notices) else {
        return;
    };
    let sep = usize::from(cache.msg_count > 0);
    let Some(new_len) = cache
        .canonical_len
        .checked_add(sep)
        .and_then(|l| l.checked_add(note_len))
        .filter(|&l| l <= limits.max_context_bytes)
    else {
        return;
    };
    if let JsonValue::Array(items) = history {
        items.push(note);
        let new_idx = items.len() - 1;
        cache.msg_count = items.len();
        cache.canonical_len = new_len;
        notices.indices.push(new_idx);
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
