//! Keeps an orient brief within its word budget.
//!
//! Sections are capped by item count and words, hits are truncated or dropped, and the focal
//! entry's fields, body and meta records are trimmed. Everything dropped is listed as left out.

use crate::orient::sources::{
    filter_meta_tail_with_caps, meta_record_words, normalize_meta_kind,
    record_omitted_meta_left_out, select_meta_within_words,
};
use fes2_model::{
    EntryHit, EntryProjection, KbSchema, LeftOutItem, OrientProfileSpec, OrientSectionSpec,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct SectionBudgetTracker<'a> {
    pub used_words: &'a mut usize,
    pub budget: usize,
    pub left_out: &'a mut Vec<LeftOutItem>,
}

pub(crate) fn effective_priority_kinds<'a>(
    prof: &'a OrientProfileSpec,
    sec_opt: Option<&'a OrientSectionSpec>,
) -> &'a [String] {
    if let Some(sec) = sec_opt {
        if !sec.priority_kinds.is_empty() {
            return &sec.priority_kinds;
        }
    }
    &prof.priority_kinds
}

pub(crate) fn omit_orient_detail_fields(
    focal: &mut EntryProjection,
    schema: Option<&KbSchema>,
    section_name: &str,
    allowed_fields: &[String],
    left_out: &mut Vec<LeftOutItem>,
) {
    let to_omit: Vec<String> = focal
        .fields
        .keys()
        .filter(|k| {
            fes2_model::is_detail_field(schema, &focal.entry_type, k)
                && !allowed_fields.iter().any(|allowed| allowed == *k)
        })
        .cloned()
        .collect();
    for fname in to_omit {
        focal.fields.remove(&fname);
        if !focal.omitted.contains(&fname) {
            focal.omitted.push(fname.clone());
        }
        left_out.push(LeftOutItem {
            section: section_name.to_owned(),
            id: format!("{}:{}", focal.kb, focal.id),
            reason: format!("omitted detail field '{fname}' (opt-in)"),
        });
    }
}

pub(crate) fn apply_focal_section_filters(
    focal: &mut EntryProjection,
    prof: &OrientProfileSpec,
    sec: &OrientSectionSpec,
    left_out: &mut Vec<LeftOutItem>,
) {
    if !sec.keep.is_empty() {
        focal.fields.retain(|k, _| {
            sec.keep.iter().any(|allowed| allowed == k)
                || prof.fields.iter().any(|allowed| allowed == k)
        });
    }
    let word_cap = sec.meta_tail_cap_words.or(prof.meta_tail_cap_words);
    let priority_kinds = effective_priority_kinds(prof, Some(sec));
    if !sec.meta_tail.is_empty() || word_cap.is_some() || !priority_kinds.is_empty() {
        let records = std::mem::take(&mut focal.meta_tail);
        let (selected, omitted) =
            filter_meta_tail_with_caps(records, &sec.meta_tail, word_cap, priority_kinds);
        focal.meta_tail = selected;
        if !omitted.is_empty() {
            record_omitted_meta_left_out(&focal.kb, &focal.id, &sec.name, &omitted, left_out);
            focal.meta_tail_omitted = omitted;
        }
    }
}

pub(crate) fn apply_profile_meta_tail_filters(
    focal: &mut EntryProjection,
    prof: &OrientProfileSpec,
    focal_sec_name: &str,
    left_out: &mut Vec<LeftOutItem>,
) {
    if prof.meta_tail_cap_words.is_some() || !prof.priority_kinds.is_empty() {
        let records = std::mem::take(&mut focal.meta_tail);
        let (selected, omitted) = filter_meta_tail_with_caps(
            records,
            &BTreeMap::new(),
            prof.meta_tail_cap_words,
            &prof.priority_kinds,
        );
        focal.meta_tail = selected;
        if !omitted.is_empty() {
            record_omitted_meta_left_out(&focal.kb, &focal.id, focal_sec_name, &omitted, left_out);
            focal.meta_tail_omitted = omitted;
        }
    }
}

pub(crate) fn apply_section_caps_and_budget(
    raw_hits: Vec<EntryHit>,
    sec: &OrientSectionSpec,
    tracker: &mut SectionBudgetTracker<'_>,
) -> Vec<EntryHit> {
    let mut sec_hits = Vec::new();
    let mut sec_words = 0usize;
    for (idx, mut hit) in raw_hits.into_iter().enumerate() {
        if let Some(max_items) = sec.max {
            if idx >= max_items {
                tracker.left_out.push(LeftOutItem {
                    section: sec.name.clone(),
                    id: hit.entry_ref,
                    reason: format!("exceeded {max_items}-item section max"),
                });
                continue;
            }
        }
        let est_words = hit_estimated_words(&hit);
        let cap_avail = sec.cap_words.map(|c| c.saturating_sub(sec_words));
        let budget_avail = tracker.budget.saturating_sub(*tracker.used_words);
        let effective_avail = cap_avail.map_or(budget_avail, |c| c.min(budget_avail));

        if est_words > effective_avail {
            if let Some(trimmed) = try_truncate_file_hit(
                &mut hit,
                effective_avail,
                sec,
                tracker.budget,
                tracker.left_out,
            ) {
                if !sec.keep.is_empty() {
                    hit.fields
                        .retain(|k, _| sec.keep.iter().any(|allowed| allowed == k));
                }
                sec_words += trimmed;
                *tracker.used_words += trimmed;
                sec_hits.push(hit);
                continue;
            }
            let reason = match sec.cap_words {
                Some(cap) if sec_words + est_words > cap => {
                    format!("exceeded {cap}-word section cap")
                }
                _ => format!("exceeded {}-word budget", tracker.budget),
            };
            tracker.left_out.push(LeftOutItem {
                section: sec.name.clone(),
                id: hit.entry_ref,
                reason,
            });
            continue;
        }
        if !sec.keep.is_empty() {
            hit.fields
                .retain(|k, _| sec.keep.iter().any(|allowed| allowed == k));
        }
        sec_words += est_words;
        *tracker.used_words += est_words;
        sec_hits.push(hit);
    }
    sec_hits
}

fn try_truncate_file_hit(
    hit: &mut EntryHit,
    effective_avail: usize,
    sec: &OrientSectionSpec,
    budget: usize,
    left_out: &mut Vec<LeftOutItem>,
) -> Option<usize> {
    let snip = hit.snippet.as_deref()?;
    let orig_words = snip.split_whitespace().count();
    let overhead = hit
        .summary
        .as_deref()
        .unwrap_or(&hit.title)
        .split_whitespace()
        .count()
        + 12;
    let content_budget = effective_avail.saturating_sub(overhead);
    if content_budget == 0 || orig_words <= content_budget {
        return None;
    }
    let (truncated, kept_words) = truncate_words_preserving_newlines(snip, content_budget);
    if kept_words == 0 {
        return None;
    }
    hit.snippet = Some(truncated);
    let label = sec
        .cap_words
        .filter(|&c| effective_avail < budget && c <= budget)
        .map_or_else(
            || format!("{budget}-word budget"),
            |c| format!("{c}-word section cap"),
        );
    left_out.push(LeftOutItem {
        section: sec.name.clone(),
        id: hit.entry_ref.clone(),
        reason: format!(
            "truncated file '{}' from {orig_words} to {kept_words} words (exceeded {label})",
            hit.path
        ),
    });
    Some(kept_words + overhead)
}

pub(crate) fn hit_estimated_words(hit: &EntryHit) -> usize {
    let base = hit
        .summary
        .as_deref()
        .unwrap_or(&hit.title)
        .split_whitespace()
        .count()
        + 12;
    let snip_words = hit
        .snippet
        .as_deref()
        .map_or(0, |s| s.split_whitespace().count());
    base + snip_words
}

fn estimate_json_words(val: &Value) -> usize {
    match val {
        Value::String(s) => s.split_whitespace().count().max(1),
        Value::Array(arr) => arr.iter().map(estimate_json_words).sum::<usize>().max(1),
        Value::Object(map) => map.values().map(estimate_json_words).sum::<usize>().max(1),
        Value::Bool(_) | Value::Number(_) | Value::Null => 1,
    }
}

fn is_never_evict_field(
    schema: Option<&KbSchema>,
    entry_type: &str,
    field: &str,
    cold_copy: bool,
) -> bool {
    if cold_copy && field == "subtitle" {
        return true;
    }
    if matches!(field, "id" | "title" | "type" | "status" | "priority") {
        return true;
    }
    schema
        .and_then(|s| s.get_type_spec(entry_type))
        .and_then(|t| t.state_machine.as_ref())
        .is_some_and(|sm| sm.field == field)
}

pub(crate) struct FocalBudgetParams<'a> {
    pub schema: Option<&'a KbSchema>,
    pub section_name: &'a str,
    pub budget: usize,
    pub profile_budget: usize,
    pub priority_kinds: &'a [String],
    pub pinned_keep: &'a [String],
    pub cold_copy: bool,
}

fn evict_focal_fields_until(
    focal: &mut EntryProjection,
    candidates: Vec<(String, usize)>,
    fields_words: &mut usize,
    target_max_fields: usize,
    params: &FocalBudgetParams<'_>,
    left_out: &mut Vec<LeftOutItem>,
) {
    for (fname, fwords) in candidates {
        if *fields_words <= target_max_fields {
            break;
        }
        focal.fields.remove(&fname);
        *fields_words = fields_words.saturating_sub(fwords);
        left_out.push(LeftOutItem {
            section: params.section_name.to_owned(),
            id: format!("{}:{}", focal.kb, focal.id),
            reason: format!(
                "dropped non-essential field '{fname}' ({fwords} words) to fit {}-word budget",
                params.budget
            ),
        });
    }
}

fn compute_focal_meta_reserve(
    focal: &EntryProjection,
    priority_kinds: &[String],
    meta_words: usize,
    remaining_after_body: usize,
) -> usize {
    if meta_words == 0 || remaining_after_body == 0 {
        return 0;
    }
    if priority_kinds.is_empty() {
        return meta_words.min(remaining_after_body / 2);
    }
    let norm_priority: Vec<String> = priority_kinds
        .iter()
        .map(|k| normalize_meta_kind(k))
        .collect();
    let priority_words: usize = focal
        .meta_tail
        .iter()
        .filter(|item| {
            norm_priority
                .iter()
                .any(|pk| pk == item.record.kind.as_str())
        })
        .map(meta_record_words)
        .sum();
    if priority_words > 0 {
        priority_words.min(remaining_after_body)
    } else {
        meta_words.min(remaining_after_body / 2)
    }
}

fn collect_evictable_fields(
    focal: &EntryProjection,
    params: &FocalBudgetParams<'_>,
    only_unpinned: bool,
) -> Vec<(String, usize)> {
    let mut fields: Vec<(String, usize)> = focal
        .fields
        .iter()
        .filter(|(k, _)| {
            !is_never_evict_field(params.schema, &focal.entry_type, k, params.cold_copy)
                && (!only_unpinned || !params.pinned_keep.iter().any(|allowed| allowed == *k))
        })
        .map(|(k, v)| (k.clone(), estimate_json_words(v)))
        .collect();
    fields.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fields
}

pub(crate) fn enforce_focal_budget(
    focal: &mut EntryProjection,
    params: &FocalBudgetParams<'_>,
    left_out: &mut Vec<LeftOutItem>,
) -> usize {
    let budget = params.budget;
    let mut body_words = focal.body.split_whitespace().count();
    let mut fields_words: usize = focal.fields.values().map(estimate_json_words).sum();
    let mut meta_words: usize = focal.meta_tail.iter().map(meta_record_words).sum();
    if body_words + fields_words + meta_words <= budget {
        return body_words + fields_words + meta_words;
    }

    // Reserve budget for short body + priority meta_tail ahead of oversized non-essential fields,
    // evicting unpinned fields first and then non-essential soft_pinned (pinned_keep) fields.
    let body_reserve = body_words.min(budget / 2);
    let remaining_after_body = budget.saturating_sub(body_reserve);
    let meta_reserve = compute_focal_meta_reserve(
        focal,
        params.priority_kinds,
        meta_words,
        remaining_after_body,
    );
    let field_allowance = budget.saturating_sub(body_reserve + meta_reserve);
    if fields_words > field_allowance {
        let unpinned = collect_evictable_fields(focal, params, true);
        evict_focal_fields_until(
            focal,
            unpinned,
            &mut fields_words,
            field_allowance,
            params,
            left_out,
        );
    }
    if fields_words > field_allowance {
        let soft_pinned = collect_evictable_fields(focal, params, false);
        evict_focal_fields_until(
            focal,
            soft_pinned,
            &mut fields_words,
            field_allowance,
            params,
            left_out,
        );
    }

    // Reserve budget for bounded meta_tail ahead of truncating long prose bodies,
    // while keeping short bodies intact when meta_tail itself exceeds the budget.
    let avail_after_fields = budget.saturating_sub(fields_words);
    let body_reserve_after = body_words.min(avail_after_fields / 2);
    let meta_budget = avail_after_fields.saturating_sub(body_reserve_after);
    if meta_words > meta_budget && !focal.meta_tail.is_empty() {
        let indexed: Vec<(usize, _)> = std::mem::take(&mut focal.meta_tail)
            .into_iter()
            .enumerate()
            .collect();
        let (kept, newly_omitted) =
            select_meta_within_words(indexed, meta_budget, params.priority_kinds);
        focal.meta_tail = kept.into_iter().map(|(_, item)| item).collect();
        meta_words = focal.meta_tail.iter().map(meta_record_words).sum();
        if !newly_omitted.is_empty() {
            record_omitted_meta_left_out(
                &focal.kb,
                &focal.id,
                params.section_name,
                &newly_omitted,
                left_out,
            );
            for (k, cnt) in newly_omitted {
                *focal.meta_tail_omitted.entry(k).or_insert(0) += cnt;
            }
        }
    }

    let body_budget = budget.saturating_sub(fields_words + meta_words);
    if body_words > body_budget {
        let (truncated_body, kept_len) =
            truncate_words_preserving_newlines(&focal.body, body_budget);
        focal.body = truncated_body;
        focal.body_truncated = true;
        crate::read::mark_projection_hashes_truncated(focal);
        let reason = if budget < params.profile_budget {
            format!(
                "truncated body from {body_words} to {kept_len} words (exceeded {budget}-word section cap; budget {} words)",
                params.profile_budget
            )
        } else {
            format!(
                "truncated body from {body_words} to {kept_len} words (exceeded {budget}-word budget)"
            )
        };
        left_out.push(LeftOutItem {
            section: params.section_name.to_owned(),
            id: format!("{}:{}", focal.kb, focal.id),
            reason,
        });
        body_words = kept_len;
    }
    body_words + fields_words + meta_words
}

fn truncate_words_preserving_newlines(body: &str, max_words: usize) -> (String, usize) {
    if max_words == 0 {
        return (String::new(), 0);
    }
    let mut kept_lines = Vec::new();
    let mut used = 0usize;
    for line in body.split('\n') {
        let trimmed_end = line.trim_end_matches('\r');
        let words: Vec<&str> = trimmed_end.split_whitespace().collect();
        if words.is_empty() {
            kept_lines.push(String::new());
            continue;
        }
        if used + words.len() <= max_words {
            kept_lines.push(trimmed_end.to_owned());
            used += words.len();
            if used == max_words {
                break;
            }
        } else {
            let rem = max_words.saturating_sub(used);
            if rem > 0 {
                let indent: String = trimmed_end
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .collect();
                kept_lines.push(format!("{indent}{}", words[..rem].join(" ")));
                used += rem;
            }
            break;
        }
    }
    while kept_lines.last().is_some_and(String::is_empty) {
        kept_lines.pop();
    }
    (kept_lines.join("\n"), used)
}

pub(crate) fn push_budgeted_hit(
    sections: &mut BTreeMap<String, Vec<EntryHit>>,
    left_out: &mut Vec<LeftOutItem>,
    used_words: &mut usize,
    budget_opt: Option<usize>,
    section_name: &str,
    hit: EntryHit,
) {
    if let Some(budget) = budget_opt {
        let est_words = hit_estimated_words(&hit);
        if *used_words + est_words > budget {
            left_out.push(LeftOutItem {
                section: section_name.to_owned(),
                id: hit.entry_ref,
                reason: format!("exceeded {budget}-word budget"),
            });
            return;
        }
        *used_words += est_words;
    }
    sections
        .entry(section_name.to_owned())
        .or_default()
        .push(hit);
}
