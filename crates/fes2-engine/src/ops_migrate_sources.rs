use chrono::{DateTime, Utc};
use fes2_model::{FesError, MetaAnchorTarget, MetaKind, MetaRecord};
use fes2_patch::{collapse_ascii_whitespace, compute_target_hash, ParsedEntry};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::ops_migrate_logs::{
    insert_normalized_data_field, insert_normalized_json_field, make_meta_record, map_source_tier,
    normalize_as_of, object_timestamp, NewMetaSpec,
};
use crate::ops_migrate_meta::{attach_entry_verification_meta, build_fallback_item_record};
use crate::ops_migrate_transform::value_as_trimmed_string;

pub(crate) struct SourceContext<'a> {
    pub(crate) verification: Option<&'a str>,
    pub(crate) last_verified: Option<&'a str>,
    pub(crate) verified_at: Option<&'a str>,
    pub(crate) entry_date: Option<&'a str>,
    pub(crate) entry_ts: Option<DateTime<Utc>>,
}

pub(crate) fn append_source_records(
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

    let data = build_source_data_map(idx, obj, tier, ctx, attached_entry_verif);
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

fn build_source_data_map(
    idx: usize,
    obj: &serde_json::Map<String, Value>,
    tier: &str,
    ctx: &SourceContext<'_>,
    attached_entry_verif: &mut bool,
) -> BTreeMap<String, Value> {
    let as_of = [
        obj.get("date").and_then(value_as_trimmed_string),
        obj.get("fetched").and_then(value_as_trimmed_string),
        obj.get("accessed").and_then(value_as_trimmed_string),
        ctx.last_verified.map(str::to_owned),
        ctx.entry_date.map(str::to_owned),
    ]
    .into_iter()
    .find_map(normalize_as_of);

    let mut data: BTreeMap<String, Value> =
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    insert_normalized_data_field(&mut data, "source_key", "v1_source_key", "sources");
    insert_normalized_json_field(
        &mut data,
        "source_index",
        "v1_source_index",
        Value::Number(idx.into()),
    );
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
    data
}
