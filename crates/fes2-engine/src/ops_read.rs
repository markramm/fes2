use crate::library::{KbHandle, LibraryContext};
use fes2_index::{compute_epistemic_summary, FtsSearchBackend, SearchBackend, SqliteIndex};
use fes2_model::{
    EntryId, EntryProjection, ErrorCode, FesError, GetRequest, HealthOutcome, MetaAnchorTarget,
    MetaListRequest, MetaOutcome, MetaRecordWithStatus, NeighborEdge, NeighborsOutcome,
    NeighborsRequest, QueryOutcome, QueryRequest, SectionOutcome, SectionRequest,
};
use fes2_patch::{
    compute_blake3_hex, compute_target_hash, evaluate_verification, parse_entry_lenient,
    parse_meta_jsonl,
};

pub fn exec_health(ctx: &LibraryContext, index: &SqliteIndex) -> Result<HealthOutcome, FesError> {
    Ok(HealthOutcome {
        library: ctx.library_name.clone(),
        cache_db_path: ctx.cache_db_path.to_string_lossy().into_owned(),
        total_entries: index.total_entries(),
        kbs: ctx.kb_names(),
    })
}

pub fn exec_query(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &QueryRequest,
) -> Result<QueryOutcome, FesError> {
    for kb in &req.kbs {
        ctx.resolve_kb(Some(kb))?;
    }
    FtsSearchBackend.execute_query(index, &ctx.library_name, &ctx.kb_names(), req)
}

pub fn exec_get(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &GetRequest,
) -> Result<EntryProjection, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    load_entry_projection(ctx, index, handle, &clean_id, &rel_path, req.max_body_lines)
}

pub fn exec_get_many(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    reqs: &[GetRequest],
) -> Result<Vec<EntryProjection>, FesError> {
    let mut out = Vec::with_capacity(reqs.len());
    for req in reqs {
        out.push(exec_get(ctx, index, req)?);
    }
    Ok(out)
}

pub(crate) fn load_entry_projection(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    handle: &KbHandle,
    id: &str,
    rel_path: &str,
    max_body_lines: Option<usize>,
) -> Result<EntryProjection, FesError> {
    let abs_path = handle.root_dir().join(rel_path);
    let raw = std::fs::read_to_string(&abs_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", abs_path.display()),
        )
    })?;
    let parsed = parse_entry_lenient(&raw, id)?;
    let content_hash = compute_blake3_hex(raw.as_bytes());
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
    let epistemic = compute_epistemic_summary(index, handle.name(), id)?;

    let full_body = parsed.body_str();
    let (body, body_truncated) = if let Some(max_l) = max_body_lines {
        let all_lines: Vec<&str> = full_body.lines().collect();
        if all_lines.len() > max_l {
            (all_lines[..max_l].join("\n"), true)
        } else {
            (full_body.to_owned(), false)
        }
    } else {
        (full_body.to_owned(), false)
    };

    let eid = EntryId::parse_lenient(id)?;
    let meta_records = read_meta_with_status(handle, &eid, &parsed)?;

    Ok(EntryProjection {
        library: ctx.library_name.clone(),
        entry_ref: format!("{}:{id}", handle.name()),
        kb: handle.name().to_owned(),
        id: id.to_owned(),
        title,
        entry_type,
        path: rel_path.to_owned(),
        content_hash,
        frontmatter_lines: parsed.frontmatter_lines,
        body_lines: parsed.body_lines,
        fields: parsed.fields.clone(),
        epistemic,
        spans: parsed.span_infos(),
        body,
        body_truncated,
        meta_tail: meta_records,
    })
}

pub fn exec_section(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &SectionRequest,
) -> Result<SectionOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let raw = std::fs::read_to_string(handle.root_dir().join(&rel_path))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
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
            library: ctx.library_name.clone(),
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
        let Some(blk) = parsed.blocks.iter().find(|b| b.id == clean) else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("block '^{clean}' not found in '{clean_id}'"),
            ));
        };
        let target = MetaAnchorTarget::Block(clean.to_owned());
        let value_hash = compute_target_hash(&parsed, &target, None)?;
        return Ok(SectionOutcome {
            library: ctx.library_name.clone(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: clean_id,
            selector: format!("block:^{clean}"),
            start_line: blk.line,
            end_line: blk.line,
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
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &MetaListRequest,
) -> Result<MetaOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let raw = std::fs::read_to_string(handle.root_dir().join(rel_path))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let mut records = read_meta_with_status(handle, &eid, &parsed)?;
    if let Some(filter_kind) = req.kind {
        records.retain(|r| r.record.kind == filter_kind);
    }
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id)?;
    Ok(MetaOutcome {
        library: ctx.library_name.clone(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records,
        epistemic,
    })
}

pub fn exec_neighbors(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &NeighborsRequest,
) -> Result<NeighborsOutcome, FesError> {
    let (handle, clean_id, _) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let mut edges = Vec::new();

    for (rel, dst_kb, dst_id) in index.outgoing_links(handle.name(), &clean_id)? {
        let title_opt = index.entry_title(&dst_kb, &dst_id);
        let resolved = title_opt.is_some();
        let ep = resolved
            .then(|| compute_epistemic_summary(index, &dst_kb, &dst_id).ok())
            .flatten()
            .map(|s| s.state);
        edges.push(NeighborEdge {
            direction: "outgoing".to_owned(),
            relation: rel,
            kb: dst_kb,
            id: dst_id,
            title: title_opt,
            resolved,
            epistemic_state: ep,
        });
    }

    for (rel, src_kb, src_id) in index.incoming_links(handle.name(), &clean_id)? {
        let inv_rel = handle
            .schema()
            .relations
            .get(&rel)
            .map_or_else(|| format!("{rel}_from"), |r| r.inverse.clone());
        let title_opt = index.entry_title(&src_kb, &src_id);
        let ep = compute_epistemic_summary(index, &src_kb, &src_id)
            .ok()
            .map(|s| s.state);
        edges.push(NeighborEdge {
            direction: "incoming".to_owned(),
            relation: inv_rel,
            kb: src_kb,
            id: src_id,
            title: title_opt,
            resolved: true,
            epistemic_state: ep,
        });
    }

    Ok(NeighborsOutcome {
        library: ctx.library_name.clone(),
        kb: handle.name().to_owned(),
        id: clean_id,
        edges,
    })
}

/// Resolves `id` or `"kb:id"` across the active library, returning `(handle, clean_id, rel_path)`.
pub(crate) fn locate_entry<'a>(
    ctx: &'a LibraryContext,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
) -> Result<(&'a KbHandle, String, String), FesError> {
    let (effective_kb, id) = if let Some((prefix_kb, rest_id)) = raw_id.split_once(':') {
        (Some(prefix_kb), rest_id)
    } else {
        (kb_opt, raw_id)
    };
    if let Some(kb) = effective_kb {
        let handle = ctx.resolve_kb(Some(kb))?;
        let Some(path) = index.entry_rel_path(handle.name(), id) else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("entry '{id}' not found in KB '{}'", handle.name()),
            ));
        };
        Ok((handle, id.to_owned(), path))
    } else {
        let mut matches = Vec::new();
        for h in ctx.handles() {
            if let Some(path) = index.entry_rel_path(h.name(), id) {
                matches.push((h, path));
            }
        }
        match matches.len() {
            0 => Err(FesError::new(
                ErrorCode::NotFound,
                format!("entry '{id}' not found in library '{}'", ctx.library_name),
            )),
            1 => {
                let (h, path) = matches.remove(0);
                Ok((h, id.to_owned(), path))
            }
            _ => {
                let cands: Vec<String> = matches.iter().map(|(h, _)| h.name().to_owned()).collect();
                Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "entry '{id}' exists in multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{id}'",
                        cands.join(", ")
                    ),
                )
                .with_candidate_kbs(cands))
            }
        }
    }
}

pub(crate) fn read_meta_with_status(
    handle: &KbHandle,
    eid: &EntryId,
    parsed: &fes2_patch::ParsedEntry,
) -> Result<Vec<MetaRecordWithStatus>, FesError> {
    let path = handle
        .root_dir()
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let recs = parse_meta_jsonl(&raw)?;
    Ok(recs
        .into_iter()
        .map(|record| {
            let verification_status = evaluate_verification(parsed, &record);
            MetaRecordWithStatus {
                record,
                verification_status,
            }
        })
        .collect())
}
