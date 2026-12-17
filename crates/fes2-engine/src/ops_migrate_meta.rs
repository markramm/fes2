use chrono::{DateTime, Utc};
use fes2_model::{FesError, MetaAnchorTarget, MetaKind, MetaRecord};
use fes2_patch::{collapse_ascii_whitespace, compute_target_hash, ParsedEntry};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::ops_migrate_logs::{
    append_log_records, compute_deterministic_meta_id, disambiguate_record_ids, entry_default_ts,
    make_meta_record, map_source_tier, map_verdict, normalize_as_of, object_timestamp, NewMetaSpec,
};
use crate::ops_migrate_rels::LinkMetaItem;
use crate::ops_migrate_transform::value_as_trimmed_string;

pub(crate) fn extract_meta_records(
    fm: &BTreeMap<String, Value>,
    clean_fm: &BTreeMap<String, Value>,
    parsed: &ParsedEntry,
    body_lossy: &str,
    link_items: &[LinkMetaItem],
) -> Result<(Vec<MetaRecord>, usize), FesError> {
    let mut records = Vec::new();
    let mut tier3_downgrades = 0usize;
    let body_norm = collapse_ascii_whitespace(body_lossy);

    let verification = fm.get("verification").and_then(value_as_trimmed_string);
    let last_verified = fm.get("last_verified").and_then(value_as_trimmed_string);
    let verified_at = fm.get("verified_at").and_then(value_as_trimmed_string);
    let entry_ts = entry_default_ts(fm);
    let default_as_of = [
        fm.get("source_published_date"),
        fm.get("last_verified"),
        fm.get("date"),
    ]
    .into_iter()
    .flatten()
    .find_map(|v| normalize_as_of(value_as_trimmed_string(v)));

    let claims_items = value_as_item_slice(fm.get("claims"));
    let sources_items = value_as_item_slice(fm.get("sources"));
    let has_summary = clean_fm.contains_key("summary");
    let mut attached_entry_verif = false;

    if !claims_items.is_empty() {
        let claim_batch = ClaimBatchCtx {
            has_summary,
            body_norm: &body_norm,
            verification: verification.as_deref(),
            last_verified: last_verified.as_deref(),
            verified_at: verified_at.as_deref(),
            default_as_of: default_as_of.as_deref(),
            entry_ts,
        };
        append_claim_records(
            claims_items,
            parsed,
            &claim_batch,
            &mut attached_entry_verif,
            &mut records,
            &mut tier3_downgrades,
        )?;
    }

    if !sources_items.is_empty() {
        let entry_date = fm.get("date").and_then(value_as_trimmed_string);
        let src_ctx = SourceContext {
            verification: verification.as_deref(),
            last_verified: last_verified.as_deref(),
            verified_at: verified_at.as_deref(),
            entry_date: entry_date.as_deref(),
            entry_ts,
        };
        append_source_records(
            sources_items,
            parsed,
            &src_ctx,
            &mut attached_entry_verif,
            &mut records,
            &mut tier3_downgrades,
        )?;
    }

    if !attached_entry_verif
        && (verification.is_some() || last_verified.is_some() || verified_at.is_some())
    {
        append_bare_verification(
            parsed,
            verification.as_deref(),
            last_verified.as_deref(),
            verified_at.as_deref(),
            entry_ts,
            &mut records,
        )?;
    }

    if verification
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("disputed"))
    {
        let mut data = BTreeMap::new();
        data.insert(
            "v1_verification".to_owned(),
            Value::String("disputed".to_owned()),
        );
        records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Challenge,
            target: "entry",
            quote: None,
            value_hash: None,
            source_ref: None,
            verdict: None,
            data,
            note: "Migrated v1 verification=disputed flag".to_owned(),
            ts: entry_ts,
        }));
    }

    append_log_records(fm, link_items, entry_ts, &mut records);
    disambiguate_record_ids(&mut records);
    Ok((records, tier3_downgrades))
}

fn value_as_item_slice(val: Option<&Value>) -> &[Value] {
    match val {
        Some(Value::Array(arr)) => arr.as_slice(),
        Some(v @ Value::Object(_)) => std::slice::from_ref(v),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) | None => &[],
    }
}

fn attach_entry_verification_meta(
    data: &mut BTreeMap<String, Value>,
    verification: Option<&str>,
    last_verified: Option<&str>,
    verified_at: Option<&str>,
) {
    if let Some(v) = verification.filter(|s| !s.is_empty()) {
        data.entry("v1_verification".to_owned())
            .or_insert_with(|| Value::String(v.to_owned()));
    }
    if let Some(lv) = last_verified.filter(|s| !s.is_empty()) {
        let val = Value::String(lv.to_owned());
        if data.get("last_verified").is_some_and(|prev| prev != &val) {
            data.insert("entry_last_verified".to_owned(), val);
        } else {
            data.entry("last_verified".to_owned()).or_insert(val);
        }
    }
    if let Some(va) = verified_at.filter(|s| !s.is_empty()) {
        let val = Value::String(va.to_owned());
        if data.get("verified_at").is_some_and(|prev| prev != &val) {
            data.insert("entry_verified_at".to_owned(), val);
        } else {
            data.entry("verified_at".to_owned()).or_insert(val);
        }
    }
}

fn build_fallback_item_record(
    source_key: &str,
    idx: usize,
    item: &Value,
    ts: Option<DateTime<Utc>>,
) -> MetaRecord {
    let mut data = BTreeMap::new();
    data.insert(
        "source_key".to_owned(),
        Value::String(source_key.to_owned()),
    );
    data.insert("item_index".to_owned(), Value::Number(idx.into()));
    data.insert("raw_value".to_owned(), item.clone());
    let rendered = serde_json::to_string(item).unwrap_or_default();
    make_meta_record(NewMetaSpec {
        kind: MetaKind::Comment,
        target: "entry",
        quote: None,
        value_hash: None,
        source_ref: None,
        verdict: None,
        data,
        note: format!("Migrated v1 {source_key}[{idx}]: {rendered}"),
        ts,
    })
}

struct ClaimBatchCtx<'a> {
    has_summary: bool,
    body_norm: &'a str,
    verification: Option<&'a str>,
    last_verified: Option<&'a str>,
    verified_at: Option<&'a str>,
    default_as_of: Option<&'a str>,
    entry_ts: Option<DateTime<Utc>>,
}

fn append_claim_records(
    claims_items: &[Value],
    parsed: &ParsedEntry,
    batch: &ClaimBatchCtx<'_>,
    attached_entry_verif: &mut bool,
    records: &mut Vec<MetaRecord>,
    tier3_downgrades: &mut usize,
) -> Result<(), FesError> {
    for (idx, item) in claims_items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            records.push(build_fallback_item_record(
                "claims",
                idx,
                item,
                batch.entry_ts,
            ));
            continue;
        };
        let ctx = ClaimContext {
            idx,
            has_summary: batch.has_summary,
            body_norm: batch.body_norm,
            verification: batch.verification,
            default_as_of: batch.default_as_of,
            entry_ts: batch.entry_ts,
        };
        let mut rec = build_claim_verification(obj, parsed, &ctx, tier3_downgrades)?;
        if !*attached_entry_verif {
            attach_entry_verification_meta(
                &mut rec.data,
                batch.verification,
                batch.last_verified,
                batch.verified_at,
            );
            rec.id = compute_deterministic_meta_id(&rec);
            *attached_entry_verif = true;
        }
        records.push(rec);
    }
    Ok(())
}

struct ClaimContext<'a> {
    idx: usize,
    has_summary: bool,
    body_norm: &'a str,
    verification: Option<&'a str>,
    default_as_of: Option<&'a str>,
    entry_ts: Option<DateTime<Utc>>,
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
    let raw_tier = obj.get("tier").and_then(value_as_trimmed_string);
    let csource_kind = obj.get("source_kind").and_then(value_as_trimmed_string);
    let cread = obj.get("read").and_then(value_as_trimmed_string);

    let (parsed_target, quote_opt) = select_claim_anchor(ctx, &cval);
    let note = format_claim_note(&cid, &ctype, &cval, &cqual);

    let mut verdict = map_verdict(ctx.verification, cread.as_deref(), !curl.is_empty());
    let tier = map_source_tier(raw_tier.as_deref(), csource_kind.as_deref(), &curl);
    if tier == "3" && verdict == "verified" {
        verdict = "unconfirmed";
        *tier3_downgrades += 1;
    }

    let mut data: BTreeMap<String, Value> =
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    data.insert("source_key".to_owned(), Value::String("claims".to_owned()));
    data.insert("claim_index".to_owned(), Value::Number(ctx.idx.into()));
    insert_normalized_data_field(&mut data, "source_tier", "v1_source_tier", tier);
    data.insert("v1_claim_id".to_owned(), Value::String(cid));
    let excerpt = (!cspan.is_empty())
        .then_some(cspan)
        .or_else(|| (!cval.is_empty()).then_some(cval));
    if let Some(ex) = excerpt {
        data.entry("excerpt".to_owned())
            .or_insert_with(|| Value::String(ex));
    }
    let as_of = ["as_of", "date", "verified_at", "last_verified"]
        .into_iter()
        .find_map(|k| normalize_as_of(obj.get(k).and_then(value_as_trimmed_string)))
        .or_else(|| ctx.default_as_of.map(str::to_owned));
    if let Some(ao) = as_of {
        insert_normalized_data_field(&mut data, "as_of", "v1_as_of", &ao);
    }

    let record_ts = object_timestamp(
        obj,
        &[
            "verified_at",
            "ts",
            "timestamp",
            "last_verified",
            "date",
            "as_of",
        ],
    )
    .or(ctx.entry_ts);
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
        ts: record_ts,
    }))
}

fn select_claim_anchor(ctx: &ClaimContext<'_>, cval: &str) -> (MetaAnchorTarget, Option<String>) {
    if ctx.idx == 0 && cval.len() >= 12 && ctx.body_norm.contains(&collapse_ascii_whitespace(cval))
    {
        (MetaAnchorTarget::Quote, Some(cval.to_owned()))
    } else if ctx.idx == 0 && ctx.has_summary {
        (MetaAnchorTarget::Field("summary".to_owned()), None)
    } else {
        (MetaAnchorTarget::Entry, None)
    }
}

fn format_claim_note(cid: &str, ctype: &str, cval: &str, cqual: &str) -> String {
    let mut note_parts = vec![format!("[{cid}:{ctype}]")];
    if !cval.is_empty() {
        note_parts.push(collapse_ascii_whitespace(cval));
    }
    if !cqual.is_empty() {
        note_parts.push(format!("({})", collapse_ascii_whitespace(cqual)));
    }
    note_parts.join(" ")
}

struct SourceContext<'a> {
    verification: Option<&'a str>,
    last_verified: Option<&'a str>,
    verified_at: Option<&'a str>,
    entry_date: Option<&'a str>,
    entry_ts: Option<DateTime<Utc>>,
}

fn append_source_records(
    sources: &[Value],
    parsed: &ParsedEntry,
    ctx: &SourceContext<'_>,
    attached_entry_verif: &mut bool,
    records: &mut Vec<MetaRecord>,
    tier3_downgrades: &mut usize,
) -> Result<(), FesError> {
    let entry_hash = compute_target_hash(parsed, &MetaAnchorTarget::Entry, None)?;
    for (idx, item) in sources.iter().enumerate() {
        if item.is_string() {
            continue;
        }
        let Some(obj) = item.as_object() else {
            records.push(build_fallback_item_record(
                "sources",
                idx,
                item,
                ctx.entry_ts,
            ));
            continue;
        };
        let rec = build_single_source_record(
            idx,
            obj,
            &entry_hash,
            ctx,
            attached_entry_verif,
            tier3_downgrades,
        );
        records.push(rec);
    }
    Ok(())
}

fn build_single_source_record(
    idx: usize,
    obj: &serde_json::Map<String, Value>,
    entry_hash: &str,
    ctx: &SourceContext<'_>,
    attached_entry_verif: &mut bool,
    tier3_downgrades: &mut usize,
) -> MetaRecord {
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
        obj.get("accessed").and_then(value_as_trimmed_string),
        ctx.last_verified.map(str::to_owned),
        ctx.entry_date.map(str::to_owned),
    ]
    .into_iter()
    .find_map(normalize_as_of);

    let raw_tier = obj.get("tier").and_then(value_as_trimmed_string);
    let source_kind = obj.get("source_kind").and_then(value_as_trimmed_string);
    let tier = map_source_tier(raw_tier.as_deref(), source_kind.as_deref(), &surl);
    let is_verified = ctx
        .verification
        .is_some_and(|v| v.eq_ignore_ascii_case("source-verified"))
        || (ctx.last_verified.is_some() && !surl.is_empty());
    let mut verdict = if is_verified {
        "verified"
    } else {
        "unconfirmed"
    };
    if tier == "3" && verdict == "verified" {
        verdict = "unconfirmed";
        *tier3_downgrades += 1;
    }

    let label = if !stitle.is_empty() {
        stitle.as_str()
    } else if !surl.is_empty() {
        surl.as_str()
    } else {
        "source"
    };
    let mut note = format!("Migrated v1 source: {}", collapse_ascii_whitespace(label));
    if !spub.is_empty() {
        note.push_str(&format!(" ({spub})"));
    }

    let mut data: BTreeMap<String, Value> =
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    data.insert("source_key".to_owned(), Value::String("sources".to_owned()));
    data.insert("source_index".to_owned(), Value::Number(idx.into()));
    insert_normalized_data_field(&mut data, "source_tier", "v1_source_tier", tier);
    if let Some(ao) = as_of {
        insert_normalized_data_field(&mut data, "as_of", "v1_as_of", &ao);
    }
    if !*attached_entry_verif {
        attach_entry_verification_meta(
            &mut data,
            ctx.verification,
            ctx.last_verified,
            ctx.verified_at,
        );
        *attached_entry_verif = true;
    }

    let record_ts = object_timestamp(
        obj,
        &[
            "fetched",
            "verified_at",
            "ts",
            "timestamp",
            "accessed",
            "date",
            "as_of",
        ],
    )
    .or(ctx.entry_ts);
    let source_ref = (!surl.is_empty())
        .then_some(surl)
        .or_else(|| (!stitle.is_empty()).then_some(stitle));

    make_meta_record(NewMetaSpec {
        kind: MetaKind::Verification,
        target: "entry",
        quote: None,
        value_hash: Some(entry_hash.to_owned()),
        source_ref,
        verdict: Some(verdict),
        data,
        note,
        ts: record_ts,
    })
}

fn append_bare_verification(
    parsed: &ParsedEntry,
    verification: Option<&str>,
    last_verified: Option<&str>,
    verified_at: Option<&str>,
    entry_ts: Option<DateTime<Utc>>,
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
    attach_entry_verification_meta(&mut data, verification, last_verified, verified_at);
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
        ts: entry_ts,
    }));
    Ok(())
}

fn insert_normalized_data_field(
    data: &mut BTreeMap<String, Value>,
    key: &str,
    backup_key: &str,
    normalized: &str,
) {
    let norm_val = Value::String(normalized.to_owned());
    if let Some(prev) = data.get(key) {
        if prev != &norm_val {
            data.insert(backup_key.to_owned(), prev.clone());
        }
    }
    data.insert(key.to_owned(), norm_val);
}
