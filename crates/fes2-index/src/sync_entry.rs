use crate::fs_scan::DiskFileStat;
use crate::protocol_store::{delete_entry_protocol_rows, insert_protocol_projections};
use fes2_model::{
    EntryId, EpistemicPolicySpec, EpistemicRole, ErrorCode, FesError, FieldSpec, FieldType,
    KbSchema, MetaKind, MetaRecord, SupersededLayerIndex, VerificationStatus,
};
use fes2_patch::{evaluate_verification_with_superseded_layers, ParsedEntry};
use fes2_protocols::{
    project_entry_protocols_with_context, ProtocolProjections, VerificationEvalContext,
};
use rusqlite::{params, Transaction};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn sql_err(err: rusqlite::Error) -> FesError {
    FesError::new(ErrorCode::IndexError, format!("SQLite index error: {err}"))
}

pub(crate) fn delete_entry_rows(
    tx: &Transaction<'_>,
    kb: &str,
    id: &str,
    has_rtree: bool,
) -> Result<(), FesError> {
    let existing_rowid: Option<i64> = tx
        .query_row(
            "SELECT entry_rowid FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| r.get(0),
        )
        .ok();
    if let Some(rid) = existing_rowid {
        tx.execute("DELETE FROM idx_fts WHERE rowid = ?1", params![rid])
            .map_err(sql_err)?;
        tx.execute("DELETE FROM idx_entry WHERE entry_rowid = ?1", params![rid])
            .map_err(sql_err)?;
    }
    for sql in [
        "DELETE FROM idx_field_scalar WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_field_list WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_edge WHERE (via_kb IS NULL AND src_kb = ?1 AND src_id = ?2) OR (via_kb = ?1 AND via_id = ?2)",
        "DELETE FROM idx_span WHERE kb = ?1 AND id = ?2",
    ] {
        tx.execute(sql, params![kb, id]).map_err(sql_err)?;
    }
    delete_entry_protocol_rows(tx, kb, id, has_rtree)?;
    Ok(())
}

pub(crate) fn dt_to_sortable_ns(dt: chrono::DateTime<chrono::Utc>) -> i64 {
    dt.timestamp_nanos_opt().unwrap_or_else(|| {
        if dt.timestamp() < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    })
}

pub(crate) struct MdSyncContext<'a> {
    pub(crate) known_kbs: &'a [String],
    pub(crate) superseded_layers: &'a SupersededLayerIndex,
    pub(crate) dirty_meta_by_fname: &'a BTreeMap<String, Vec<MetaRecord>>,
    pub(crate) known_meta_fnames_lower: &'a BTreeSet<String>,
    pub(crate) meta_dir_verified: bool,
}

pub(crate) fn index_single_md_file(
    tx: &Transaction<'_>,
    src: &crate::sync::KbDiskSource<'_>,
    f: &DiskFileStat,
    deleted_ids: &mut BTreeSet<String>,
    has_rtree: bool,
    (md_ctx, warnings): (&MdSyncContext<'_>, &mut Vec<String>),
) -> Result<Option<String>, FesError> {
    let Some((content_hash, parsed, eid)) =
        crate::sync_links::read_and_parse_md_for_sync(src.kb_name, f, warnings)?
    else {
        return Ok(None);
    };
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let owned_meta;
    let meta_records: &[MetaRecord] = if src.schema.has_unsupported_meta_format() {
        &[]
    } else {
        let meta_fname = eid.encoded_meta_filename();
        if let Some(cached) = md_ctx.dirty_meta_by_fname.get(&meta_fname) {
            cached.as_slice()
        } else if !md_ctx
            .known_meta_fnames_lower
            .contains(&meta_fname.to_ascii_lowercase())
        {
            &[]
        } else {
            owned_meta = crate::fs_scan::read_entry_meta_records_fast(
                src.root_dir,
                &eid,
                md_ctx.meta_dir_verified,
            )
            .unwrap_or_default();
            owned_meta.as_slice()
        }
    };
    if !src.schema.has_unsupported_meta_format() && eid.uses_hashed_meta_filename() {
        reconcile_hashed_meta_owner(tx, src.kb_name, &eid)?;
    }
    if crate::sync_links::has_earlier_indexed_path(tx, src.kb_name, eid.as_str(), &f.rel_path) {
        return Ok(Some(eid.as_str().to_owned()));
    }
    if !deleted_ids.remove(eid.as_str()) {
        delete_entry_rows(tx, src.kb_name, eid.as_str(), has_rtree)?;
    }
    let proj = project_entry_protocols_with_context(
        src.kb_name,
        eid.as_str(),
        src.schema.get_type_spec(entry_type),
        &parsed,
        meta_records,
        VerificationEvalContext {
            policy: &src.schema.epistemic,
            known_kbs: Some(md_ctx.known_kbs),
            superseded_layers: Some(md_ctx.superseded_layers),
        },
    );
    insert_entry_and_fts_rows(
        tx,
        &EntryInsertCtx {
            kb_name: src.kb_name,
            eid: eid.as_str(),
            rel_path: &f.rel_path,
            content_hash: &content_hash,
            mtime_ns: f.mtime_ns,
            parsed: &parsed,
            meta_records,
            policy: &src.schema.epistemic,
            known_kbs: md_ctx.known_kbs,
            superseded_layers: md_ctx.superseded_layers,
            proj: &proj,
        },
    )?;

    index_facets_and_links(
        tx,
        src.kb_name,
        src.schema,
        eid.as_str(),
        entry_type,
        &parsed,
    )?;
    insert_protocol_projections(tx, &proj, has_rtree)?;
    Ok(Some(eid.as_str().to_owned()))
}

struct EntryInsertCtx<'a> {
    kb_name: &'a str,
    eid: &'a str,
    rel_path: &'a str,
    content_hash: &'a str,
    mtime_ns: i64,
    parsed: &'a ParsedEntry,
    meta_records: &'a [MetaRecord],
    policy: &'a EpistemicPolicySpec,
    known_kbs: &'a [String],
    superseded_layers: &'a SupersededLayerIndex,
    proj: &'a ProtocolProjections,
}

fn insert_entry_and_fts_rows(
    tx: &Transaction<'_>,
    ctx: &EntryInsertCtx<'_>,
) -> Result<i64, FesError> {
    let parsed = ctx.parsed;
    let title = parsed
        .fields
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(ctx.eid);
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let summary = parsed
        .fields
        .get("summary")
        .and_then(serde_json::Value::as_str);
    let direct_status = parsed
        .fields
        .get("status")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fields_json = serde_json::to_string(&parsed.fields).unwrap_or_else(|_| "{}".to_owned());
    let (v_cnt, s_cnt, sw_cnt, corr_sw_cnt, ch_cnt) = tally_meta_signals(
        parsed,
        ctx.meta_records,
        ctx.policy,
        ctx.known_kbs,
        ctx.superseded_layers,
    );
    let (date_start_s, date_end_excl_s) = date_field_bounds(&parsed.fields);

    tx.execute(
        "INSERT INTO idx_entry (
            kb, id, title, entry_type, rel_path, summary, content_hash,
            fm_start, fm_end, body_start, body_end, fields_json, mtime_ns,
            date_start_s, date_end_excl_s,
            direct_status, verified_anchors, stale_anchors, negative_sweeps, corroborating_sweeps, open_challenges
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
        params![
            ctx.kb_name,
            ctx.eid,
            title,
            entry_type,
            ctx.rel_path,
            summary,
            ctx.content_hash,
            i64::try_from(parsed.frontmatter_lines.0).unwrap_or(1),
            i64::try_from(parsed.frontmatter_lines.1).unwrap_or(1),
            i64::try_from(parsed.body_lines.0).unwrap_or(1),
            i64::try_from(parsed.body_lines.1).unwrap_or(1),
            fields_json,
            ctx.mtime_ns,
            date_start_s,
            date_end_excl_s,
            direct_status,
            v_cnt,
            s_cnt,
            sw_cnt,
            corr_sw_cnt,
            ch_cnt,
        ],
    )
    .map_err(sql_err)?;
    let entry_rowid = tx.last_insert_rowid();

    let tags_text = extract_list_strings(&parsed.fields, "tags").join(" ");
    let aliases_text = ctx
        .proj
        .aliases
        .iter()
        .map(|a| a.alias.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let identifiers_text = ctx
        .proj
        .identifiers
        .iter()
        .map(|i| i.value.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    tx.execute(
        "INSERT INTO idx_fts (
            rowid, kb, id, title, summary, tags_text, body_text, aliases_text, identifiers_text
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            entry_rowid,
            ctx.kb_name,
            ctx.eid,
            title,
            summary.unwrap_or(""),
            tags_text,
            parsed.body_str(),
            aliases_text,
            identifiers_text,
        ],
    )
    .map_err(sql_err)?;
    Ok(entry_rowid)
}

fn date_field_bounds(fields: &BTreeMap<String, serde_json::Value>) -> (Option<i64>, Option<i64>) {
    let raw = match fields.get("date") {
        Some(serde_json::Value::String(s)) => s.trim().to_owned(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        None
        | Some(
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_),
        ) => return (None, None),
    };
    if raw.is_empty() {
        return (None, None);
    }
    fes2_protocols::parse_temporal_bounds(&raw).map_or((None, None), |(s, e, _)| (Some(s), Some(e)))
}

fn tally_meta_signals(
    doc: &ParsedEntry,
    records: &[MetaRecord],
    policy: &EpistemicPolicySpec,
    known_kbs: &[String],
    superseded_layers: &SupersededLayerIndex,
) -> (i64, i64, i64, i64, i64) {
    let active_verifs =
        crate::epistemic::active_verification_indices_with_kbs(records, policy, Some(known_kbs));
    let resolved_superseded_ids: BTreeSet<&str> = records
        .iter()
        .filter(|r| r.resolved)
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let mut verified = 0i64;
    let mut stale = 0i64;
    let mut sweeps = 0i64;
    let mut corr_sweeps = 0i64;
    let mut challenges = 0i64;
    for (idx, rec) in records.iter().enumerate() {
        let is_open = !rec.resolved && !resolved_superseded_ids.contains(rec.id.as_str());
        let verdict_lower = rec.verdict.as_deref().map(str::to_ascii_lowercase);
        match rec.kind {
            MetaKind::Verification => {
                if matches!(verdict_lower.as_deref(), Some("wrong" | "overstated")) {
                    if is_open {
                        challenges += 1;
                    }
                    continue;
                }
                if !active_verifs.contains(&idx) {
                    continue;
                }
                match evaluate_verification_with_superseded_layers(
                    doc,
                    rec,
                    Some(superseded_layers),
                ) {
                    Some(VerificationStatus::Fresh) => verified += 1,
                    Some(VerificationStatus::Stale { .. }) => stale += 1,
                    Some(VerificationStatus::Superseded { .. }) | None => {}
                }
            }
            MetaKind::Sweep => {
                sweeps += 1;
                if let Some(lower) = verdict_lower {
                    if matches!(lower.as_str(), "contradicts" | "falsifies" | "refutes") && is_open
                    {
                        challenges += 1;
                    } else if matches!(
                        lower.as_str(),
                        "supports" | "corroborates" | "supports_absence"
                    ) {
                        corr_sweeps += 1;
                    }
                }
            }
            MetaKind::Challenge if is_open => challenges += 1,
            MetaKind::Review
                if is_open && matches!(verdict_lower.as_deref(), Some("wrong" | "overstated")) =>
            {
                challenges += 1;
            }
            MetaKind::Challenge
            | MetaKind::WorkLog
            | MetaKind::PassLog
            | MetaKind::Review
            | MetaKind::Absorption
            | MetaKind::Comment => {}
        }
    }
    (verified, stale, sweeps, corr_sweeps, challenges)
}

const MAX_NESTED_OBJECT_DEPTH: usize = 32;

fn insert_scalar_or_list_field(
    tx: &Transaction<'_>,
    kb_name: &str,
    entry_id: &str,
    field: &str,
    val: &serde_json::Value,
    ignore_scalar_conflict: bool,
) -> Result<(), FesError> {
    let scalar_sql = if ignore_scalar_conflict {
        "INSERT OR IGNORE INTO idx_field_scalar (kb, id, field, val_text, val_num) VALUES (?1, ?2, ?3, ?4, ?5)"
    } else {
        "INSERT INTO idx_field_scalar (kb, id, field, val_text, val_num) VALUES (?1, ?2, ?3, ?4, ?5)"
    };
    let scalar = match val {
        serde_json::Value::String(s) => Some((s.clone(), None)),
        serde_json::Value::Number(n) => Some((n.to_string(), n.as_f64())),
        serde_json::Value::Bool(b) => Some((b.to_string(), None)),
        serde_json::Value::Array(items) => {
            for item in items {
                let s = match item {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    serde_json::Value::Null
                    | serde_json::Value::Array(_)
                    | serde_json::Value::Object(_) => continue,
                };
                tx.execute(
                    "INSERT INTO idx_field_list (kb, id, field, item_text) VALUES (?1, ?2, ?3, ?4)",
                    params![kb_name, entry_id, field, s],
                )
                .map_err(sql_err)?;
            }
            None
        }
        serde_json::Value::Null | serde_json::Value::Object(_) => None,
    };
    if let Some((text, num)) = scalar {
        tx.execute(scalar_sql, params![kb_name, entry_id, field, text, num])
            .map_err(sql_err)?;
    }
    Ok(())
}

fn index_declared_nested_object_fields(
    tx: &Transaction<'_>,
    (kb_name, entry_id): (&str, &str),
    (prefix, depth): (&str, usize),
    properties: &BTreeMap<String, FieldSpec>,
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), FesError> {
    if depth >= MAX_NESTED_OBJECT_DEPTH {
        return Ok(());
    }
    for (prop_name, prop_spec) in properties {
        let Some(prop_val) = obj.get(prop_name) else {
            continue;
        };
        let dotted = format!("{prefix}.{prop_name}");
        match prop_val {
            serde_json::Value::Object(sub_obj)
                if prop_spec.field_type == FieldType::Object
                    && !prop_spec.properties.is_empty() =>
            {
                index_declared_nested_object_fields(
                    tx,
                    (kb_name, entry_id),
                    (&dotted, depth + 1),
                    &prop_spec.properties,
                    sub_obj,
                )?;
            }
            serde_json::Value::String(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Bool(_)
            | serde_json::Value::Array(_) => {
                insert_scalar_or_list_field(tx, kb_name, entry_id, &dotted, prop_val, true)?;
            }
            serde_json::Value::Null | serde_json::Value::Object(_) => {}
        }
    }
    Ok(())
}

fn index_facets_and_links(
    tx: &Transaction<'_>,
    kb_name: &str,
    schema: &KbSchema,
    entry_id: &str,
    entry_type: &str,
    parsed: &ParsedEntry,
) -> Result<(), FesError> {
    let type_spec = schema.get_type_spec(entry_type);
    let mut edge_state = crate::sync_links::EdgeIndexState {
        kb_name,
        schema,
        entry_id,
        seen_typed_edges: BTreeSet::new(),
    };
    for (field, val) in &parsed.fields {
        if matches!(field.as_str(), "id" | "title" | "summary") {
            continue;
        }
        insert_scalar_or_list_field(tx, kb_name, entry_id, field, val, false)?;

        match type_spec.and_then(|ts| ts.fields.get(field)) {
            Some(fs) => {
                if fs.field_type == FieldType::Object && !fs.properties.is_empty() {
                    if let Some(obj) = val.as_object() {
                        index_declared_nested_object_fields(
                            tx,
                            (kb_name, entry_id),
                            (field, 0),
                            &fs.properties,
                            obj,
                        )?;
                    }
                }
                crate::sync_links::index_field_ref_edges(tx, &mut edge_state, field, fs, val)?;
            }
            None if schema.relations.contains_key(field) => {
                crate::sync_links::insert_ref_value_edges(tx, &mut edge_state, field, val)?;
            }
            None => {}
        }
    }

    crate::sync_links::index_format1_links(
        tx,
        kb_name,
        schema,
        entry_id,
        parsed,
        &mut edge_state.seen_typed_edges,
    )?;

    index_wikilinks_and_spans(tx, kb_name, entry_id, parsed)
}

fn index_wikilinks_and_spans(
    tx: &Transaction<'_>,
    kb_name: &str,
    entry_id: &str,
    parsed: &ParsedEntry,
) -> Result<(), FesError> {
    let mut seen_wikilinks: BTreeSet<(String, String)> = BTreeSet::new();
    for wl in &parsed.wikilinks {
        let dst_kb = wl.kb.as_deref().unwrap_or(kb_name);
        let target_id = wl.target_id.strip_suffix(".md").unwrap_or(&wl.target_id);
        if !seen_wikilinks.insert((dst_kb.to_owned(), target_id.to_owned())) {
            continue;
        }
        tx.execute(
            "INSERT INTO idx_edge (
                src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id,
                src_role, dst_role, weight, epistemic_role, source_kind
             ) VALUES (?1, ?2, 'wikilink', ?3, ?4, NULL, NULL, NULL, NULL, NULL, NULL, 'wikilink')",
            params![kb_name, entry_id, dst_kb, target_id],
        )
        .map_err(sql_err)?;
    }

    for sp in parsed.span_infos() {
        tx.execute(
            "INSERT INTO idx_span (kb, id, kind, selector, start_line, end_line) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                kb_name,
                entry_id,
                sp.kind,
                sp.selector,
                i64::try_from(sp.start_line).unwrap_or(1),
                i64::try_from(sp.end_line).unwrap_or(1)
            ],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

pub(crate) fn epistemic_role_str(role: EpistemicRole) -> &'static str {
    match role {
        EpistemicRole::Supports => "supports",
        EpistemicRole::Contradicts => "contradicts",
        EpistemicRole::DependsOn => "depends_on",
        EpistemicRole::Supersedes => "supersedes",
    }
}

fn extract_list_strings(fields: &BTreeMap<String, serde_json::Value>, key: &str) -> Vec<String> {
    fields
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn reconcile_hashed_meta_owner(
    tx: &Transaction<'_>,
    kb: &str,
    eid: &EntryId,
) -> Result<(), FesError> {
    let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
    let prev_id: Option<String> = tx
        .query_row(
            "SELECT entry_id FROM idx_file_stat WHERE kb = ?1 AND rel_path = ?2 AND kind IN ('meta', 'corrupt_meta')",
            params![kb, &meta_rel],
            |r| r.get(0),
        )
        .ok();
    let Some(old_id) = prev_id.filter(|old| old != eid.as_str()) else {
        return Ok(());
    };
    let (id, rel) = (eid.as_str(), meta_rel.as_str());
    tx.execute(
        "UPDATE idx_file_stat SET entry_id = ?1 WHERE kb = ?2 AND rel_path = ?3",
        params![id, kb, rel],
    )
    .map_err(sql_err)?;
    tx.execute(
        "DELETE FROM idx_meta_record WHERE kb = ?1 AND id = ?2",
        params![kb, id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "UPDATE idx_meta_record SET id = ?1 WHERE kb = ?2 AND id = ?3",
        params![id, kb, &old_id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "DELETE FROM idx_durable_claim WHERE kb = ?1 AND id = ?2",
        params![kb, id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "UPDATE idx_durable_claim SET id = ?1 WHERE kb = ?2 AND id = ?3",
        params![id, kb, &old_id],
    )
    .map_err(sql_err)?;
    Ok(())
}
