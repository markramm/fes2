use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_read::{load_entry_projection, locate_entry};
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EntryHit, EntryProjection, ErrorCode, FesError, FieldType, KbOrientSummary,
    KbTypeSummary, LeftOutItem, MetaRecordWithStatus, OrientOutcome, OrientRequest,
    OrientSectionSpec, ReadScope, SchemaKbDetail, SchemaOutcome, SchemaRequest,
};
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
    if req.claim_worker.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a target entry ID",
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
        kbs,
        epistemic_counts: total_epistemic_counts,
        focal_entry: None,
        lease: None,
        sections: BTreeMap::new(),
        left_out: Vec::new(),
    })
}

fn apply_focal_section_filters(focal: &mut EntryProjection, sec: &OrientSectionSpec) {
    if !sec.keep.is_empty() {
        focal
            .fields
            .retain(|k, _| sec.keep.iter().any(|allowed| allowed == k));
    }
    if !sec.meta_tail.is_empty() {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut selected: Vec<MetaRecordWithStatus> = Vec::new();
        for item in focal.meta_tail.iter().rev() {
            let kind_key = item.record.kind.as_str();
            let cap = sec.meta_tail.get(kind_key).copied().unwrap_or(0);
            let seen = counts.entry(kind_key.to_owned()).or_insert(0);
            if *seen < cap {
                *seen += 1;
                selected.push(item.clone());
            }
        }
        selected.reverse();
        focal.meta_tail = selected;
    }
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
    let Some(prof) = handle.schema().orient_profiles.get(profile_name) else {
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
    let focal_sec_opt = prof
        .sections
        .iter()
        .find(|s| s.source == "entry" && s.id.as_deref() == Some("{id}"));
    if let Some(focal_sec) = focal_sec_opt {
        apply_focal_section_filters(&mut focal, focal_sec);
    }
    let focal_sec_name = focal_sec_opt.map_or("focal_entry", |s| s.name.as_str());

    let budget = req.budget_words.unwrap_or(prof.budget_words);
    let mut left_out = Vec::new();
    let mut used_words =
        enforce_focal_budget(&mut focal, handle, focal_sec_name, budget, &mut left_out);
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();

    for sec in &prof.sections {
        if sec.source == "entry" && sec.id.as_deref() == Some("{id}") {
            continue;
        }
        let target_refs: Vec<(String, String)> = if sec.source == "entry" {
            sec.id
                .as_deref()
                .map(|id_s| vec![(handle.name().to_owned(), id_s.replace("{id}", &clean_id))])
                .unwrap_or_default()
        } else {
            follow_relation_paths(scoped, index, &scope, handle, &clean_id, &sec.follow)
        };

        let mut sec_hits = Vec::new();
        let mut sec_words = 0usize;
        for (tkb, tid) in target_refs {
            if !scope.contains(&tkb) {
                continue;
            }
            if let Some(mut hit) = load_hit_for_orient(index, &tkb, &tid) {
                let est_words = hit_estimated_words(&hit);
                if let Some(cap) = sec.cap_words {
                    if sec_words + est_words > cap {
                        left_out.push(LeftOutItem {
                            section: sec.name.clone(),
                            id: format!("{tkb}:{tid}"),
                            reason: format!("exceeded {cap}-word section cap"),
                        });
                        continue;
                    }
                }
                if used_words + est_words > budget {
                    left_out.push(LeftOutItem {
                        section: sec.name.clone(),
                        id: format!("{tkb}:{tid}"),
                        reason: format!("exceeded {budget}-word budget"),
                    });
                } else {
                    if !sec.keep.is_empty() {
                        hit.fields
                            .retain(|k, _| sec.keep.iter().any(|allowed| allowed == k));
                    }
                    sec_words += est_words;
                    used_words += est_words;
                    sec_hits.push(hit);
                }
            }
        }
        if !sec_hits.is_empty() {
            sections.insert(sec.name.clone(), sec_hits);
        }
    }

    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some(profile_name.to_owned()),
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: Some(focal),
        lease,
        sections,
        left_out,
    })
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
        let mut left_out = Vec::new();
        let mut used_words = match req.budget_words {
            Some(budget) => {
                enforce_focal_budget(&mut focal, handle, "focal_entry", budget, &mut left_out)
            }
            None => focal.body.split_whitespace().count(),
        };
        let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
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
        return Ok(OrientOutcome {
            library: scoped.library_name().to_owned(),
            profile: Some("default".to_owned()),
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

fn hit_estimated_words(hit: &EntryHit) -> usize {
    hit.summary
        .as_deref()
        .unwrap_or(&hit.title)
        .split_whitespace()
        .count()
        + 12
}

fn estimate_json_words(val: &serde_json::Value) -> usize {
    match val {
        serde_json::Value::String(s) => s.split_whitespace().count().max(1),
        serde_json::Value::Array(arr) => arr.iter().map(estimate_json_words).sum::<usize>().max(1),
        serde_json::Value::Object(map) => {
            map.values().map(estimate_json_words).sum::<usize>().max(1)
        }
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) | serde_json::Value::Null => 1,
    }
}

fn is_essential_focal_field(handle: &KbHandle, entry_type: &str, field: &str) -> bool {
    if matches!(field, "id" | "title" | "type" | "status" | "priority") {
        return true;
    }
    handle
        .schema()
        .types
        .get(entry_type)
        .and_then(|t| t.state_machine.as_ref())
        .is_some_and(|sm| sm.field == field)
}

fn enforce_focal_budget(
    focal: &mut EntryProjection,
    handle: &KbHandle,
    section_name: &str,
    budget: usize,
    left_out: &mut Vec<LeftOutItem>,
) -> usize {
    let mut body_words = focal.body.split_whitespace().count();
    let mut fields_words: usize = focal.fields.values().map(estimate_json_words).sum();
    if body_words + fields_words <= budget {
        return body_words + fields_words;
    }

    let mut non_essential: Vec<(String, usize)> = focal
        .fields
        .iter()
        .filter(|(k, _)| !is_essential_focal_field(handle, &focal.entry_type, k))
        .map(|(k, v)| (k.clone(), estimate_json_words(v)))
        .collect();
    non_essential.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    for (fname, fwords) in non_essential {
        if body_words + fields_words <= budget {
            break;
        }
        focal.fields.remove(&fname);
        fields_words = fields_words.saturating_sub(fwords);
        left_out.push(LeftOutItem {
            section: section_name.to_owned(),
            id: format!("{}:{}", focal.kb, focal.id),
            reason: format!(
                "dropped non-essential field '{fname}' ({fwords} words) to fit {budget}-word budget"
            ),
        });
    }

    let body_budget = budget.saturating_sub(fields_words);
    if body_words > body_budget {
        let kept: Vec<&str> = focal.body.split_whitespace().take(body_budget).collect();
        let kept_len = kept.len();
        focal.body = kept.join(" ");
        focal.body_truncated = true;
        left_out.push(LeftOutItem {
            section: section_name.to_owned(),
            id: format!("{}:{}", focal.kb, focal.id),
            reason: format!(
                "truncated body from {body_words} to {kept_len} words (exceeded {budget}-word budget)"
            ),
        });
        body_words = kept_len;
    }
    body_words + fields_words
}

fn push_budgeted_hit(
    sections: &mut BTreeMap<String, Vec<EntryHit>>,
    left_out: &mut Vec<LeftOutItem>,
    used_words: &mut usize,
    budget_opt: Option<usize>,
    section_name: &str,
    hit: EntryHit,
) {
    if let Some(budget) = budget_opt {
        let est_words = hit_estimated_words(&hit);
        if *used_words + est_words > budget {
            left_out.push(LeftOutItem {
                section: section_name.to_owned(),
                id: hit.entry_ref,
                reason: format!("exceeded {budget}-word budget"),
            });
            return;
        }
        *used_words += est_words;
    }
    sections
        .entry(section_name.to_owned())
        .or_default()
        .push(hit);
}

fn summarize_schema_relations(handle: &KbHandle) -> BTreeMap<String, String> {
    handle
        .schema()
        .relations
        .iter()
        .map(|(k, r)| {
            let role = r
                .effective_epistemic_role(k)
                .map(|er| format!(" (epistemic: {er:?})"))
                .unwrap_or_default();
            (k.clone(), format!("inverse: {}{role}", r.inverse))
        })
        .collect()
}

fn summarize_schema_types(handle: &KbHandle) -> BTreeMap<String, KbTypeSummary> {
    handle
        .schema()
        .types
        .iter()
        .map(|(tname, tspec)| {
            let fields = tspec
                .fields
                .iter()
                .map(|(fname, fspec)| {
                    let req = if fspec.required { " (required)" } else { "" };
                    let detail = if matches!(fspec.field_type, FieldType::Select) {
                        format!("select[{}]{req}", fspec.options.join("|"))
                    } else if !fspec.target_types.is_empty() {
                        format!(
                            "{:?}->[{}]{req}",
                            fspec.field_type,
                            fspec.target_types.join("|")
                        )
                    } else {
                        format!("{:?}{req}", fspec.field_type)
                    };
                    (fname.clone(), detail)
                })
                .collect();
            let states = tspec
                .state_machine
                .as_ref()
                .map(|sm| sm.states.clone())
                .unwrap_or_default();
            (
                tname.clone(),
                KbTypeSummary {
                    description: tspec.description.clone(),
                    fields,
                    states,
                },
            )
        })
        .collect()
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

pub fn exec_schema(
    scoped: &ScopedLibrary<'_>,
    req: &SchemaRequest,
) -> Result<SchemaOutcome, FesError> {
    let handles: Vec<&KbHandle> = if let Some(kb_name) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb_name), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };
    let kbs = handles
        .into_iter()
        .map(|h| SchemaKbDetail {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            storage: h.storage(),
            retention: h.retention(),
            relations: summarize_schema_relations(h),
            types: summarize_schema_types(h),
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
        })
        .collect();
    Ok(SchemaOutcome {
        library: scoped.library_name().to_owned(),
        kbs,
    })
}
