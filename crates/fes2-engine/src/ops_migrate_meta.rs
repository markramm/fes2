use chrono::{DateTime, Utc};
use fes2_model::{FesError, MetaAnchorTarget, MetaKind, MetaRecord};
use fes2_patch::{collapse_ascii_whitespace, compute_target_hash, ParsedEntry};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ops_migrate_transform::{is_iso_date_str, value_as_trimmed_string};

static MIGRATE_META_SEQ: AtomicU64 = AtomicU64::new(0);

const EXTRA_LOG_KEYS: &[&str] = &[
    "work_log",
    "fact_check",
    "qa_notes",
    "retest_after",
    "editorial_notes",
    "revision_log",
    "fact_check_log",
    "drafter_log",
    "manuscript_review",
    "publish_audit",
    "proof_documents",
];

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

pub(crate) fn truncate_text(text: &str, max_chars: usize) -> String {
    let clean = collapse_ascii_whitespace(text);
    if clean.chars().count() <= max_chars {
        return clean;
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = clean.chars().take(keep).collect();
    out.push_str("...");
    out
}

pub(crate) fn extract_meta_records(
    fm: &BTreeMap<String, Value>,
    clean_fm: &BTreeMap<String, Value>,
    parsed: &ParsedEntry,
    body_lossy: &str,
    link_notes: &[String],
) -> Result<(Vec<MetaRecord>, usize), FesError> {
    let mut records = Vec::new();
    let mut tier3_downgrades = 0usize;
    let body_norm = collapse_ascii_whitespace(body_lossy);

    let verification = fm.get("verification").and_then(value_as_trimmed_string);
    let last_verified = fm.get("last_verified").and_then(value_as_trimmed_string);
    let verified_at = fm.get("verified_at").and_then(value_as_trimmed_string);
    let default_as_of = [
        fm.get("source_published_date"),
        fm.get("last_verified"),
        fm.get("date"),
    ]
    .into_iter()
    .flatten()
    .find_map(|v| normalize_as_of(value_as_trimmed_string(v)));

    let claims = fm
        .get("claims")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let sources = fm
        .get("sources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let has_summary = clean_fm.contains_key("summary");
    for (idx, item) in claims.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let ctx = ClaimContext {
            idx,
            has_summary,
            body_norm: &body_norm,
            verification: verification.as_deref(),
            default_as_of: default_as_of.as_deref(),
        };
        records.push(build_claim_verification(
            obj,
            parsed,
            &ctx,
            &mut tier3_downgrades,
        )?);
    }

    if claims.is_empty() && !sources.is_empty() {
        let entry_date = fm.get("date").and_then(value_as_trimmed_string);
        let src_ctx = SourceContext {
            verification: verification.as_deref(),
            last_verified: last_verified.as_deref(),
            entry_date: entry_date.as_deref(),
        };
        append_source_records(
            sources,
            parsed,
            &src_ctx,
            &mut records,
            &mut tier3_downgrades,
        )?;
    } else if claims.is_empty()
        && sources.is_empty()
        && (verification.is_some() || last_verified.is_some() || verified_at.is_some())
    {
        append_bare_verification(
            parsed,
            verification.as_deref(),
            last_verified.as_deref(),
            verified_at.as_deref(),
            &mut records,
        )?;
    }

    if verification
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("disputed"))
    {
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Challenge,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data: BTreeMap::new(),
            note: "Migrated v1 verification=disputed flag".to_owned(),
        }));
    }

    append_log_records(fm, link_notes, &mut records);
    Ok((records, tier3_downgrades))
}

struct ClaimContext<'a> {
    idx: usize,
    has_summary: bool,
    body_norm: &'a str,
    verification: Option<&'a str>,
    default_as_of: Option<&'a str>,
}

fn build_claim_verification(
    obj: &serde_json::Map<String, Value>,
    parsed: &ParsedEntry,
    ctx: &ClaimContext<'_>,
    tier3_downgrades: &mut usize,
) -> Result<MetaRecord, FesError> {
    let cid = obj
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("c{}", ctx.idx + 1));
    let ctype = obj
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claim".to_owned());
    let cval = obj
        .get("value")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let cqual = obj
        .get("qualifier")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let cspan = obj
        .get("span")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let curl = obj
        .get("url")
        .and_then(value_as_trimmed_string)
        .unwrap_or_default();
    let csource_kind = obj.get("source_kind").and_then(value_as_trimmed_string);
    let cread = obj.get("read").and_then(value_as_trimmed_string);

    let (parsed_target, quote_opt) = if ctx.idx == 0
        && cval.len() >= 12
        && ctx.body_norm.contains(&collapse_ascii_whitespace(&cval))
    {
        (MetaAnchorTarget::Quote, Some(cval.clone()))
    } else if ctx.idx == 0 && ctx.has_summary {
        (MetaAnchorTarget::Field("summary".to_owned()), None)
    } else {
        (MetaAnchorTarget::Entry, None)
    };

    let mut note_parts = vec![format!("[{cid}:{ctype}]")];
    if !cval.is_empty() {
        note_parts.push(truncate_text(&cval, 140));
    }
    if !cqual.is_empty() {
        note_parts.push(format!("({})", truncate_text(&cqual, 80)));
    }
    let note = note_parts.join(" ");

    let mut verdict = map_verdict(ctx.verification, cread.as_deref(), !curl.is_empty());
    let tier = map_source_tier(None, csource_kind.as_deref(), &curl);
    if tier == "3" && verdict == "verified" {
        verdict = "unconfirmed";
        *tier3_downgrades += 1;
    }

    let mut data = BTreeMap::new();
    data.insert("source_tier".to_owned(), Value::String(tier.to_owned()));
    data.insert("v1_claim_id".to_owned(), Value::String(cid));
    let excerpt = if !cspan.is_empty() {
        Some(truncate_text(&cspan, 240))
    } else if !cval.is_empty() {
        Some(truncate_text(&cval, 240))
    } else {
        None
    };
    if let Some(ex) = excerpt {
        data.insert("excerpt".to_owned(), Value::String(ex));
    }
    if let Some(ao) = ctx.default_as_of {
        data.insert("as_of".to_owned(), Value::String(ao.to_owned()));
    }

    let target_str = parsed_target.to_compact_string();
    let value_hash = Some(compute_target_hash(
        parsed,
        &parsed_target,
        quote_opt.as_deref(),
    )?);
    let source_ref = (!curl.is_empty()).then_some(curl);

    Ok(make_meta_record(NewMetaSpec {
        kind: MetaKind::Verification,
        target: &target_str,
        quote: quote_opt,
        value_hash,
        source_ref,
        verdict: Some(verdict),
        data,
        note,
    }))
}

struct SourceContext<'a> {
    verification: Option<&'a str>,
    last_verified: Option<&'a str>,
    entry_date: Option<&'a str>,
}

fn append_source_records(
    sources: &[Value],
    parsed: &ParsedEntry,
    ctx: &SourceContext<'_>,
    records: &mut Vec<MetaRecord>,
    tier3_downgrades: &mut usize,
) -> Result<(), FesError> {
    let entry_hash = compute_target_hash(parsed, &MetaAnchorTarget::Entry, None)?;
    for item in sources.iter().take(5) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let stitle = obj
            .get("title")
            .and_then(value_as_trimmed_string)
            .unwrap_or_default();
        let surl = obj
            .get("url")
            .and_then(value_as_trimmed_string)
            .unwrap_or_default();
        let spub = obj
            .get("publisher")
            .and_then(value_as_trimmed_string)
            .unwrap_or_default();
        let as_of = [
            obj.get("date").and_then(value_as_trimmed_string),
            obj.get("fetched").and_then(value_as_trimmed_string),
            ctx.last_verified.map(str::to_owned),
            ctx.entry_date.map(str::to_owned),
        ]
        .into_iter()
        .find_map(normalize_as_of);

        let raw_tier = obj.get("tier").and_then(value_as_trimmed_string);
        let tier = map_source_tier(raw_tier.as_deref(), None, &surl);
        let is_verified = ctx
            .verification
            .is_some_and(|v| v.eq_ignore_ascii_case("source-verified"))
            || (ctx.last_verified.is_some() && !surl.is_empty());
        let verdict = if is_verified {
            "verified"
        } else {
            "unconfirmed"
        };

        let label = if !stitle.is_empty() {
            stitle.as_str()
        } else if !surl.is_empty() {
            surl.as_str()
        } else {
            "source"
        };
        let mut note = format!("Migrated v1 source: {}", truncate_text(label, 140));
        if !spub.is_empty() {
            note.push_str(&format!(" ({spub})"));
        }

        if tier == "3" && verdict == "verified" {
            *tier3_downgrades += 1;
            let review_note = if surl.is_empty() {
                format!("[Tier-3 source] {note}")
            } else {
                format!("[Tier-3 source] {note} — {surl}")
            };
            records.push(make_meta_record(NewMetaSpec {
                kind: MetaKind::Review,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data: BTreeMap::new(),
                note: review_note,
            }));
            continue;
        }

        let mut data = BTreeMap::new();
        data.insert("source_tier".to_owned(), Value::String(tier.to_owned()));
        if let Some(ao) = as_of {
            data.insert("as_of".to_owned(), Value::String(ao));
        }
        let source_ref = (!surl.is_empty())
            .then_some(surl)
            .or_else(|| (!stitle.is_empty()).then_some(stitle));
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Verification,
            target: "entry",
            quote: None,
            value_hash: Some(entry_hash.clone()),
            source_ref,
            verdict: Some(verdict),
            data,
            note,
        }));
    }
    Ok(())
}

fn append_bare_verification(
    parsed: &ParsedEntry,
    verification: Option<&str>,
    last_verified: Option<&str>,
    verified_at: Option<&str>,
    records: &mut Vec<MetaRecord>,
) -> Result<(), FesError> {
    let verdict = if verification.is_some_and(|v| v.eq_ignore_ascii_case("source-verified")) {
        "verified"
    } else {
        "unconfirmed"
    };
    let as_of = normalize_as_of(last_verified.or(verified_at).map(str::to_owned));
    let mut data = BTreeMap::new();
    data.insert("source_tier".to_owned(), Value::String("2".to_owned()));
    if let Some(ao) = as_of {
        data.insert("as_of".to_owned(), Value::String(ao));
    }
    let value_hash = Some(compute_target_hash(parsed, &MetaAnchorTarget::Entry, None)?);
    records.push(make_meta_record(NewMetaSpec {
        kind: MetaKind::Verification,
        target: "entry",
        quote: None,
        value_hash,
        source_ref: None,
        verdict: Some(verdict),
        data,
        note: format!(
            "Migrated v1 verification metadata (verification={}, last_verified={})",
            verification.unwrap_or("none"),
            last_verified.unwrap_or("none")
        ),
    }));
    Ok(())
}

fn append_log_records(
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

    for key in EXTRA_LOG_KEYS {
        let Some(val) = fm.get(*key) else {
            continue;
        };
        let rendered = match val {
            Value::Array(items) if !items.is_empty() => {
                serde_json::to_string(val).unwrap_or_default()
            }
            Value::Object(map) if !map.is_empty() => serde_json::to_string(val).unwrap_or_default(),
            Value::String(s) if !s.trim().is_empty() => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Array(_) | Value::Object(_) | Value::String(_) | Value::Null => continue,
        };
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::WorkLog,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data: BTreeMap::new(),
            note: format!("Migrated v1 {key}: {}", truncate_text(&rendered, 200)),
        }));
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

struct NewMetaSpec<'a> {
    kind: MetaKind,
    target: &'a str,
    quote: Option<String>,
    value_hash: Option<String>,
    source_ref: Option<String>,
    verdict: Option<&'a str>,
    data: BTreeMap<String, Value>,
    note: String,
}

fn make_meta_record(spec: NewMetaSpec<'_>) -> MetaRecord {
    let ts: DateTime<Utc> = Utc::now();
    let seq = MIGRATE_META_SEQ.fetch_add(1, Ordering::Relaxed);
    MetaRecord {
        id: format!("m-{}-{seq}", ts.timestamp_millis()),
        ts,
        author: "fes-migrate".to_owned(),
        kind: spec.kind,
        target: spec.target.to_owned(),
        quote: spec.quote,
        value_hash: spec.value_hash,
        source_ref: spec.source_ref,
        scope: None,
        verdict: spec.verdict.map(str::to_owned),
        resolved: false,
        supersedes: None,
        data: spec.data,
        note: spec.note,
    }
}

fn map_source_tier(raw_tier: Option<&str>, source_kind: Option<&str>, url: &str) -> &'static str {
    let t = raw_tier.unwrap_or("").trim().to_ascii_lowercase();
    let sk = source_kind.unwrap_or("").trim().to_ascii_lowercase();
    let u = url.to_ascii_lowercase();
    let is_gov = GOV_DOMAINS.iter().any(|dom| u.contains(dom));

    if matches!(
        t.as_str(),
        "0" | "0-primary" | "1" | "1a" | "1b" | "1-equivalent" | "1-equiv" | "primary" | "tier1"
    ) || matches!(
        sk.as_str(),
        "primary" | "primary-party" | "primary (publisher's own description)" | "tier1"
    ) {
        if t == "1b" {
            return "1B";
        }
        return if is_gov { "1A" } else { "1B" };
    }
    if matches!(t.as_str(), "2" | "2-press" | "tier2")
        || matches!(
            sk.as_str(),
            "secondary" | "news" | "reporting" | "press" | "primary-coverage" | "tier2"
        )
    {
        return "2";
    }
    "3"
}

fn map_verdict(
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

fn normalize_as_of(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned())
        .filter(|s| is_iso_date_str(s))
}
