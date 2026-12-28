//! Building the meta records a migration writes, with timestamps and ids that are the same on every run.

use crate::migrate::frontmatter::value_as_trimmed_string;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use fes2_model::{MetaKind, MetaRecord};
use serde_json::Value;
use std::collections::BTreeMap;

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

pub(crate) fn parse_meta_timestamp(raw: &str) -> Option<DateTime<Utc>> {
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
        return d.and_hms_opt(0, 0, 0).map(|n| Utc.from_utc_datetime(&n));
    }
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        let year = s[..4].parse::<i32>().ok()?;
        let month = s[5..].parse::<u32>().ok()?;
        return NaiveDate::from_ymd_opt(year, month, 1)?
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n));
    }
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        let year = s.parse::<i32>().ok()?;
        return NaiveDate::from_ymd_opt(year, 1, 1)?
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n));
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
            .and_then(|s| parse_meta_timestamp(&s))
    })
}

pub(crate) fn object_timestamp(
    obj: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<DateTime<Utc>> {
    keys.iter().find_map(|k| {
        obj.get(*k)
            .and_then(value_as_trimmed_string)
            .and_then(|s| parse_meta_timestamp(&s))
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

fn compute_deterministic_meta_id(rec: &MetaRecord) -> String {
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
