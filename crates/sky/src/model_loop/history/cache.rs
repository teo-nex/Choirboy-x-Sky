// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Index committed read pages and keep their positions in sync with history.

use super::*;

pub(super) struct ReadPageEntry {
    msg_idx: usize,
    call_id: String,
    text: String,
}

pub(super) struct CompactableRead {
    pub(super) msg_idx: usize,
    pub(super) call_id: String,
    pub(super) orig_text_len: usize,
    pub(super) path_label: String,
    pub(super) text_val_range: Option<(usize, usize)>,
    pub(super) old_content_esc_len: usize,
}

pub(super) struct ReadRefEntry {
    pub(super) msg_idx: usize,
    pub(super) text_val_range: Option<(usize, usize)>,
    pub(super) old_content_esc_len: usize,
}

/// Incremental metadata index for the committed message array owned by one
/// `model_loop` session (or resumed loop). Eliminates per-turn full-history
/// JSON re-parsing, redundant full-history canonical byte scans, and quadratic
/// compaction re-measurement while keeping every cached entry strictly scoped
/// to live uncompacted messages.
pub(super) struct HistoryCache {
    pub(super) msg_count: usize,
    pub(super) canonical_len: usize,
    pub(super) reads_hydrated: bool,
    pub(super) page_index: HashMap<Arc<ReadPageMeta>, Vec<ReadPageEntry>>,
    pub(super) page_by_msg: HashMap<usize, Arc<ReadPageMeta>>,
    pub(super) compactable_reads: Vec<CompactableRead>,
    pub(super) read_refs: HashMap<String, Vec<ReadRefEntry>>,
}

impl HistoryCache {
    pub(super) fn with_len(msg_count: usize, canonical_len: usize) -> Self {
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

    pub(super) fn find_read_page(&self, meta: &ReadPageMeta, text: &str) -> Option<&str> {
        self.page_index
            .get(meta)?
            .iter()
            .find(|entry| entry.text == text)
            .map(|entry| entry.call_id.as_str())
    }

    pub(super) fn insert_read_page(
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

    pub(super) fn remove_read_page(&mut self, msg_idx: usize) {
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

    pub(super) fn ensure_reads_hydrated(&mut self, committed: &JsonValue) {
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

    pub(super) fn shift_indices_after_removals(&mut self, removed_sorted: &[usize]) {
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

pub(super) fn ensure_len_cache<'a>(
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
