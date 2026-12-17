use crate::ops_migrate_logs::{insert_normalized_data_field, insert_normalized_json_field};
use crate::ops_migrate_protocols::normalize_relation_name;
use crate::ops_migrate_transform::value_as_trimmed_string;
use fes2_model::EntryId;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const TASK_RESERVED_NON_REF_FIELDS: &[&str] = &[
    "status",
    "priority",
    "rank",
    "assignee",
    "parked_awaiting",
    "retest_after",
];

#[derive(Debug, Clone)]
pub(crate) struct LinkMetaItem {
    pub(crate) note: String,
    pub(crate) data: BTreeMap<String, Value>,
}

pub(crate) struct NormalizedLinks {
    pub(crate) buckets: BTreeMap<String, Vec<String>>,
    pub(crate) link_items: Vec<LinkMetaItem>,
    pub(crate) link_targets: Vec<String>,
    pub(crate) count: usize,
}

pub(crate) fn normalize_links_and_events(
    kb: &str,
    eid: &str,
    etype: &str,
    fm: &BTreeMap<String, Value>,
    clean_fm: &BTreeMap<String, Value>,
) -> NormalizedLinks {
    let mut norm = NormalizedLinks {
        buckets: BTreeMap::new(),
        link_items: Vec::new(),
        link_targets: Vec::new(),
        count: 0,
    };

    let related_field = resolve_safe_relation_field("related", etype, clean_fm);

    if let Some(links_val) = fm.get("links") {
        let items: &[Value] = match links_val {
            Value::Array(arr) => arr.as_slice(),
            Value::Null => &[],
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
                std::slice::from_ref(links_val)
            }
        };
        for item in items {
            collect_single_v1_link(kb, eid, etype, item, clean_fm, &mut norm);
        }
    }

    if let Some(events_val) = fm.get("related_events") {
        let items: &[Value] = match events_val {
            Value::Array(arr) => arr.as_slice(),
            Value::Null => &[],
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
                std::slice::from_ref(events_val)
            }
        };
        for item in items {
            if let Some(rev) = value_as_trimmed_string(item) {
                if !rev.is_empty() && is_valid_entry_ref(&rev) && !is_self_ref(kb, eid, &rev) {
                    push_relation_handle(&related_field, rev, &mut norm);
                    continue;
                }
            }
            push_non_slug_meta("related_events", &related_field, item, &mut norm);
        }
    }

    if let Some(sources_val) = fm.get("sources") {
        let items: &[Value] = match sources_val {
            Value::Array(arr) => arr.as_slice(),
            Value::String(_) => std::slice::from_ref(sources_val),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => &[],
        };
        for item in items {
            if let Some(raw_src) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                collect_string_source(kb, eid, &related_field, raw_src, &mut norm);
            }
        }
    }

    norm
}

fn collect_string_source(
    kb: &str,
    eid: &str,
    related_field: &str,
    raw_src: &str,
    norm: &mut NormalizedLinks,
) {
    if let Some((handle, stripped_extra)) = extract_source_handle(raw_src, kb) {
        if is_self_ref(kb, eid, &handle) {
            push_non_slug_meta(
                "sources",
                related_field,
                &Value::String(raw_src.to_owned()),
                norm,
            );
            return;
        }
        push_relation_handle(related_field, handle, norm);
        if stripped_extra {
            let mut data = BTreeMap::new();
            data.insert("source_key".to_owned(), Value::String("sources".to_owned()));
            data.insert("raw_source".to_owned(), Value::String(raw_src.to_owned()));
            norm.link_items.push(LinkMetaItem {
                note: format!("Migrated v1 source wikilink metadata: {raw_src}"),
                data,
            });
        }
    } else {
        let mut data = BTreeMap::new();
        data.insert("source_key".to_owned(), Value::String("sources".to_owned()));
        data.insert("raw_source".to_owned(), Value::String(raw_src.to_owned()));
        norm.link_items.push(LinkMetaItem {
            note: format!("Migrated v1 source reference: {raw_src}"),
            data,
        });
    }
}

fn collect_single_v1_link(
    kb: &str,
    eid: &str,
    etype: &str,
    item: &Value,
    clean_fm: &BTreeMap<String, Value>,
    norm: &mut NormalizedLinks,
) {
    let Some(obj) = item.as_object() else {
        let related_field = resolve_safe_relation_field("related", etype, clean_fm);
        if let Some(s) = value_as_trimmed_string(item).filter(|s| !s.is_empty()) {
            if is_valid_entry_ref(&s) && !is_self_ref(kb, eid, &s) {
                push_relation_handle(&related_field, s, norm);
                return;
            }
        }
        push_non_slug_meta("links", &related_field, item, norm);
        return;
    };

    let raw_rel = obj
        .get("relation")
        .or_else(|| obj.get("type"))
        .and_then(value_as_trimmed_string)
        .unwrap_or_else(|| "related".to_owned());
    let rel = resolve_safe_relation_field(&raw_rel, etype, clean_fm);

    let target = obj
        .get("target")
        .or_else(|| obj.get("id"))
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let target_kb = obj
        .get("kb")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();

    let handle = if !target_kb.is_empty() && target_kb != kb {
        format!("{target_kb}:{target}")
    } else {
        target.clone()
    };
    if target.is_empty() || !is_valid_entry_ref(&target) || is_self_ref(kb, eid, &handle) {
        push_non_slug_meta("links", &rel, item, norm);
        return;
    }

    push_relation_handle(&rel, handle.clone(), norm);

    let note_opt = obj
        .get("note")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty());
    let has_extra = obj.keys().any(|k| {
        !matches!(
            k.as_str(),
            "target" | "id" | "kb" | "relation" | "type" | "note"
        )
    });
    let rel_renamed = rel != normalize_relation_name(&raw_rel);
    if note_opt.is_some() || has_extra || rel_renamed {
        let mut data: BTreeMap<String, Value> =
            obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        insert_normalized_data_field(&mut data, "source_key", "v1_source_key", "links");
        insert_normalized_data_field(&mut data, "relation", "v1_relation", &rel);
        insert_normalized_data_field(&mut data, "target", "v1_target", &handle);
        let note = match note_opt {
            Some(n) => format!("Migrated v1 link note ({rel}->{handle}): {n}"),
            None => format!("Migrated v1 link metadata ({rel}->{handle})"),
        };
        norm.link_items.push(LinkMetaItem { note, data });
    }
}

pub(crate) fn is_ref_list_compatible_value(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::Array(arr) => arr
            .iter()
            .all(|item| matches!(item, Value::String(_) | Value::Number(_) | Value::Bool(_))),
        Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Object(_) => false,
    }
}

fn is_relation_field_colliding(
    candidate: &str,
    etype: &str,
    clean_fm: &BTreeMap<String, Value>,
) -> bool {
    if etype == "task" && TASK_RESERVED_NON_REF_FIELDS.contains(&candidate) {
        return true;
    }
    clean_fm
        .get(candidate)
        .is_some_and(|existing| !is_ref_list_compatible_value(existing))
}

fn resolve_safe_relation_field(
    raw_rel: &str,
    etype: &str,
    clean_fm: &BTreeMap<String, Value>,
) -> String {
    let base = normalize_relation_name(raw_rel);
    if !is_relation_field_colliding(&base, etype, clean_fm) {
        return base;
    }
    let prefixed = format!("rel_{base}");
    if !is_relation_field_colliding(&prefixed, etype, clean_fm) {
        return prefixed;
    }
    let mut n = 2usize;
    loop {
        let numbered = format!("rel_{base}_{n}");
        if !is_relation_field_colliding(&numbered, etype, clean_fm) {
            return numbered;
        }
        n += 1;
    }
}

fn is_self_ref(kb: &str, eid: &str, handle: &str) -> bool {
    handle == eid || handle == format!("{kb}:{eid}")
}

fn push_relation_handle(rel: &str, handle: String, norm: &mut NormalizedLinks) {
    let list = norm.buckets.entry(rel.to_owned()).or_default();
    if !list.contains(&handle) {
        list.push(handle.clone());
        norm.link_targets.push(handle);
        norm.count += 1;
    }
}

fn push_non_slug_meta(source_key: &str, rel: &str, item: &Value, norm: &mut NormalizedLinks) {
    let mut data = BTreeMap::new();
    if let Some(obj) = item.as_object() {
        for (k, v) in obj {
            data.insert(k.clone(), v.clone());
        }
    } else {
        data.insert("target".to_owned(), item.clone());
    }
    insert_normalized_data_field(&mut data, "source_key", "v1_source_key", source_key);
    insert_normalized_data_field(&mut data, "relation", "v1_relation", rel);
    insert_normalized_json_field(
        &mut data,
        "retained_non_slug",
        "v1_retained_non_slug",
        Value::Bool(true),
    );
    let rendered = serde_json::to_string(item).unwrap_or_default();
    norm.link_items.push(LinkMetaItem {
        note: format!("Migrated v1 non-slug {source_key} ({rel}): {rendered}"),
        data,
    });
}

fn extract_source_handle(raw: &str, kb: &str) -> Option<(String, bool)> {
    let trimmed = raw.trim();
    let (candidate, stripped_extra) = if let Some(inner) = trimmed
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
    {
        let has_extra = inner.contains('|') || inner.contains('#') || inner.contains('^');
        let base = inner.split(['|', '#', '^']).next()?.trim();
        (base.strip_suffix(".md").unwrap_or(base), has_extra)
    } else {
        (trimmed, false)
    };
    if !candidate.is_empty() && is_valid_entry_ref(candidate) {
        if let Some((target_kb, target_id)) = candidate.split_once(':') {
            if target_kb == kb {
                return Some((target_id.to_owned(), stripped_extra));
            }
        }
        return Some((candidate.to_owned(), stripped_extra));
    }
    None
}

fn is_valid_entry_ref(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return false;
    }
    if let Some((kb, id)) = trimmed.split_once(':') {
        let kb_ok = !kb.is_empty()
            && kb
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        kb_ok && EntryId::parse_lenient(id).is_ok()
    } else {
        EntryId::parse_lenient(trimmed).is_ok()
    }
}

pub(crate) fn count_out_of_scope_links(
    link_targets: &[String],
    kb_name: &str,
    migrated_ids: &BTreeSet<(String, String)>,
) -> usize {
    link_targets
        .iter()
        .filter(|handle| {
            if let Some((target_kb, target_id)) = handle.split_once(':') {
                !migrated_ids.contains(&(target_kb.to_owned(), target_id.to_owned()))
            } else {
                !migrated_ids.contains(&(kb_name.to_owned(), (*handle).clone()))
            }
        })
        .count()
}
