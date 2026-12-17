use crate::ops_migrate_protocols::normalize_relation_name;
use crate::ops_migrate_transform::value_as_trimmed_string;
use fes2_model::EntryId;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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
    fm: &BTreeMap<String, Value>,
    clean_fm: &BTreeMap<String, Value>,
) -> NormalizedLinks {
    let mut norm = NormalizedLinks {
        buckets: BTreeMap::new(),
        link_items: Vec::new(),
        link_targets: Vec::new(),
        count: 0,
    };

    if let Some(links_val) = fm.get("links") {
        let items: &[Value] = match links_val {
            Value::Array(arr) => arr.as_slice(),
            Value::Null => &[],
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
                std::slice::from_ref(links_val)
            }
        };
        for item in items {
            collect_single_v1_link(kb, eid, item, clean_fm, &mut norm);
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
                if !rev.is_empty() && is_valid_entry_ref(&rev) {
                    push_relation_handle(kb, eid, "related", rev, &mut norm);
                    continue;
                }
            }
            push_non_slug_meta("related_events", "related", item, &mut norm);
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
                if let Some(handle) = extract_source_handle(raw_src, kb) {
                    push_relation_handle(kb, eid, "related", handle, &mut norm);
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
        }
    }

    norm
}

fn collect_single_v1_link(
    kb: &str,
    eid: &str,
    item: &Value,
    clean_fm: &BTreeMap<String, Value>,
    norm: &mut NormalizedLinks,
) {
    let Some(obj) = item.as_object() else {
        if let Some(s) = value_as_trimmed_string(item).filter(|s| !s.is_empty()) {
            if is_valid_entry_ref(&s) {
                push_relation_handle(kb, eid, "related", s, norm);
                return;
            }
        }
        push_non_slug_meta("links", "related", item, norm);
        return;
    };

    let raw_rel = obj
        .get("relation")
        .or_else(|| obj.get("type"))
        .and_then(value_as_trimmed_string)
        .unwrap_or_else(|| "related".to_owned());
    let mut rel = normalize_relation_name(&raw_rel);
    if clean_fm
        .get(&rel)
        .is_some_and(|v| !matches!(v, Value::Array(_) | Value::Null))
    {
        rel = format!("rel_{rel}");
    }

    let target = obj
        .get("target")
        .or_else(|| obj.get("id"))
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let target_kb = obj
        .get("kb")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();

    let is_self = target == eid && (target_kb.is_empty() || target_kb == kb);
    if target.is_empty() || !is_valid_entry_ref(&target) || is_self {
        push_non_slug_meta("links", &rel, item, norm);
        return;
    }

    let handle = if !target_kb.is_empty() && target_kb != kb {
        format!("{target_kb}:{target}")
    } else {
        target
    };
    push_relation_handle(kb, eid, &rel, handle.clone(), norm);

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
    if note_opt.is_some() || has_extra {
        let mut data: BTreeMap<String, Value> =
            obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        data.insert("source_key".to_owned(), Value::String("links".to_owned()));
        data.insert("relation".to_owned(), Value::String(rel.clone()));
        data.insert("target".to_owned(), Value::String(handle.clone()));
        let note = match note_opt {
            Some(n) => format!("Migrated v1 link note ({rel}->{handle}): {n}"),
            None => format!("Migrated v1 link metadata ({rel}->{handle})"),
        };
        norm.link_items.push(LinkMetaItem { note, data });
    }
}

fn push_relation_handle(
    kb: &str,
    eid: &str,
    rel: &str,
    handle: String,
    norm: &mut NormalizedLinks,
) {
    if handle == eid || handle == format!("{kb}:{eid}") {
        return;
    }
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
    data.insert(
        "source_key".to_owned(),
        Value::String(source_key.to_owned()),
    );
    data.entry("relation".to_owned())
        .or_insert_with(|| Value::String(rel.to_owned()));
    data.insert("retained_non_slug".to_owned(), Value::Bool(true));
    let rendered = serde_json::to_string(item).unwrap_or_default();
    norm.link_items.push(LinkMetaItem {
        note: format!("Migrated v1 non-slug {source_key} ({rel}): {rendered}"),
        data,
    });
}

fn extract_source_handle(raw: &str, kb: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if let Some(inner) = trimmed
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
    {
        let base = inner.split(['|', '#', '^']).next()?.trim();
        base.strip_suffix(".md").unwrap_or(base)
    } else {
        trimmed
    };
    if !candidate.is_empty() && is_valid_entry_ref(candidate) {
        if let Some((target_kb, target_id)) = candidate.split_once(':') {
            if target_kb == kb {
                return Some(target_id.to_owned());
            }
        }
        return Some(candidate.to_owned());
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
