use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_orient_budget::{enforce_focal_budget, push_budgeted_hit};
use crate::ops_read::{locate_entry, locate_indexed_entry};
use crate::ops_schema::{summarize_schema_relations, summarize_schema_types};
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EntryHit, EntryProjection, FesError, KbOrientSummary, KbSchema, KbTypeSummary,
    LeaseRecord, OrientOutcome, OrientRequest, ReadScope,
};
use std::collections::BTreeMap;

pub(crate) fn resolve_profile_orient_entry<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    req: &OrientRequest,
    profile_name: &str,
    focal_id: &str,
) -> Result<(&'a KbHandle, String, String), FesError> {
    match locate_entry(scoped, index, req.kb.as_deref(), focal_id, Capability::Read) {
        Ok(found) => Ok(found),
        Err(err) => {
            if req.from_index {
                if let Ok((idx_kb, _)) = locate_indexed_entry(
                    scoped,
                    index,
                    req.kb.as_deref(),
                    focal_id,
                    Capability::Read,
                ) {
                    if let Some(u) = scoped.find_unreadable(&idx_kb) {
                        return Err(FesError::new(
                            u.error_code,
                            format!(
                                "KB '{idx_kb}' is unreadable so orient profile '{profile_name}' cannot be loaded from kb.yaml: {}",
                                u.reason
                            ),
                        )
                        .with_suggestion(format!(
                            "Omit the profile (`fes orient {focal_id} --from-index`) for index-backed default orientation."
                        )));
                    }
                }
            }
            Err(err)
        }
    }
}

pub(crate) struct SingleArgOrientInput<'a> {
    pub scope: &'a ReadScope,
    pub req: &'a OrientRequest,
    pub kb_name: &'a str,
    pub clean_id: &'a str,
    pub schema_opt: Option<&'a KbSchema>,
    pub focal: EntryProjection,
    pub lease: Option<LeaseRecord>,
}

pub(crate) fn build_orient_read_scope(
    scoped: &ScopedLibrary<'_>,
    include_unreadable: bool,
) -> ReadScope {
    let mut kbs = scoped.read_scope().kbs();
    if include_unreadable {
        for u in scoped.unreadable_kbs() {
            if !kbs.contains(&u.kb) {
                kbs.push(u.kb);
            }
        }
    }
    ReadScope::from_kbs(kbs)
}

pub(crate) fn summarize_handle_for_orient(
    index: &SqliteIndex,
    h: &KbHandle,
    total_epistemic_counts: &mut BTreeMap<String, usize>,
) -> Result<KbOrientSummary, FesError> {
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
    Ok(KbOrientSummary {
        kb: h.name().to_owned(),
        description: h.schema().description.clone(),
        total_entries: rows.len(),
        type_counts,
        epistemic_counts,
        relations: summarize_schema_relations(h),
        types: summarize_schema_types(h),
        context: h.schema().context.clone(),
        orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
    })
}

pub(crate) fn summarize_kb_from_index(
    index: &SqliteIndex,
    kb: &str,
    total_epistemic_counts: &mut BTreeMap<String, usize>,
) -> Result<KbOrientSummary, FesError> {
    let mut type_counts = BTreeMap::new();
    let mut epistemic_counts = BTreeMap::new();
    let rows = index.list_kb_entries_with_paths(kb)?;
    for (eid, etype, _) in &rows {
        *type_counts.entry(etype.clone()).or_insert(0) += 1;
        if let Ok(ep) = compute_epistemic_summary(index, kb, eid) {
            let state_key = ep.state.as_str().to_owned();
            *epistemic_counts.entry(state_key.clone()).or_insert(0) += 1;
            *total_epistemic_counts.entry(state_key).or_insert(0) += 1;
        }
    }
    let types = type_counts
        .keys()
        .map(|tname| {
            (
                tname.clone(),
                KbTypeSummary {
                    description: None,
                    fields: BTreeMap::new(),
                    states: Vec::new(),
                    state_machine: None,
                    unique_while_open: None,
                },
            )
        })
        .collect();
    let relations = index.kb_relations_from_index(kb)?;
    Ok(KbOrientSummary {
        kb: kb.to_owned(),
        description: None,
        total_entries: rows.len(),
        type_counts,
        epistemic_counts,
        relations,
        types,
        context: BTreeMap::new(),
        orient_profiles: Vec::new(),
    })
}

pub(crate) fn finish_single_arg_orient(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    mut input: SingleArgOrientInput<'_>,
) -> Result<OrientOutcome, FesError> {
    if input.req.cold_copy {
        crate::ops_orient::strip_for_cold_copy(&mut input.focal);
    }
    let mut left_out = Vec::new();
    let mut used_words = match input.req.budget_words {
        Some(budget) => enforce_focal_budget(
            &mut input.focal,
            input.schema_opt,
            "focal_entry",
            budget,
            &[],
            &mut left_out,
        ),
        None => input.focal.body.split_whitespace().count(),
    };
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
    if !input.req.cold_copy {
        for (_, dst_kb, dst_id) in
            index.outgoing_links_in_scope(input.kb_name, input.clean_id, input.scope)?
        {
            if let Some(hit) = load_hit_for_orient(index, &dst_kb, &dst_id) {
                push_budgeted_hit(
                    &mut sections,
                    &mut left_out,
                    &mut used_words,
                    input.req.budget_words,
                    "outgoing_links",
                    hit,
                );
            }
        }
        for (_, src_kb, src_id) in
            index.incoming_links_in_scope(input.kb_name, input.clean_id, input.scope)?
        {
            if let Some(hit) = load_hit_for_orient(index, &src_kb, &src_id) {
                push_budgeted_hit(
                    &mut sections,
                    &mut left_out,
                    &mut used_words,
                    input.req.budget_words,
                    "incoming_links",
                    hit,
                );
            }
        }
    }
    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some("default".to_owned()),
        cold_copy: input.req.cold_copy,
        from_index: input.req.from_index,
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: Some(input.focal),
        lease: input.lease,
        sections,
        left_out,
        unreadable_kbs: scoped.unreadable_kbs(),
    })
}

pub(crate) fn load_hit_for_orient(index: &SqliteIndex, kb: &str, id: &str) -> Option<EntryHit> {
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
