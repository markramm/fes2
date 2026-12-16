use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_orient_budget::{
    apply_focal_section_filters, apply_section_caps_and_budget, effective_priority_kinds,
    enforce_focal_budget, push_budgeted_hit, SectionBudgetTracker,
};
use crate::ops_orient_file::load_file_section_hits;
use crate::ops_orient_sources::{
    collect_hub_field_names, extract_direct_field_refs, filter_meta_tail_with_caps,
    record_omitted_meta_left_out, resolve_entry_refs_from_template, resolve_sibling_refs,
};
use crate::ops_read::{load_entry_projection, locate_entry};
use crate::ops_schema::{summarize_schema_relations, summarize_schema_types};
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EntryHit, EntryProjection, EpistemicState, EpistemicSummary, ErrorCode, FesError,
    KbOrientSummary, OrientOutcome, OrientRequest, OrientSectionSpec, ReadScope,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn exec_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    if let (Some(profile_name), Some(focal_id)) = (&req.profile, &req.id) {
        return exec_profile_orient(scoped, index, req, profile_name, focal_id);
    }
    if let (Some(single_arg), None) = (&req.profile, &req.id) {
        return exec_single_arg_orient(scoped, index, req, single_arg);
    }
    if let (None, Some(focal_id)) = (&req.profile, &req.id) {
        return exec_single_arg_orient(scoped, index, req, focal_id);
    }
    if req.claim_worker.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a target entry ID",
        ));
    }
    if req.cold_copy {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --cold-copy requires a target entry ID",
        ));
    }

    let handles: Vec<&KbHandle> = if let Some(kb_name) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb_name), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };

    let mut kbs = Vec::with_capacity(handles.len());
    let mut total_epistemic_counts = BTreeMap::new();
    for h in handles {
        let mut type_counts = BTreeMap::new();
        let mut epistemic_counts = BTreeMap::new();
        let rows = index.list_kb_entries_with_paths(h.name())?;

        for (eid, etype, _) in &rows {
            *type_counts.entry(etype.clone()).or_insert(0) += 1;
            if let Ok(ep) = compute_epistemic_summary(index, h.name(), eid) {
                let state_key = ep.state.as_str().to_owned();
                *epistemic_counts.entry(state_key.clone()).or_insert(0) += 1;
                *total_epistemic_counts.entry(state_key).or_insert(0) += 1;
            }
        }
        kbs.push(KbOrientSummary {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            total_entries: rows.len(),
            type_counts,
            epistemic_counts,
            relations: summarize_schema_relations(h),
            types: summarize_schema_types(h),
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
        });
    }

    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: None,
        cold_copy: false,
        kbs,
        epistemic_counts: total_epistemic_counts,
        focal_entry: None,
        lease: None,
        sections: BTreeMap::new(),
        left_out: Vec::new(),
    })
}

fn strip_for_cold_copy(focal: &mut EntryProjection) {
    focal.fields.clear();
    focal.meta_tail.clear();
    focal.meta_tail_omitted.clear();
    focal.epistemic = EpistemicSummary {
        state: EpistemicState::Unverified,
        verified_anchors: 0,
        stale_anchors: 0,
        negative_sweeps: 0,
        open_challenges: 0,
        supported_by: Vec::new(),
        contradicted_by: Vec::new(),
        compromised_premises: Vec::new(),
    };
}

fn maybe_claim_orient_lease(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    kb: &str,
    id: &str,
    req: &OrientRequest,
) -> Result<Option<fes2_model::LeaseRecord>, FesError> {
    let Some(worker) = &req.claim_worker else {
        return Ok(None);
    };
    scoped.require_capability(kb, Capability::Claim)?;
    let lease = index.claim_lease(kb, id, worker, None, req.claim_ttl_secs.unwrap_or(1800))?;
    Ok(Some(lease))
}

fn exec_profile_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &OrientRequest,
    profile_name: &str,
    focal_id: &str,
) -> Result<OrientOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), focal_id, Capability::Read)?;
    let Some(prof) = handle.schema().orient_profiles.get(profile_name).cloned() else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "orient profile '{profile_name}' not defined in KB '{}'",
                handle.name()
            ),
        )
        .with_did_you_mean(handle.schema().orient_profiles.keys().cloned().collect()));
    };
    let lease = maybe_claim_orient_lease(scoped, index, handle.name(), &clean_id, req)?;

    let scope = scoped.read_scope();
    let mut focal = load_entry_projection(scoped, index, handle, &clean_id, &rel_path, None)?;
    let raw_focal_fields = focal.fields.clone();
    let focal_sec_opt = prof
        .sections
        .iter()
        .find(|s| s.source == "entry" && s.id.as_deref() == Some("{id}"));
    let focal_sec_name = focal_sec_opt.map_or("focal_entry", |s| s.name.as_str());
    let budget = req.budget_words.unwrap_or(prof.budget_words);
    let mut left_out = Vec::new();
    let priority_kinds = effective_priority_kinds(&prof, focal_sec_opt);

    if req.cold_copy {
        strip_for_cold_copy(&mut focal);
    } else if let Some(focal_sec) = focal_sec_opt {
        apply_focal_section_filters(&mut focal, &prof, focal_sec, &mut left_out);
    } else if prof.meta_tail_cap_words.is_some() || !prof.priority_kinds.is_empty() {
        let records = std::mem::take(&mut focal.meta_tail);
        let (selected, omitted) = filter_meta_tail_with_caps(
            records,
            &BTreeMap::new(),
            prof.meta_tail_cap_words,
            &prof.priority_kinds,
        );
        focal.meta_tail = selected;
        if !omitted.is_empty() {
            record_omitted_meta_left_out(
                &focal.kb,
                &focal.id,
                focal_sec_name,
                &omitted,
                &mut left_out,
            );
            focal.meta_tail_omitted = omitted;
        }
    }

    let mut used_words = enforce_focal_budget(
        &mut focal,
        handle,
        focal_sec_name,
        budget,
        priority_kinds,
        &mut left_out,
    );
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();

    if !req.cold_copy {
        let focal_ctx = FocalOrientCtx {
            handle,
            id: &clean_id,
            raw_fields: &raw_focal_fields,
            entry_type: &focal.entry_type,
        };
        for sec in &prof.sections {
            if sec.source == "entry" && sec.id.as_deref() == Some("{id}") {
                continue;
            }
            let mut tracker = SectionBudgetTracker {
                used_words: &mut used_words,
                budget,
                left_out: &mut left_out,
            };
            let sec_hits =
                evaluate_profile_section(scoped, index, &scope, &focal_ctx, sec, &mut tracker)?;
            if !sec_hits.is_empty() {
                sections.insert(sec.name.clone(), sec_hits);
            }
        }
    }

    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some(profile_name.to_owned()),
        cold_copy: req.cold_copy,
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: Some(focal),
        lease,
        sections,
        left_out,
    })
}

struct FocalOrientCtx<'a> {
    handle: &'a KbHandle,
    id: &'a str,
    raw_fields: &'a BTreeMap<String, Value>,
    entry_type: &'a str,
}

fn evaluate_profile_section(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    focal: &FocalOrientCtx<'_>,
    sec: &OrientSectionSpec,
    tracker: &mut SectionBudgetTracker<'_>,
) -> Result<Vec<EntryHit>, FesError> {
    let raw_hits = if sec.source == "file" {
        load_file_section_hits(focal.handle, index, focal.id, focal.raw_fields, sec)?
    } else {
        let target_refs = resolve_section_targets(scoped, index, scope, focal, sec)?;
        let mut loaded = Vec::new();
        for (tkb, tid) in target_refs {
            if !scope.contains(&tkb) {
                continue;
            }
            if let Some(hit) = load_hit_for_orient(index, &tkb, &tid) {
                loaded.push(hit);
            }
        }
        loaded
    };
    Ok(apply_section_caps_and_budget(raw_hits, sec, tracker))
}

fn resolve_section_targets(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    focal: &FocalOrientCtx<'_>,
    sec: &OrientSectionSpec,
) -> Result<Vec<(String, String)>, FesError> {
    match sec.source.as_str() {
        "entry" => Ok(sec
            .id
            .as_deref()
            .map(|tpl| {
                resolve_entry_refs_from_template(
                    focal.handle.name(),
                    focal.id,
                    focal.raw_fields,
                    tpl,
                )
            })
            .unwrap_or_default()),
        "siblings" => {
            resolve_sibling_refs(index, scope, focal.handle, focal.id, focal.raw_fields, sec)
        }
        "hubs" => Ok(resolve_hub_targets(scoped, index, scope, focal, sec)),
        _ => Ok(follow_relation_paths(
            scoped,
            index,
            scope,
            focal.handle,
            focal.id,
            &sec.follow,
        )),
    }
}

fn resolve_hub_targets(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    focal: &FocalOrientCtx<'_>,
    sec: &OrientSectionSpec,
) -> Vec<(String, String)> {
    let field_names = collect_hub_field_names(focal.handle, focal.entry_type, sec);
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    for fname in field_names {
        if fname.contains("->") {
            for pair in
                follow_relation_paths(scoped, index, scope, focal.handle, focal.id, &[fname])
            {
                if seen.insert(pair.clone()) {
                    ordered.push(pair);
                }
            }
            continue;
        }
        for pair in extract_direct_field_refs(
            index,
            focal.handle.name(),
            focal.id,
            focal.raw_fields,
            &fname,
        ) {
            if seen.insert(pair.clone()) {
                ordered.push(pair);
            }
        }
        for pair in follow_relation_paths(scoped, index, scope, focal.handle, focal.id, &[fname]) {
            if seen.insert(pair.clone()) {
                ordered.push(pair);
            }
        }
    }
    ordered
}

fn follow_relation_paths(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    start_handle: &KbHandle,
    start_id: &str,
    paths: &[String],
) -> Vec<(String, String)> {
    let mut collected = BTreeSet::new();
    let start_pair = (start_handle.name().to_owned(), start_id.to_owned());
    for path_expr in paths {
        let hops: Vec<&str> = path_expr.split("->").map(str::trim).collect();
        let mut frontier = vec![start_pair.clone()];
        for hop in hops {
            let mut next_frontier = BTreeSet::new();
            for (cur_kb, cur_id) in &frontier {
                let schema = scoped
                    .resolve_kb_for(Some(cur_kb), Capability::Read)
                    .map_or_else(|_| start_handle.schema(), KbHandle::schema);
                for (nxt_kb, nxt_id) in
                    index.step_relation_hop_in_scope(cur_kb, schema, cur_id, hop, scope)
                {
                    next_frontier.insert((nxt_kb, nxt_id));
                }
            }
            frontier = next_frontier.into_iter().collect();
        }
        for pair in frontier {
            if pair != start_pair {
                collected.insert(pair);
            }
        }
    }
    collected.into_iter().collect()
}

fn exec_single_arg_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &OrientRequest,
    single_arg: &str,
) -> Result<OrientOutcome, FesError> {
    if let Ok((handle, clean_id, rel_path)) = locate_entry(
        scoped,
        index,
        req.kb.as_deref(),
        single_arg,
        Capability::Read,
    ) {
        let lease = maybe_claim_orient_lease(scoped, index, handle.name(), &clean_id, req)?;
        let scope = scoped.read_scope();
        let mut focal = load_entry_projection(scoped, index, handle, &clean_id, &rel_path, None)?;
        if req.cold_copy {
            strip_for_cold_copy(&mut focal);
        }
        let mut left_out = Vec::new();
        let mut used_words = match req.budget_words {
            Some(budget) => enforce_focal_budget(
                &mut focal,
                handle,
                "focal_entry",
                budget,
                &[],
                &mut left_out,
            ),
            None => focal.body.split_whitespace().count(),
        };
        let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
        if !req.cold_copy {
            for (_, dst_kb, dst_id) in
                index.outgoing_links_in_scope(handle.name(), &clean_id, &scope)?
            {
                if let Some(hit) = load_hit_for_orient(index, &dst_kb, &dst_id) {
                    push_budgeted_hit(
                        &mut sections,
                        &mut left_out,
                        &mut used_words,
                        req.budget_words,
                        "outgoing_links",
                        hit,
                    );
                }
            }
            for (_, src_kb, src_id) in
                index.incoming_links_in_scope(handle.name(), &clean_id, &scope)?
            {
                if let Some(hit) = load_hit_for_orient(index, &src_kb, &src_id) {
                    push_budgeted_hit(
                        &mut sections,
                        &mut left_out,
                        &mut used_words,
                        req.budget_words,
                        "incoming_links",
                        hit,
                    );
                }
            }
        }
        return Ok(OrientOutcome {
            library: scoped.library_name().to_owned(),
            profile: Some("default".to_owned()),
            cold_copy: req.cold_copy,
            kbs: Vec::new(),
            epistemic_counts: BTreeMap::new(),
            focal_entry: Some(focal),
            lease,
            sections,
            left_out,
        });
    }
    for h in scoped.authorized_handles(Capability::Read) {
        if h.schema().orient_profiles.contains_key(single_arg) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("orient profile '{single_arg}' requires an entry ID: 'fes orient {single_arg} <id>'"),
            ));
        }
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!("'{single_arg}' is neither an entry ID nor a declared orient profile"),
    ))
}

fn load_hit_for_orient(index: &SqliteIndex, kb: &str, id: &str) -> Option<EntryHit> {
    let summary_row = index.get_entry_summary(kb, id)?;
    let ep = compute_epistemic_summary(index, kb, id).ok()?;
    let fields = serde_json::from_str(&summary_row.fields_json).unwrap_or_default();
    Some(EntryHit {
        entry_ref: format!("{kb}:{id}"),
        kb: kb.to_owned(),
        id: id.to_owned(),
        title: summary_row.title,
        entry_type: summary_row.entry_type,
        path: summary_row.rel_path,
        content_hash: summary_row.content_hash,
        summary: summary_row.summary,
        epistemic_state: ep.state,
        score: None,
        snippet: None,
        fields,
    })
}
