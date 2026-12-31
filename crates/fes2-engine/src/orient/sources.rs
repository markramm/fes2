//! Finds the entries an orient section draws on: references named by a field template, siblings
//! that share a field value, and hub fields.
//!
//! Also picks the meta records of an entry that fit a word limit.

use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{
    split_entry_ref, EntryKey, FesError, LeftOutItem, MetaRecordWithStatus, OrientSectionSpec,
    ReadScope,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_HUB_FIELDS: &[&str] = &[
    "hubs", "hub", "topics", "topic", "themes", "theme", "draws_on", "part_of",
];

pub(crate) fn resolve_entry_refs_from_template(
    default_kb: &str,
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    template: &str,
) -> Vec<EntryKey> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(single_field) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        if !single_field.contains('{') && !single_field.contains('}') {
            return expand_single_field_refs(default_kb, focal_id, raw_fields, single_field.trim());
        }
    }
    let Some(interpolated) = interpolate_scalar_placeholders(focal_id, raw_fields, trimmed) else {
        return Vec::new();
    };
    let clean = interpolated.trim();
    if clean.is_empty() {
        return Vec::new();
    }
    let (kb_opt, id) = split_entry_ref(clean);
    vec![EntryKey::new(kb_opt.unwrap_or(default_kb), id)]
}

fn expand_single_field_refs(
    default_kb: &str,
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    field: &str,
) -> Vec<EntryKey> {
    if field == "id" {
        return vec![EntryKey::new(default_kb, focal_id)];
    }
    let Some(val) = raw_fields.get(field) else {
        return Vec::new();
    };
    extract_ref_values(val)
        .into_iter()
        .map(|raw| {
            let (kb_opt, id) = split_entry_ref(&raw);
            EntryKey::new(kb_opt.unwrap_or(default_kb), id)
        })
        .collect()
}

pub(crate) fn interpolate_scalar_placeholders(
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    template: &str,
) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[(open + 1)..];
        let close = after_open.find('}')?;
        let key = after_open[..close].trim();
        let val_str = if key == "id" {
            focal_id.to_owned()
        } else {
            let val = raw_fields.get(key)?;
            scalar_value_to_string(val)?
        };
        if val_str.is_empty() {
            return None;
        }
        out.push_str(&val_str);
        rest = &after_open[(close + 1)..];
    }
    out.push_str(rest);
    Some(out)
}

fn scalar_value_to_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn extract_ref_values(val: &Value) -> Vec<String> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_owned()]
            }
        }
        Value::Array(arr) => arr.iter().filter_map(scalar_value_to_string).collect(),
        Value::Number(n) => vec![n.to_string()],
        Value::Bool(b) => vec![b.to_string()],
        Value::Null | Value::Object(_) => Vec::new(),
    }
}

pub(crate) fn resolve_sibling_refs(
    index: &SqliteIndex,
    scope: &ReadScope,
    handle: &KbHandle,
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    sec: &OrientSectionSpec,
) -> Result<Vec<EntryKey>, FesError> {
    let Some(from_field) = sec.from.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let Some(val) = raw_fields.get(from_field) else {
        return Ok(Vec::new());
    };
    let mut siblings = BTreeSet::new();
    for raw_ref in extract_ref_values(val) {
        for pair in index.find_entries_sharing_field(
            handle.name(),
            focal_id,
            from_field,
            &raw_ref,
            scope,
        )? {
            siblings.insert(pair);
        }
    }
    Ok(siblings.into_iter().collect())
}

pub(crate) fn collect_hub_field_names(
    handle: &KbHandle,
    focal_type: &str,
    sec: &OrientSectionSpec,
) -> Vec<String> {
    let mut fields = Vec::new();
    if let Some(from) = sec.from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(from.to_owned());
    }
    for f in &sec.follow {
        let trimmed = f.trim();
        if !trimmed.is_empty() && !fields.iter().any(|x| x == trimmed) {
            fields.push(trimmed.to_owned());
        }
    }
    if !fields.is_empty() {
        return fields;
    }
    for def_f in DEFAULT_HUB_FIELDS {
        fields.push((*def_f).to_owned());
    }
    if let Some(tspec) = handle.schema().get_type_spec(focal_type) {
        for (fname, fspec) in &tspec.fields {
            let targets_hub = fspec.target_types.iter().any(|t| {
                let tail = t.rsplit(':').next().unwrap_or(t.as_str());
                matches!(
                    tail.to_ascii_lowercase().as_str(),
                    "hub" | "topic" | "theme"
                )
            });
            if targets_hub && !fields.iter().any(|x| x == fname) {
                fields.push(fname.clone());
            }
        }
    }
    fields
}

pub(crate) fn extract_direct_field_refs(
    index: &SqliteIndex,
    default_kb: &str,
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    field_name: &str,
) -> Result<Vec<EntryKey>, FesError> {
    let Some(val) = raw_fields.get(field_name) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for raw_ref in extract_ref_values(val) {
        let (kb_opt, target) = split_entry_ref(&raw_ref);
        let tkb = kb_opt.unwrap_or(default_kb).to_owned();
        let resolved_id = index
            .resolve_link_target(&tkb, target)?
            .unwrap_or_else(|| target.to_owned());
        if tkb == default_kb && resolved_id == focal_id {
            continue;
        }
        out.push(EntryKey::new(tkb, resolved_id));
    }
    Ok(out)
}

pub(crate) fn meta_record_words(item: &MetaRecordWithStatus) -> usize {
    let note_w = item.record.note.split_whitespace().count();
    let quote_w = item
        .record
        .quote
        .as_deref()
        .map_or(0, |s| s.split_whitespace().count());
    let src_w = item
        .record
        .source_ref
        .as_deref()
        .map_or(0, |s| s.split_whitespace().count());
    let scope_w = item
        .record
        .scope
        .as_deref()
        .map_or(0, |s| s.split_whitespace().count());
    note_w + quote_w + src_w + scope_w + 8
}

pub(crate) fn normalize_meta_kind(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('-', "_")
}

pub(crate) fn filter_meta_tail_with_caps(
    records: Vec<MetaRecordWithStatus>,
    count_caps: &BTreeMap<String, usize>,
    word_cap: Option<usize>,
    priority_kinds: &[String],
) -> (Vec<MetaRecordWithStatus>, BTreeMap<String, usize>) {
    let mut omitted: BTreeMap<String, usize> = BTreeMap::new();
    let norm_caps: BTreeMap<String, usize> = count_caps
        .iter()
        .map(|(k, v)| (normalize_meta_kind(k), *v))
        .collect();

    let mut candidates: Vec<(usize, MetaRecordWithStatus)> = if norm_caps.is_empty() {
        records.into_iter().enumerate().collect()
    } else {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut kept = Vec::new();
        for (idx, item) in records.into_iter().enumerate().rev() {
            let kind_key = item.record.kind.as_str();
            let cap = norm_caps.get(kind_key).copied().unwrap_or(0);
            if cap == 0 {
                continue;
            }
            let seen = counts.entry(kind_key.to_owned()).or_insert(0);
            if *seen < cap {
                *seen += 1;
                kept.push((idx, item));
            } else {
                *omitted.entry(kind_key.to_owned()).or_insert(0) += 1;
            }
        }
        kept.reverse();
        kept
    };

    if let Some(wcap) = word_cap {
        let (selected, word_omitted) = select_meta_within_words(candidates, wcap, priority_kinds);
        candidates = selected;
        for (k, cnt) in word_omitted {
            *omitted.entry(k).or_insert(0) += cnt;
        }
    }

    (
        candidates.into_iter().map(|(_, item)| item).collect(),
        omitted,
    )
}

pub(crate) fn select_meta_within_words(
    candidates: Vec<(usize, MetaRecordWithStatus)>,
    word_cap: usize,
    priority_kinds: &[String],
) -> (Vec<(usize, MetaRecordWithStatus)>, BTreeMap<String, usize>) {
    let norm_priority: Vec<String> = priority_kinds
        .iter()
        .map(|k| normalize_meta_kind(k))
        .collect();

    let mut ordered = candidates;
    ordered.sort_by(|a, b| {
        let pa = norm_priority
            .iter()
            .position(|pk| pk == a.1.record.kind.as_str())
            .unwrap_or(usize::MAX);
        let pb = norm_priority
            .iter()
            .position(|pk| pk == b.1.record.kind.as_str())
            .unwrap_or(usize::MAX);
        pa.cmp(&pb).then_with(|| b.0.cmp(&a.0))
    });

    let mut used_words = 0usize;
    let mut selected = Vec::new();
    let mut omitted: BTreeMap<String, usize> = BTreeMap::new();
    let mut exhausted_kinds: BTreeSet<String> = BTreeSet::new();
    for (idx, item) in ordered {
        let kind = item.record.kind.as_str();
        let w = meta_record_words(&item);
        if !exhausted_kinds.contains(kind) && used_words + w <= word_cap {
            used_words += w;
            selected.push((idx, item));
        } else {
            exhausted_kinds.insert(kind.to_owned());
            *omitted.entry(kind.to_owned()).or_insert(0) += 1;
        }
    }
    selected.sort_by_key(|(idx, _)| *idx);
    (selected, omitted)
}

pub(crate) fn record_omitted_meta_left_out(
    kb: &str,
    id: &str,
    section_name: &str,
    omitted: &BTreeMap<String, usize>,
    left_out: &mut Vec<LeftOutItem>,
) {
    for (kind, count) in omitted {
        left_out.push(LeftOutItem {
            section: section_name.to_owned(),
            id: format!("{kb}:{id}#meta_tail:{kind}"),
            reason: format!("omitted {count} older '{kind}' meta_tail record(s)"),
        });
    }
}
