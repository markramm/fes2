//! Reads: `query`, `get` and the entry projection both return.

pub(crate) mod locate;
pub(crate) mod meta;
pub(crate) mod not_found;
pub(crate) mod query_types;
pub(crate) mod skipped;

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
pub(crate) use crate::read::locate::{
    locate_entry, locate_indexed_entry, locate_leased_entry, names_kb,
};
use crate::read::query_types::{resolve_and_validate_query_types, resolve_query_exclude_types};
pub use crate::schema::exec_health;
use fes2_index::{
    compute_epistemic_summary, traverse_neighbors, NeighborsQuery, QueryExecCtx, QueryPlanner,
    SemanticQueryContext, SqliteIndex,
};
use fes2_model::{
    is_detail_field, Capability, EntryId, EntryKey, EntryProjection, ErrorCode, FesError,
    GetRequest, KbSchema, MetaAnchorTarget, MetaListRequest, MetaOutcome, MetaRecordWithStatus,
    NeighborsOutcome, NeighborsRequest, QueryOutcome, QueryRequest, ReadScope, SectionOutcome,
    SectionRequest,
};
use fes2_patch::{
    build_outline_from_body, compute_blake3_hex, compute_layer_hashes, compute_target_hash,
    parse_entry_lenient,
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
    let resolved_excludes = resolve_query_exclude_types(scoped, index, req)?;
    let suppress_hits = req.facets_only || (req.limit == 0 && has_group_by);
    let effective_req;
    let query_req = if suppress_hits || expanded_types.is_some() || !req.exclude_types.is_empty() {
        let mut cloned = req.clone();
        if let Some(types) = expanded_types {
            cloned.entry_type = None;
            cloned.entry_types = types;
        }
        if !req.exclude_types.is_empty() {
            cloned.exclude_types = resolved_excludes.expanded;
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
    let mut outcome = run_scoped_query(scoped, index, &scope, query_req, semantic_ctx)?;
    for note in resolved_excludes.dropped_notes {
        if !outcome.filters_dropped.contains(&note) {
            outcome.filters_dropped.push(note);
        }
    }
    if suppress_hits && (req.include_fields || !req.fields.is_empty()) {
        let note = "fields (ignored: facets_only)".to_owned();
        if !outcome.filters_dropped.contains(&note) {
            outcome.filters_dropped.push(note);
        }
    }
    if suppress_hits {
        outcome.hits.clear();
    } else if req.with_meta_fields {
        crate::read::meta::hydrate_query_hits_meta_fields(scoped, &mut outcome.hits)?;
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
    let mut searched = scoped.authorized_handles(Capability::Read);
    searched.retain(|h| outcome.searched.iter().any(|kb| kb == h.name()));
    outcome.skipped_files = skipped::list_skipped_files(index, searched)?;
    Ok(outcome)
}

pub(crate) fn run_scoped_query(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    req: &QueryRequest,
    semantic_ctx: &SemanticQueryContext<'_>,
) -> Result<QueryOutcome, FesError> {
    let schemas: std::collections::BTreeMap<&str, &KbSchema> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .map(|h| (h.name(), h.schema()))
        .collect();
    let exec_ctx = QueryExecCtx {
        index,
        library_name: scoped.library_name(),
        scope,
        semantic_ctx,
        schemas: Some(&schemas),
    };
    QueryPlanner::default().execute(&exec_ctx, req)
}

#[derive(Debug, Clone, Copy)]
struct GetReadOpts {
    max_body_lines: Option<usize>,
    outline: bool,
}

pub fn exec_get(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &GetRequest,
) -> Result<EntryProjection, FesError> {
    let opts = GetReadOpts {
        max_body_lines: req.max_body_lines,
        outline: req.outline,
    };
    if req.from_index {
        let EntryKey {
            kb: kb_name,
            id: clean_id,
        } = locate_indexed_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
        let mut proj =
            load_entry_projection_from_index_with_opts(scoped, index, &kb_name, &clean_id, opts)?;
        if req.with_meta_fields {
            crate::read::meta::hydrate_indexed_entry_meta_fields(scoped, index, &mut proj)?;
        }
        let schema_opt = scoped
            .resolve_kb_for(Some(&kb_name), Capability::Read)
            .ok()
            .map(KbHandle::schema);
        apply_get_projection(&mut proj, schema_opt, req);
        return Ok(proj);
    }
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let mut proj =
        load_entry_projection_with_opts(scoped, index, handle, &clean_id, &rel_path, opts)?;
    if req.with_meta_fields {
        let eid = EntryId::parse_lenient(&clean_id)?;
        crate::read::meta::hydrate_entry_meta_fields(handle, &eid, &mut proj)?;
    }
    apply_get_projection(&mut proj, Some(handle.schema()), req);
    Ok(proj)
}

fn apply_get_projection(proj: &mut EntryProjection, schema: Option<&KbSchema>, req: &GetRequest) {
    let mut include_all = false;
    let mut include_meta = false;
    let mut included_fields: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for raw in &req.include {
        let token = raw.trim();
        if token.eq_ignore_ascii_case("all") {
            include_all = true;
            include_meta = true;
        } else if token.eq_ignore_ascii_case("meta") || token.eq_ignore_ascii_case("meta_tail") {
            include_meta = true;
        } else if token.eq_ignore_ascii_case("claims") {
            included_fields.insert("claims");
        } else if !token.is_empty() {
            included_fields.insert(token);
        }
    }

    if !req.include_fields {
        proj.fields.clear();
    } else if !req.fields.is_empty() {
        let requested: std::collections::BTreeSet<&str> = req
            .fields
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .chain(included_fields.iter().copied())
            .collect();
        proj.fields.retain(|k, _| requested.contains(k.as_str()));
    } else if !include_all {
        let to_omit: Vec<String> = proj
            .fields
            .keys()
            .filter(|k| {
                is_detail_field(schema, &proj.entry_type, k)
                    && !included_fields.contains(k.as_str())
            })
            .cloned()
            .collect();
        for key in to_omit {
            proj.fields.remove(&key);
            proj.omitted.push(key);
        }
    }

    if !proj.meta_tail.is_empty() && !include_meta {
        proj.meta_tail.clear();
        proj.omitted.push("meta_tail".to_owned());
    }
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
    load_entry_projection_with_opts(
        scoped,
        index,
        handle,
        id,
        rel_path,
        GetReadOpts {
            max_body_lines,
            outline: false,
        },
    )
}

fn load_entry_projection_with_opts(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    handle: &KbHandle,
    id: &str,
    rel_path: &str,
    opts: GetReadOpts,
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

    let (outline, body, body_truncated) = if opts.outline {
        (Some(parsed.build_outline()), String::new(), false)
    } else {
        let (b, trunc) =
            crate::read::meta::truncate_body_lines(parsed.body_str(), opts.max_body_lines);
        (None, b, trunc)
    };

    let eid = EntryId::parse_lenient(id)?;
    let known_kbs = scoped.all_library_kb_names();
    let (meta_tail, meta_warnings) =
        crate::read::meta::read_meta_with_status_and_warnings(handle, &eid, &parsed, &known_kbs)?;
    let mut warnings: Vec<String> = handle
        .schema()
        .unsupported_meta_format_warning(handle.name())
        .into_iter()
        .collect();
    warnings.extend(meta_warnings);
    let mut proj = EntryProjection {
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
        fields: parsed.reported_fields(),
        meta_fields: None,
        kb_meta: None,
        meta_field_stale: Vec::new(),
        meta_field_orphaned: Vec::new(),
        epistemic,
        spans: parsed.span_infos(),
        outline,
        body,
        body_truncated,
        meta_tail,
        meta_tail_omitted: std::collections::BTreeMap::new(),
        omitted: Vec::new(),
        from_index: false,
        warnings,
    };
    mark_projection_hashes_truncated(&mut proj);
    Ok(proj)
}

pub(crate) fn load_entry_projection_from_index(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    max_body_lines: Option<usize>,
) -> Result<EntryProjection, FesError> {
    load_entry_projection_from_index_with_opts(
        scoped,
        index,
        kb,
        id,
        GetReadOpts {
            max_body_lines,
            outline: false,
        },
    )
}

fn load_entry_projection_from_index_with_opts(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    opts: GetReadOpts,
) -> Result<EntryProjection, FesError> {
    let Some(rec) = index.get_indexed_entry(kb, id)? else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("entry '{id}' not found in SQLite index for KB '{kb}'"),
        ));
    };
    let fields: std::collections::BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&rec.fields_json).unwrap_or_default();
    let scope = crate::orient::index::build_orient_read_scope(scoped, true);
    let epistemic = compute_epistemic_summary(index, kb, id, &scope)?;
    let body_hash = compute_blake3_hex(rec.body_text.as_bytes());
    let (outline, body, body_truncated) = if opts.outline {
        (
            Some(build_outline_from_body(
                &rec.body_text,
                rec.body_lines.0,
                rec.body_lines.1,
            )),
            String::new(),
            false,
        )
    } else {
        let (b, trunc) =
            crate::read::meta::truncate_body_lines(&rec.body_text, opts.max_body_lines);
        (None, b, trunc)
    };
    let handle_opt = scoped.resolve_kb_for(Some(kb), Capability::Read).ok();
    let unsupported_meta = handle_opt.is_some_and(|h| h.schema().has_unsupported_meta_format());
    let warnings = handle_opt
        .and_then(|h| h.schema().unsupported_meta_format_warning(h.name()))
        .into_iter()
        .collect();
    let meta_tail = if unsupported_meta {
        Vec::new()
    } else {
        index
            .list_meta_records_for_entry(kb, id)?
            .into_iter()
            .map(|record| MetaRecordWithStatus {
                record,
                verification_status: None,
                stale_diff: None,
            })
            .collect()
    };
    let mut proj = EntryProjection {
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
        meta_fields: None,
        kb_meta: None,
        meta_field_stale: Vec::new(),
        meta_field_orphaned: Vec::new(),
        epistemic,
        spans: rec.spans,
        outline,
        body,
        body_truncated,
        meta_tail,
        meta_tail_omitted: std::collections::BTreeMap::new(),
        omitted: Vec::new(),
        from_index: true,
        warnings,
    };
    mark_projection_hashes_truncated(&mut proj);
    Ok(proj)
}

fn mark_hash_truncated(hash: &mut String) {
    if !hash.is_empty() && !hash.starts_with("truncated:") {
        *hash = format!("truncated:{hash}");
    }
}

/// Prefixes non-empty `content_hash` and `body_hash` with `"truncated:"` whenever
/// `proj.body_truncated` is `true`, leaving `frontmatter_hash` real on live reads for
/// disjoint frontmatter-only CAS patches (`expect_frontmatter_hash`).
pub(crate) fn mark_projection_hashes_truncated(proj: &mut EntryProjection) {
    if proj.body_truncated {
        mark_hash_truncated(&mut proj.content_hash);
        mark_hash_truncated(&mut proj.body_hash);
    }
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
    let (mut records, warnings) =
        crate::read::meta::read_meta_with_status_and_warnings(handle, &eid, &parsed, &known_kbs)?;
    if let Some(filter_kind) = req.kind {
        records.retain(|r| r.record.kind == filter_kind);
    }
    if req.stale_only {
        records.retain(|r| {
            matches!(
                r.verification_status,
                Some(fes2_model::VerificationStatus::Stale { .. })
            )
        });
    }
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records,
        epistemic,
        warnings,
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
    let all_kbs_readable = scoped
        .all_library_kb_names()
        .iter()
        .all(|name| scope.contains(name));
    let edges = traverse_neighbors(
        index,
        &NeighborsQuery {
            root_kb: handle.name(),
            root_id: &clean_id,
            schemas: &schemas,
            scope: &scope,
            include_unmounted_external: all_kbs_readable,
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

pub(crate) use crate::read::meta::read_meta_with_status;
