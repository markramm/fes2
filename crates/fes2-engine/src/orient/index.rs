//! The parts of `fes orient` that read the index: the summary of a library or KB when no entry is
//! given, the brief for one entry, and the lease taken with `--claim`.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::orient::budget::{
    enforce_focal_budget, omit_orient_detail_fields, push_budgeted_hit, FocalBudgetParams,
};
use crate::orient::pack_cards::collect_library_pack_cards;
use crate::read::{locate_entry, locate_indexed_entry, names_kb};
use crate::schema::{summarize_schema_relations, summarize_schema_types};
use fes2_index::{compute_epistemic_summary, summarize_kb_counts, SqliteIndex};
use fes2_model::{
    Capability, EntryHit, EntryKey, EntryProjection, ErrorCode, FesError, KbOrientSummary,
    KbSchema, KbTypeSummary, LeaseRecord, OrientOutcome, OrientRequest, ReadScope, UnreadableKb,
};
use std::collections::BTreeMap;

pub(crate) fn exec_library_summary_orient(
    scoped: &ScopedLibrary<'_>,
    index_ref: &SqliteIndex,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    let mut kbs = Vec::new();
    let mut total_epistemic_counts = BTreeMap::new();
    let mut used_index = false;
    let orient_scope = build_orient_read_scope(scoped, req.from_index);
    if let Some(kb_name) = &req.kb {
        match scoped.resolve_kb_for(Some(kb_name), Capability::Read) {
            Ok(h) => kbs.push(summarize_handle_for_orient(
                index_ref,
                &orient_scope,
                h,
                &mut total_epistemic_counts,
            )?),
            Err(err) => {
                let from_index = req.from_index && scoped.find_unreadable(kb_name).is_some();
                if !from_index || !index_ref.has_indexed_kb(kb_name)? {
                    return Err(err);
                }
                used_index = true;
                kbs.push(summarize_kb_from_index(
                    index_ref,
                    &orient_scope,
                    kb_name,
                    &mut total_epistemic_counts,
                )?);
            }
        }
    } else {
        for h in scoped.authorized_handles(Capability::Read) {
            kbs.push(summarize_handle_for_orient(
                index_ref,
                &orient_scope,
                h,
                &mut total_epistemic_counts,
            )?);
        }
        if req.from_index {
            for u in scoped.unreadable_kbs() {
                if index_ref.has_indexed_kb(&u.kb)? {
                    used_index = true;
                    kbs.push(summarize_kb_from_index(
                        index_ref,
                        &orient_scope,
                        &u.kb,
                        &mut total_epistemic_counts,
                    )?);
                }
            }
        }
    }

    let sections = if req.kb.is_none() {
        collect_library_pack_cards(scoped, index_ref, &orient_scope)?
    } else {
        BTreeMap::new()
    };

    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: None,
        cold_copy: false,
        from_index: used_index,
        kbs,
        epistemic_counts: total_epistemic_counts,
        focal_entry: None,
        lease: None,
        sections,
        left_out: Vec::new(),
        unreadable_kbs: scoped_orient_unreadable(scoped, req.kb.as_deref()),
        warnings: Vec::new(),
    })
}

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
                match locate_indexed_entry(
                    scoped,
                    index,
                    req.kb.as_deref(),
                    focal_id,
                    Capability::Read,
                ) {
                    Ok(EntryKey { kb: idx_kb, .. }) => {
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
                    Err(idx_err)
                        if matches!(
                            idx_err.code,
                            ErrorCode::InvalidArgument | ErrorCode::IndexError
                        ) =>
                    {
                        return Err(idx_err);
                    }
                    // Not in the index either: the first lookup says why.
                    Err(_) => {}
                }
            }
            Err(err)
        }
    }
}

pub(crate) fn scoped_orient_unreadable(
    scoped: &ScopedLibrary<'_>,
    req_kb: Option<&str>,
) -> Vec<UnreadableKb> {
    let all = scoped.unreadable_kbs();
    match req_kb {
        Some(kb) => all.into_iter().filter(|u| u.kb == kb).collect(),
        None => all,
    }
}

pub(crate) fn single_arg_fallback_error(
    scoped: &ScopedLibrary<'_>,
    req: &OrientRequest,
    single_arg: &str,
    lookup_err: FesError,
) -> FesError {
    if lookup_err.code != ErrorCode::NotFound || fes2_model::split_entry_ref(single_arg).0.is_some()
    {
        return lookup_err;
    }
    for h in scoped.authorized_handles(Capability::Read) {
        if let Some(kb) = req.kb.as_deref() {
            if h.name() != kb {
                continue;
            }
        }
        if let Some(prof) = h.schema().orient_profiles.get(single_arg) {
            return match crate::orient::static_profile::focal_dependent_section(prof) {
                Some(sec) => {
                    crate::orient::static_profile::requires_entry_error(single_arg, sec)
                }
                None => FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "orient profile '{single_arg}' requires an entry ID: 'fes orient {single_arg} <id>'"
                    ),
                ),
            };
        }
    }
    let mut err = FesError::new(
        ErrorCode::NotFound,
        format!("'{single_arg}' is neither an entry ID nor a declared orient profile"),
    );
    let unreadable = scoped_orient_unreadable(scoped, req.kb.as_deref());
    if !req.from_index && !unreadable.is_empty() {
        let names: Vec<&str> = unreadable.iter().map(|u| u.kb.as_str()).collect();
        err = err.with_suggestion(format!(
            "Unreadable KB(s) skipped ({}). Pass --from-index to read cached index entries.",
            names.join(", ")
        ));
    }
    err
}

pub(crate) struct SingleArgOrientInput<'a> {
    pub scope: &'a ReadScope,
    pub req: &'a OrientRequest,
    pub kb_name: &'a str,
    pub clean_id: &'a str,
    pub handle_opt: Option<&'a KbHandle>,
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
    scope: &ReadScope,
    h: &KbHandle,
    total_epistemic_counts: &mut BTreeMap<String, usize>,
) -> Result<KbOrientSummary, FesError> {
    let counts = summarize_kb_counts(index, h.name(), scope)?;
    for (state_key, cnt) in &counts.epistemic_counts {
        *total_epistemic_counts.entry(state_key.clone()).or_insert(0) += cnt;
    }
    Ok(KbOrientSummary {
        kb: h.name().to_owned(),
        description: h.schema().description.clone(),
        total_entries: counts.total_entries,
        type_counts: counts.type_counts,
        epistemic_counts: counts.epistemic_counts,
        relations: summarize_schema_relations(h),
        types: summarize_schema_types(h),
        context: h.schema().context.clone(),
        orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
    })
}

pub(crate) fn summarize_kb_from_index(
    index: &SqliteIndex,
    scope: &ReadScope,
    kb: &str,
    total_epistemic_counts: &mut BTreeMap<String, usize>,
) -> Result<KbOrientSummary, FesError> {
    let counts = summarize_kb_counts(index, kb, scope)?;
    for (state_key, cnt) in &counts.epistemic_counts {
        *total_epistemic_counts.entry(state_key.clone()).or_insert(0) += cnt;
    }
    let types = counts
        .type_counts
        .keys()
        .map(|tname| {
            (
                tname.clone(),
                KbTypeSummary {
                    description: None,
                    aliases: Vec::new(),
                    fields: BTreeMap::new(),
                    states: Vec::new(),
                    state_machine: None,
                    unique_while_open: None,
                    protocols: None,
                    meta_fields: Vec::new(),
                },
            )
        })
        .collect();
    let relations = index.kb_relations_from_index(kb)?;
    Ok(KbOrientSummary {
        kb: kb.to_owned(),
        description: None,
        total_entries: counts.total_entries,
        type_counts: counts.type_counts,
        epistemic_counts: counts.epistemic_counts,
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
        crate::orient::cold::strip_for_cold_copy(
            &mut input.focal,
            input.handle_opt,
            &input.req.strip_sections,
        );
    }
    let mut left_out = Vec::new();
    if !input.req.cold_copy {
        omit_orient_detail_fields(
            &mut input.focal,
            input.schema_opt,
            "focal_entry",
            &[],
            &mut left_out,
        );
    }
    let mut used_words = match input.req.budget_words {
        Some(budget) => enforce_focal_budget(
            &mut input.focal,
            &FocalBudgetParams {
                schema: input.schema_opt,
                section_name: "focal_entry",
                budget,
                profile_budget: budget,
                priority_kinds: &[],
                pinned_keep: &[],
                cold_copy: input.req.cold_copy,
            },
            &mut left_out,
        ),
        None => input.focal.body.split_whitespace().count(),
    };
    if input.req.cold_copy {
        left_out.clear();
    }
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
    if !input.req.cold_copy {
        populate_single_arg_sections(
            scoped,
            index,
            &input,
            &mut used_words,
            &mut sections,
            &mut left_out,
        )?;
    }
    let (lease, unreadable_kbs) = if input.req.cold_copy {
        (
            crate::orient::cold::redact_cold_copy_lease(input.lease),
            Vec::new(),
        )
    } else {
        (
            input.lease,
            scoped_orient_unreadable(scoped, input.req.kb.as_deref()),
        )
    };
    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some("default".to_owned()),
        cold_copy: input.req.cold_copy,
        from_index: input.req.from_index,
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: Some(input.focal),
        lease,
        sections,
        left_out,
        unreadable_kbs,
        warnings: Vec::new(),
    })
}

fn populate_single_arg_sections(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    input: &SingleArgOrientInput<'_>,
    used_words: &mut usize,
    sections: &mut BTreeMap<String, Vec<EntryHit>>,
    left_out: &mut Vec<fes2_model::LeftOutItem>,
) -> Result<(), FesError> {
    for (_, dst_kb, dst_id) in
        index.outgoing_links_in_scope(input.kb_name, input.clean_id, input.scope)?
    {
        if let Some(hit) = load_hit_for_orient(scoped, index, input.scope, (&dst_kb, &dst_id), &[])?
        {
            push_budgeted_hit(
                sections,
                left_out,
                used_words,
                input.req.budget_words,
                "outgoing_links",
                hit,
            );
        }
    }
    for (_, src_kb, src_id) in
        index.incoming_links_in_scope(input.kb_name, input.clean_id, input.scope)?
    {
        if let Some(hit) = load_hit_for_orient(scoped, index, input.scope, (&src_kb, &src_id), &[])?
        {
            push_budgeted_hit(
                sections,
                left_out,
                used_words,
                input.req.budget_words,
                "incoming_links",
                hit,
            );
        }
    }
    let rem = input
        .req
        .budget_words
        .map(|b| b.saturating_sub(*used_words));
    crate::orient::pack_cards::maybe_append_focal_pack_cards(
        scoped,
        index,
        input.scope,
        (input.kb_name, &input.focal.title, &input.focal.fields),
        rem,
        sections,
    )?;
    Ok(())
}

pub(crate) fn load_hit_for_orient(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    (kb, id): (&str, &str),
    allowed_fields: &[String],
) -> Result<Option<EntryHit>, FesError> {
    let Some(summary_row) = index.get_entry_summary(kb, id)? else {
        return Ok(None);
    };
    let ep = compute_epistemic_summary(index, kb, id, scope)?;
    let mut fields: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&summary_row.fields_json).unwrap_or_default();
    let schema_opt = scoped
        .resolve_kb_for(Some(kb), Capability::Read)
        .ok()
        .map(KbHandle::schema);
    fields.retain(|k, _| {
        !fes2_model::is_detail_field(schema_opt, &summary_row.entry_type, k)
            || allowed_fields.iter().any(|allowed| allowed == k)
    });
    Ok(Some(EntryHit {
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
        meta_fields: None,
        body_truncated_by_model: false,
    }))
}

pub(crate) fn maybe_claim_orient_lease(
    scoped: &ScopedLibrary<'_>,
    index: Option<&mut SqliteIndex>,
    kb: &str,
    id: &str,
    rel_path: Option<&str>,
    req: &OrientRequest,
) -> Result<Option<fes2_model::LeaseRecord>, FesError> {
    let Some(raw_worker) = req.claim_worker.as_deref() else {
        return Ok(None);
    };
    let worker = raw_worker.trim();
    if worker.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a non-empty worker identifier",
        ));
    }
    let writable_index = index.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a writable session",
        )
    })?;
    let handle = scoped.resolve_kb_for(Some(kb), Capability::Claim)?;
    // The entry was looked up as a read, and a claim is a write. The id is alone in `profile` when
    // the caller passed one argument.
    if let Some(raw_id) = req.id.as_deref().or(req.profile.as_deref()) {
        if !names_kb(scoped, req.kb.as_deref(), raw_id) {
            scoped.require_no_unreadable_rival(kb, raw_id, Capability::Claim)?;
        }
    }
    let claimed = crate::queue::gates::claim_entry_with_gates(
        scoped,
        writable_index,
        &crate::queue::gates::ClaimGateParams {
            handle,
            clean_id: id,
            rel_path,
            worker,
            run_id: None,
            ttl_secs: req.claim_ttl_secs,
            durable: req.claim_durable,
        },
    )?;
    Ok(Some(crate::lease_scope::with_lease_scope(
        handle,
        claimed.lease,
    )))
}
