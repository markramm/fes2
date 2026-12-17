use crate::ops_migrate_rels::LinkMetaItem;
use crate::ops_migrate_transform::{is_iso_date_str, value_as_trimmed_string};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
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

const WORK_LOG_KEYS: &[&str] = &["work_log", "fact_check", "qa_notes", "proof_documents"];

const LOG_TS_KEYS: &[&str] = &[
    "timestamp",
    "ts",
    "date",
    "verified_at",
    "reviewed_at",
    "at",
];

pub(crate) struct NewMetaSpec<'a> {
    pub(crate) kind: MetaKind,
    pub(crate) target: &'a str,
    pub(crate) quote: Option<String>,
    pub(crate) value_hash: Option<String>,
    pub(crate) source_ref: Option<String>,
    pub(crate) verdict: Option<&'a str>,
    pub(crate) data: BTreeMap<String, Value>,
    pub(crate) note: String,
    pub(crate) ts: Option<DateTime<Utc>>,
}

pub(crate) fn parse_v1_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(Utc.from_utc_datetime(&ndt));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = d.and_hms_opt(0, 0, 0)?;
        return Some(Utc.from_utc_datetime(&ndt));
    }
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        let year = s[..4].parse::<i32>().ok()?;
        let month = s[5..].parse::<u32>().ok()?;
        let ndt = NaiveDate::from_ymd_opt(year, month, 1)?.and_hms_opt(0, 0, 0)?;
        return Some(Utc.from_utc_datetime(&ndt));
    }
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        let year = s.parse::<i32>().ok()?;
        let ndt = NaiveDate::from_ymd_opt(year, 1, 1)?.and_hms_opt(0, 0, 0)?;
        return Some(Utc.from_utc_datetime(&ndt));
    }
    None
}

pub(crate) fn entry_default_ts(fm: &BTreeMap<String, Value>) -> Option<DateTime<Utc>> {
    [
        "verified_at",
        "last_verified",
        "source_published_date",
        "date",
    ]
    .into_iter()
    .find_map(|k| {
        fm.get(k)
            .and_then(value_as_trimmed_string)
            .and_then(|s| parse_v1_timestamp(&s))
    })
}

pub(crate) fn object_timestamp(
    obj: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<DateTime<Utc>> {
    keys.iter().find_map(|k| {
        obj.get(*k)
            .and_then(value_as_trimmed_string)
            .and_then(|s| parse_v1_timestamp(&s))
    })
}

pub(crate) fn make_meta_record(spec: NewMetaSpec<'_>) -> MetaRecord {
    let ts: DateTime<Utc> = spec.ts.unwrap_or_else(Utc::now);
    let mut rec = MetaRecord {
        id: String::new(),
        ts,
        author: "fes-migrate".to_owned(),
        kind: spec.kind,
        target: spec.target.to_owned(),
        quote: spec.quote,
        value_hash: spec.value_hash,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: spec.source_ref,
        scope: None,
        verdict: spec.verdict.map(str::to_owned),
        resolved: false,
        supersedes: None,
        data: spec.data,
        note: spec.note,
    };
    rec.id = compute_deterministic_meta_id(&rec);
    rec
}

pub(crate) fn compute_deterministic_meta_id(rec: &MetaRecord) -> String {
    let payload = serde_json::json!({
        "kind": rec.kind,
        "target": rec.target,
        "quote": rec.quote,
        "source_ref": rec.source_ref,
        "scope": rec.scope,
        "verdict": rec.verdict,
        "data": rec.data,
        "note": rec.note,
    });
    let hex = blake3::hash(payload.to_string().as_bytes()).to_hex();
    format!("m-mig-{}", &hex[..16])
}

pub(crate) fn disambiguate_record_ids(records: &mut [MetaRecord]) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for rec in records.iter_mut() {
        let base = rec.id.clone();
        let entry = counts.entry(base.clone()).or_insert(0);
        *entry += 1;
        if *entry > 1 {
            rec.id = format!("{base}-{}", *entry);
        }
    }
}

pub(crate) fn append_log_records(
    fm: &BTreeMap<String, Value>,
    link_items: &[LinkMetaItem],
    entry_ts: Option<DateTime<Utc>>,
    records: &mut Vec<MetaRecord>,
) {
    if let Some(updates_val) = fm.get("updates") {
        append_update_records(updates_val, entry_ts, records);
    }

    for key in PASS_LOG_KEYS {
        if let Some(val) = fm.get(*key) {
            emit_keyed_log_records(key, val, MetaKind::PassLog, entry_ts, records);
        }
    }

    for key in WORK_LOG_KEYS {
        if let Some(val) = fm.get(*key) {
            emit_keyed_log_records(key, val, MetaKind::WorkLog, entry_ts, records);
        }
    }

    for item in link_items {
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Comment,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data: item.data.clone(),
            note: item.note.clone(),
            ts: entry_ts,
        }));
    }
}

fn append_update_records(
    updates_val: &Value,
    entry_ts: Option<DateTime<Utc>>,
    records: &mut Vec<MetaRecord>,
) {
    let items: &[Value] = match updates_val {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(_) | Value::String(_) | Value::Number(_) | Value::Bool(_) => {
            std::slice::from_ref(updates_val)
        }
        Value::Null => &[],
    };
    for (idx, upd) in items.iter().enumerate() {
        let Some(obj) = upd.as_object() else {
            if let Some(rec) = build_scalar_or_array_log_record(
                "updates",
                upd,
                MetaKind::WorkLog,
                Some(idx),
                entry_ts,
            ) {
                records.push(rec);
            }
            continue;
        };
        let udate = obj
            .get("date")
            .and_then(value_as_trimmed_string)
            .unwrap_or_default();
        let uhead = obj
            .get("heading")
            .and_then(value_as_trimmed_string)
            .or_else(|| obj.get("summary").and_then(value_as_trimmed_string))
            .or_else(|| obj.get("note").and_then(value_as_trimmed_string))
            .unwrap_or_else(|| "update".to_owned());
        let mut data: BTreeMap<String, Value> =
            obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        data.entry("source_key".to_owned())
            .or_insert_with(|| Value::String("updates".to_owned()));
        data.entry("pass_index".to_owned())
            .or_insert_with(|| Value::Number(idx.into()));
        let rec_ts = object_timestamp(obj, LOG_TS_KEYS).or(entry_ts);
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::WorkLog,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data,
            note: format!("Migrated v1 update ({udate}): {uhead}"),
            ts: rec_ts,
        }));
    }
}

fn emit_keyed_log_records(
    key: &str,
    val: &Value,
    kind: MetaKind,
    entry_ts: Option<DateTime<Utc>>,
    records: &mut Vec<MetaRecord>,
) {
    match val {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                if let Some(rec) = build_single_log_record(key, item, kind, Some(idx), entry_ts) {
                    records.push(rec);
                }
            }
        }
        Value::Object(_) | Value::String(_) | Value::Bool(_) | Value::Number(_) => {
            if let Some(rec) = build_single_log_record(key, val, kind, None, entry_ts) {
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
    entry_ts: Option<DateTime<Utc>>,
) -> Option<MetaRecord> {
    let Value::Object(map) = item else {
        return build_scalar_or_array_log_record(key, item, kind, item_idx, entry_ts);
    };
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
    let rec_ts = object_timestamp(map, LOG_TS_KEYS).or(entry_ts);
    Some(make_meta_record(NewMetaSpec {
        kind,
        target: "entry",
        quote: None,
        value_hash: None,
        source_ref: None,
        verdict: verdict.as_deref(),
        data,
        note,
        ts: rec_ts,
    }))
}

fn build_scalar_or_array_log_record(
    key: &str,
    item: &Value,
    kind: MetaKind,
    item_idx: Option<usize>,
    entry_ts: Option<DateTime<Utc>>,
) -> Option<MetaRecord> {
    let mut data = BTreeMap::new();
    data.insert("source_key".to_owned(), Value::String(key.to_owned()));
    if let Some(idx) = item_idx {
        data.insert("pass_index".to_owned(), Value::Number(idx.into()));
    }
    let note = match item {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            data.insert("raw_text".to_owned(), Value::String(s.clone()));
            format!("Migrated v1 {key}: {trimmed}")
        }
        Value::Bool(b) => {
            data.insert("value".to_owned(), Value::Bool(*b));
            format!("Migrated v1 {key}: {b}")
        }
        Value::Number(n) => {
            data.insert("value".to_owned(), Value::Number(n.clone()));
            format!("Migrated v1 {key}: {n}")
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            let rendered = serde_json::to_string(arr).unwrap_or_default();
            data.insert("items".to_owned(), item.clone());
            format!("Migrated v1 {key}: {rendered}")
        }
        Value::Object(_) | Value::Null => return None,
    };
    Some(make_meta_record(NewMetaSpec {
        kind,
        target: "entry",
        quote: None,
        value_hash: None,
        source_ref: None,
        verdict: None,
        data,
        note,
        ts: entry_ts,
    }))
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
        Some(text) => format!("{head}: {text}"),
        None => {
            let rendered = serde_json::to_string(map).unwrap_or_default();
            format!("{head}: {rendered}")
        }
    }
}

const GOV_DOMAINS: &[&str] = &[
    ".gov",
    ".mil",
    "courtlistener.com",
    "congress.gov",
    "govinfo.gov",
    "sec.gov",
    "supremecourt.gov",
    "usaspending.gov",
    "ice.gov",
    "dhs.gov",
    "house.gov",
    "senate.gov",
];

pub(crate) fn insert_normalized_json_field(
    data: &mut BTreeMap<String, Value>,
    key: &str,
    backup_key: &str,
    normalized: Value,
) {
    if let Some(prev) = data.get(key).filter(|p| *p != &normalized).cloned() {
        data.entry(backup_key.to_owned()).or_insert(prev);
    }
    data.insert(key.to_owned(), normalized);
}

pub(crate) fn insert_normalized_data_field(
    data: &mut BTreeMap<String, Value>,
    key: &str,
    backup_key: &str,
    normalized: &str,
) {
    insert_normalized_json_field(data, key, backup_key, Value::String(normalized.to_owned()));
}

fn extract_url_host(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    let (_, after_scheme) = trimmed.split_once("://")?;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    let clean = host.trim_end_matches('.');
    (!clean.is_empty()).then_some(clean)
}

fn is_gov_host(url: &str) -> bool {
    let Some(host) = extract_url_host(url) else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    GOV_DOMAINS.iter().any(|dom| {
        if dom.starts_with('.') {
            h.ends_with(dom)
        } else {
            h == *dom || h.ends_with(&format!(".{dom}"))
        }
    })
}

fn normalize_tier_token(raw: Option<&str>) -> String {
    let lowered = raw.unwrap_or("").trim().to_ascii_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut prev_dash = false;
    for ch in lowered.chars() {
        if ch.is_ascii_whitespace() || ch == '_' || ch == '-' {
            if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub(crate) fn map_source_tier(
    raw_tier: Option<&str>,
    source_kind: Option<&str>,
    url: &str,
) -> &'static str {
    let t = normalize_tier_token(raw_tier);
    let sk = normalize_tier_token(source_kind);
    let is_gov = is_gov_host(url);

    if matches!(
        t.as_str(),
        "0" | "0-primary"
            | "1"
            | "1a"
            | "1b"
            | "1-equivalent"
            | "1-equiv"
            | "primary"
            | "tier1"
            | "tier-1"
            | "tier-1a"
            | "tier-1b"
    ) || matches!(
        sk.as_str(),
        "primary" | "primary-party" | "primary-(publisher's-own-description)" | "tier1" | "tier-1"
    ) {
        if matches!(t.as_str(), "1b" | "tier-1b") {
            return "1B";
        }
        return if is_gov { "1A" } else { "1B" };
    }
    if matches!(
        t.as_str(),
        "3" | "3-commentary"
            | "tier3"
            | "tier-3"
            | "commentary"
            | "tertiary"
            | "blog"
            | "opinion"
            | "social"
    ) || matches!(
        sk.as_str(),
        "commentary" | "blog" | "opinion" | "social" | "tertiary" | "tier3" | "tier-3"
    ) {
        return "3";
    }
    if t.is_empty() && sk.is_empty() && is_gov {
        return "1A";
    }
    "2"
}

pub(crate) fn map_verdict(
    verification: Option<&str>,
    read_state: Option<&str>,
    has_url: bool,
) -> &'static str {
    let v = verification.unwrap_or("").trim().to_ascii_lowercase();
    let r = read_state.unwrap_or("").trim().to_ascii_lowercase();
    if v == "source-verified"
        || (r == "fetched" && has_url && !matches!(v.as_str(), "disputed" | "unverified"))
    {
        "verified"
    } else {
        "unconfirmed"
    }
}

pub(crate) fn normalize_as_of(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned())
        .filter(|s| is_iso_date_str(s))
}
