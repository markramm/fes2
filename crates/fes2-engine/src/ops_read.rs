use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_read_locate::resolve_and_validate_query_types;
pub(crate) use crate::ops_read_locate::{locate_entry, locate_indexed_entry};
pub use crate::ops_schema::exec_health;
use fes2_index::{
    compute_epistemic_summary, traverse_neighbors, NeighborsQuery, QueryPlanner,
    SemanticQueryContext, SqliteIndex,
};
use fes2_model::{
    Capability, EntryId, EntryProjection, ErrorCode, FesError, GetRequest, KbSchema,
    MetaAnchorTarget, MetaListRequest, MetaOutcome, MetaRecordWithStatus, NeighborsOutcome,
    NeighborsRequest, QueryOutcome, QueryRequest, SectionOutcome, SectionRequest,
};
use fes2_patch::{
    compute_blake3_hex, compute_layer_hashes, compute_stale_anchor_diff, compute_target_hash,
    evaluate_verification_with_superseded_layers, parse_entry_lenient, parse_meta_jsonl,
};

pub fn exec_query(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueryRequest,
    semantic_ctx: &SemanticQueryContext<'_>,
) -> Result<QueryOutcome, FesError> {
    let has_group_by = req
        .group_by
        .as_deref()
        .is_some_and(|g| !g.trim().is_empty());
    if req.limit == 0 && !req.facets_only && !has_group_by {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "query limit must be >= 1 (or pass group_by / facets_only with limit 0)",
        ));
    }
    for kb in &req.kbs {
        scoped.resolve_kb_for(Some(kb), Capability::Read)?;
    }
    let scope = scoped.read_scope();
    let expanded_types = resolve_and_validate_query_types(scoped, index, req)?;
    let suppress_hits = req.facets_only || (req.limit == 0 && has_group_by);
    let effective_req;
    let query_req = if suppress_hits || expanded_types.is_some() {
        let mut cloned = req.clone();
        if let Some(types) = expanded_types {
            cloned.entry_type = None;
            cloned.entry_types = types;
        }
        if suppress_hits {
            cloned.facets_only = true;
            cloned.limit = 1;
            cloned.include_fields = false;
            cloned.fields.clear();
        }
        effective_req = cloned;
        &effective_req
    } else {
        req
    };
    let mut outcome = QueryPlanner::default().execute_query_with_semantic(
        index,
        scoped.library_name(),
        &scope,
        query_req,
        semantic_ctx,
    )?;
    if suppress_hits {
        outcome.hits.clear();
    }
    if req.kbs.is_empty() {
        let unreadable = scoped.unreadable_kbs();
        for u in &unreadable {
            if !outcome.not_searched.contains(&u.kb) {
                outcome.not_searched.push(u.kb.clone());
            }
        }
        outcome.unreadable_kbs = unreadable;
    }
    Ok(outcome)
}

pub fn exec_get(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &GetRequest,
) -> Result<EntryProjection, FesError> {
    if req.from_index {
        let (kb_name, clean_id) =
            locate_indexed_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
        return load_entry_projection_from_index(
            scoped,
            index,
            &kb_name,
            &clean_id,
            req.max_body_lines,
        );
    }
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    load_entry_projection(
        scoped,
        index,
        handle,
        &clean_id,
        &rel_path,
        req.max_body_lines,
    )
}

pub fn exec_get_many(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    reqs: &[GetRequest],
) -> Result<Vec<EntryProjection>, FesError> {
    let mut out = Vec::with_capacity(reqs.len());
    for req in reqs {
        out.push(exec_get(scoped, index, req)?);
    }
    Ok(out)
}

pub(crate) fn load_entry_projection(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    handle: &KbHandle,
    id: &str,
    rel_path: &str,
    max_body_lines: Option<usize>,
) -> Result<EntryProjection, FesError> {
    let raw = handle.read_entry_raw(rel_path)?;
    let parsed = parse_entry_lenient(&raw, id)?;
    let content_hash = compute_blake3_hex(raw.as_bytes());
    let (frontmatter_hash, body_hash) = compute_layer_hashes(&raw);
    let title = parsed
        .fields
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(id)
        .to_owned();
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note")
        .to_owned();
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), id, &scope)?;

    let full_body = parsed.body_str();
    let (body, body_truncated) = truncate_body_lines(full_body, max_body_lines);

    let eid = EntryId::parse_lenient(id)?;
    let known_kbs = scoped.all_library_kb_names();
    let meta_tail = read_meta_with_status(handle, &eid, &parsed, &known_kbs)?;
    let warnings = handle
        .schema()
        .unsupported_meta_format_warning(handle.name())
        .into_iter()
        .collect();
    Ok(EntryProjection {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{}:{id}", handle.name()),
        kb: handle.name().to_owned(),
        id: id.to_owned(),
        title,
        entry_type,
        path: rel_path.to_owned(),
        content_hash,
        frontmatter_hash,
        body_hash,
        frontmatter_lines: parsed.frontmatter_lines,
        body_lines: parsed.body_lines,
        fields: parsed.fields.clone(),
        epistemic,
        spans: parsed.span_infos(),
        body,
        body_truncated,
        meta_tail,
        meta_tail_omitted: std::collections::BTreeMap::new(),
        from_index: false,
        warnings,
    })
}

fn truncate_body_lines(full_body: &str, max_body_lines: Option<usize>) -> (String, bool) {
    let Some(max_l) = max_body_lines else {
        return (full_body.to_owned(), false);
    };
    let all_lines: Vec<&str> = full_body.lines().collect();
    if all_lines.len() > max_l {
        (all_lines[..max_l].join("\n"), true)
    } else {
        (full_body.to_owned(), false)
    }
}

pub(crate) fn load_entry_projection_from_index(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    max_body_lines: Option<usize>,
) -> Result<EntryProjection, FesError> {
    let Some(rec) = index.get_indexed_entry(kb, id)? else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("entry '{id}' not found in SQLite index for KB '{kb}'"),
        ));
    };
    let fields: std::collections::BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&rec.fields_json).unwrap_or_default();
    let scope = crate::ops_orient_index::build_orient_read_scope(scoped, true);
    let epistemic = compute_epistemic_summary(index, kb, id, &scope)?;
    let (body, body_truncated) = truncate_body_lines(&rec.body_text, max_body_lines);
    let body_hash = compute_blake3_hex(rec.body_text.as_bytes());
    let warnings = scoped
        .resolve_kb_for(Some(kb), Capability::Read)
        .ok()
        .and_then(|h| h.schema().unsupported_meta_format_warning(h.name()))
        .into_iter()
        .collect();
    Ok(EntryProjection {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{kb}:{id}"),
        kb: kb.to_owned(),
        id: rec.id,
        title: rec.title,
        entry_type: rec.entry_type,
        path: rec.rel_path,
        content_hash: rec.content_hash,
        frontmatter_hash: String::new(),
        body_hash,
        frontmatter_lines: rec.frontmatter_lines,
        body_lines: rec.body_lines,
        fields,
        epistemic,
        spans: rec.spans,
        body,
        body_truncated,
        meta_tail: Vec::new(),
        meta_tail_omitted: std::collections::BTreeMap::new(),
        from_index: true,
        warnings,
    })
}

pub fn exec_section(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &SectionRequest,
) -> Result<SectionOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let content_hash = compute_blake3_hex(raw.as_bytes());
    let entry_ref = format!("{}:{clean_id}", handle.name());

    if let Some(raw_h) = &req.heading {
        let h_query = raw_h
            .strip_prefix("heading:")
            .or_else(|| raw_h.strip_prefix('#'))
            .unwrap_or(raw_h);
        let slug = EntryId::slugify(h_query);
        let Some(h) = parsed
            .headings
            .iter()
            .find(|h| h.slug == slug || h.title.eq_ignore_ascii_case(h_query))
        else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("heading '{h_query}' not found in '{clean_id}'"),
            ));
        };
        let target = MetaAnchorTarget::Heading(h.slug.clone());
        let value_hash = compute_target_hash(&parsed, &target, None)?;
        return Ok(SectionOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: clean_id,
            selector: format!("heading:{}", h.slug),
            start_line: h.start_line,
            end_line: h.end_line,
            content_hash,
            value_hash,
            content: parsed.raw[h.heading_byte_start..h.subtree_byte_end].to_owned(),
        });
    }
    if let Some(raw_b) = &req.block {
        let clean = raw_b
            .strip_prefix("block:")
            .unwrap_or(raw_b)
            .trim_start_matches('^');
        let blk = parsed.find_unique_block(clean)?;
        let target = MetaAnchorTarget::Block(clean.to_owned());
        let value_hash = compute_target_hash(&parsed, &target, None)?;
        return Ok(SectionOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: clean_id,
            selector: format!("block:^{clean}"),
            start_line: blk.start_line,
            end_line: blk.end_line,
            content_hash,
            value_hash,
            content: parsed.raw[blk.byte_start..blk.byte_end].to_owned(),
        });
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        "specify a selector ('^block-id', '#heading', --heading <heading>, or --block <^id>)",
    ))
}

pub fn exec_meta_list(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &MetaListRequest,
) -> Result<MetaOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let known_kbs = scoped.all_library_kb_names();
    let mut records = read_meta_with_status(handle, &eid, &parsed, &known_kbs)?;
    if let Some(filter_kind) = req.kind {
        records.retain(|r| r.record.kind == filter_kind);
    }
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records,
        epistemic,
    })
}

pub fn exec_neighbors(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &NeighborsRequest,
) -> Result<NeighborsOutcome, FesError> {
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let scope = scoped.read_scope();
    let schemas: std::collections::BTreeMap<&str, &KbSchema> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .map(|h| (h.name(), h.schema()))
        .collect();
    let edges = traverse_neighbors(
        index,
        &NeighborsQuery {
            root_kb: handle.name(),
            root_id: &clean_id,
            schemas: &schemas,
            scope: &scope,
        },
        req,
    )?;

    Ok(NeighborsOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        edges,
    })
}

pub(crate) fn read_meta_with_status(
    handle: &KbHandle,
    eid: &EntryId,
    parsed: &fes2_patch::ParsedEntry,
    known_kbs: &[String],
) -> Result<Vec<MetaRecordWithStatus>, FesError> {
    let Some(raw) = handle.read_meta_raw(eid)? else {
        return Ok(Vec::new());
    };
    let recs = parse_meta_jsonl(&raw).map_err(|err| {
        FesError::new(
            err.code,
            format!(".kb/meta/{}: {}", eid.encoded_meta_filename(), err.message),
        )
    })?;
    let mut superseded_by: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let policy = &handle.schema().epistemic;
    for rec in &recs {
        if rec.resolved
            || fes2_index::epistemic::is_promoting_verification_with_kbs(
                rec,
                policy,
                Some(known_kbs),
            )
        {
            if let Some(old_id) = &rec.supersedes {
                superseded_by.insert(old_id.clone(), rec.id.clone());
            }
        }
    }
    let mut latest_promoting_by_anchor: std::collections::HashMap<
        (String, Option<String>, Option<String>),
        String,
    > = std::collections::HashMap::new();
    for rec in &recs {
        if rec.resolved
            || !fes2_index::epistemic::is_promoting_verification_with_kbs(
                rec,
                policy,
                Some(known_kbs),
            )
            || superseded_by.contains_key(&rec.id)
        {
            continue;
        }
        if fes2_index::epistemic::is_migrated_meta_record(rec) {
            continue;
        }
        let key = fes2_index::epistemic::verification_anchor_key(rec);
        if let Some(prev_id) = latest_promoting_by_anchor.insert(key, rec.id.clone()) {
            superseded_by
                .entry(prev_id)
                .or_insert_with(|| rec.id.clone());
        }
    }
    let superseded_layers = crate::ops_artifact_store::load_kb_superseded_layers(handle)?;
    Ok(recs
        .into_iter()
        .map(|record| {
            let verification_status = if record.kind == fes2_model::MetaKind::Verification {
                if let Some(by) = superseded_by.get(&record.id) {
                    Some(fes2_model::VerificationStatus::Superseded {
                        superseded_by: by.clone(),
                    })
                } else {
                    evaluate_verification_with_superseded_layers(
                        parsed,
                        &record,
                        Some(&superseded_layers),
                    )
                }
            } else {
                None
            };
            let stale_diff = verification_status
                .as_ref()
                .and_then(|st| compute_stale_anchor_diff(parsed, &record, st));
            MetaRecordWithStatus {
                record,
                verification_status,
                stale_diff,
            }
        })
        .collect())
}
