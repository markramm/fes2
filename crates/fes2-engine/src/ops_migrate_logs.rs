use crate::ops_migrate_meta::{make_meta_record, truncate_text, NewMetaSpec};
use crate::ops_migrate_transform::value_as_trimmed_string;
use fes2_model::{MetaKind, MetaRecord};
use serde_json::Value;
use std::collections::BTreeMap;

const PASS_LOG_KEYS: &[&str] = &[
    "revision_log",
    "fact_check_log",
    "drafter_log",
    "manuscript_review",
    "publish_audit",
    "editorial_notes",
];

const WORK_LOG_KEYS: &[&str] = &[
    "work_log",
    "fact_check",
    "qa_notes",
    "retest_after",
    "proof_documents",
];

pub(crate) fn append_log_records(
    fm: &BTreeMap<String, Value>,
    link_notes: &[String],
    records: &mut Vec<MetaRecord>,
) {
    if let Some(Value::Array(updates)) = fm.get("updates") {
        for upd in updates {
            let Some(obj) = upd.as_object() else {
                continue;
            };
            let udate = obj
                .get("date")
                .and_then(value_as_trimmed_string)
                .unwrap_or_default();
            let uhead = obj
                .get("heading")
                .and_then(value_as_trimmed_string)
                .or_else(|| obj.get("note").and_then(value_as_trimmed_string))
                .unwrap_or_else(|| "update".to_owned());
            records.push(make_meta_record(NewMetaSpec {
                kind: MetaKind::WorkLog,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data: BTreeMap::new(),
                note: format!(
                    "Migrated v1 update ({udate}): {}",
                    truncate_text(&uhead, 180)
                ),
            }));
        }
    }

    for key in PASS_LOG_KEYS {
        if let Some(val) = fm.get(*key) {
            emit_keyed_log_records(key, val, MetaKind::PassLog, records);
        }
    }

    for key in WORK_LOG_KEYS {
        if let Some(val) = fm.get(*key) {
            emit_keyed_log_records(key, val, MetaKind::WorkLog, records);
        }
    }

    if !link_notes.is_empty() {
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Comment,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data: BTreeMap::new(),
            note: format!(
                "Migrated v1 link notes: {}",
                truncate_text(&link_notes.join("; "), 220)
            ),
        }));
    }
}

fn emit_keyed_log_records(key: &str, val: &Value, kind: MetaKind, records: &mut Vec<MetaRecord>) {
    match val {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                if let Some(rec) = build_single_log_record(key, item, kind, Some(idx)) {
                    records.push(rec);
                }
            }
        }
        Value::Object(_) | Value::String(_) | Value::Bool(_) | Value::Number(_) => {
            if let Some(rec) = build_single_log_record(key, val, kind, None) {
                records.push(rec);
            }
        }
        Value::Null => {}
    }
}

fn build_single_log_record(
    key: &str,
    item: &Value,
    kind: MetaKind,
    item_idx: Option<usize>,
) -> Option<MetaRecord> {
    match item {
        Value::Object(map) => {
            if map.is_empty() {
                return None;
            }
            let mut data: BTreeMap<String, Value> =
                map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            data.entry("source_key".to_owned())
                .or_insert_with(|| Value::String(key.to_owned()));
            if let Some(idx) = item_idx {
                data.entry("pass_index".to_owned())
                    .or_insert_with(|| Value::Number(idx.into()));
            }
            let verdict = extract_log_verdict(map);
            let note = format_object_log_note(key, map);
            Some(make_meta_record(NewMetaSpec {
                kind,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: verdict.as_deref(),
                data,
                note,
            }))
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            let mut data = BTreeMap::new();
            data.insert("source_key".to_owned(), Value::String(key.to_owned()));
            if let Some(idx) = item_idx {
                data.insert("pass_index".to_owned(), Value::Number(idx.into()));
            }
            if trimmed.chars().count() > 240 {
                data.insert("raw_text".to_owned(), Value::String(trimmed.to_owned()));
            }
            Some(make_meta_record(NewMetaSpec {
                kind,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data,
                note: format!("Migrated v1 {key}: {}", truncate_text(trimmed, 240)),
            }))
        }
        Value::Bool(b) => {
            let mut data = BTreeMap::new();
            data.insert("source_key".to_owned(), Value::String(key.to_owned()));
            Some(make_meta_record(NewMetaSpec {
                kind,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data,
                note: format!("Migrated v1 {key}: {b}"),
            }))
        }
        Value::Number(n) => {
            let mut data = BTreeMap::new();
            data.insert("source_key".to_owned(), Value::String(key.to_owned()));
            Some(make_meta_record(NewMetaSpec {
                kind,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data,
                note: format!("Migrated v1 {key}: {n}"),
            }))
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            let rendered = serde_json::to_string(arr).unwrap_or_default();
            let mut data = BTreeMap::new();
            data.insert("source_key".to_owned(), Value::String(key.to_owned()));
            data.insert("items".to_owned(), item.clone());
            Some(make_meta_record(NewMetaSpec {
                kind,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data,
                note: format!("Migrated v1 {key}: {}", truncate_text(&rendered, 240)),
            }))
        }
        Value::Null => None,
    }
}

fn extract_log_verdict(map: &serde_json::Map<String, Value>) -> Option<String> {
    for candidate in ["verdict", "decision", "outcome"] {
        if let Some(val) = map.get(candidate).and_then(value_as_trimmed_string) {
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn format_object_log_note(key: &str, map: &serde_json::Map<String, Value>) -> String {
    let mut parts = Vec::new();
    for field in [
        "date",
        "ts",
        "timestamp",
        "pass",
        "stage",
        "step",
        "phase",
        "actor",
        "author",
        "reviewer",
    ] {
        if let Some(v) = map.get(field).and_then(value_as_trimmed_string) {
            if !v.is_empty() {
                parts.push(format!("{field}={v}"));
            }
        }
    }
    let body = ["summary", "note", "heading", "message", "comment"]
        .into_iter()
        .find_map(|f| map.get(f).and_then(value_as_trimmed_string))
        .filter(|s| !s.is_empty());

    let head = if parts.is_empty() {
        format!("Migrated v1 {key}")
    } else {
        format!("Migrated v1 {key} ({})", parts.join(", "))
    };
    match body {
        Some(text) => format!("{head}: {}", truncate_text(&text, 200)),
        None => {
            let rendered = serde_json::to_string(map).unwrap_or_default();
            format!("{head}: {}", truncate_text(&rendered, 200))
        }
    }
}
