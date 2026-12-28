//! `fes orient`: a word-budgeted brief of a KB, or of one entry and what surrounds it.

pub(crate) mod budget;
pub(crate) mod cold;
pub(crate) mod file;
pub(crate) mod focal;
pub(crate) mod index;
pub(crate) mod pack_cards;
pub(crate) mod relations;
pub(crate) mod sources;
pub(crate) mod static_profile;

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::orient::budget::{apply_section_caps_and_budget, SectionBudgetTracker};
use crate::orient::file::{load_file_section_hits, FileSectionCtx};
use crate::orient::focal::{FirstFit, ProfileFocal};
use crate::orient::index::{
    build_orient_read_scope, exec_library_summary_orient, finish_single_arg_orient,
    load_hit_for_orient, maybe_claim_orient_lease, resolve_profile_orient_entry,
    scoped_orient_unreadable, single_arg_fallback_error, SingleArgOrientInput,
};
use crate::orient::pack_cards::{
    collect_pack_cards_for_section, maybe_append_focal_pack_cards, PackCardFocal,
};
use crate::orient::relations::follow_relation_paths;
use crate::orient::sources::{
    collect_hub_field_names, extract_direct_field_refs, resolve_entry_refs_from_template,
    resolve_sibling_refs,
};
use crate::read::{
    load_entry_projection, load_entry_projection_from_index, locate_entry, locate_indexed_entry,
};
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, EntryHit, EntryKey, ErrorCode, FesError, OrientOutcome, OrientProfileSpec,
    OrientRequest, OrientSectionSpec, ReadScope,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

enum OrientIndex<'a> {
    ReadOnly(&'a SqliteIndex),
    ReadWrite(&'a mut SqliteIndex),
}

impl OrientIndex<'_> {
    fn as_ref(&self) -> &SqliteIndex {
        match self {
            Self::ReadOnly(idx) => idx,
            Self::ReadWrite(idx) => idx,
        }
    }

    fn as_mut(&mut self) -> Option<&mut SqliteIndex> {
        match self {
            Self::ReadOnly(_) => None,
            Self::ReadWrite(idx) => Some(idx),
        }
    }
}

pub fn exec_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    let mut out = exec_orient_inner(scoped, OrientIndex::ReadWrite(index), req)?;
    if !req.cold_copy {
        out.warnings = crate::lease_scope::local_lease_warnings(scoped, &out.lease);
    }
    Ok(out)
}

pub fn exec_orient_read_only(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    exec_orient_inner(scoped, OrientIndex::ReadOnly(index), req)
}

fn exec_orient_inner(
    scoped: &ScopedLibrary<'_>,
    mut index: OrientIndex<'_>,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    cold::validate_cold_copy_args(req)?;
    if req.claim_durable && req.claim_worker.is_none() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --durable requires --claim <worker>",
        ));
    }
    if req
        .claim_worker
        .as_deref()
        .is_some_and(|w| w.trim().is_empty())
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a non-empty worker identifier",
        ));
    }
    if let (Some(profile_name), Some(focal_id)) = (&req.profile, &req.id) {
        return exec_profile_orient(scoped, &mut index, req, profile_name, focal_id);
    }
    if let (Some(single_arg), None) = (&req.profile, &req.id) {
        if let Some(out) = static_profile::try_exec_static_profile(scoped, &index, req, single_arg)
        {
            return out;
        }
        return exec_single_arg_orient(scoped, &mut index, req, single_arg);
    }
    if let (None, Some(focal_id)) = (&req.profile, &req.id) {
        return exec_single_arg_orient(scoped, &mut index, req, focal_id);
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

    exec_library_summary_orient(scoped, index.as_ref(), req)
}

/// Shrinks each section cap in proportion when the caller asks for less than the profile's budget.
fn scale_profile_caps(
    prof: &OrientProfileSpec,
    req: &OrientRequest,
    budget: usize,
) -> OrientProfileSpec {
    let mut scaled = prof.clone();
    if req.cold_copy || req.budget_words.is_none_or(|b| b >= prof.budget_words) {
        return scaled;
    }
    let total_declared_caps: usize = prof.sections.iter().filter_map(|s| s.cap_words).sum();
    let denom = prof.budget_words.max(total_declared_caps);
    for s in &mut scaled.sections {
        if let Some(cap) = s.cap_words {
            s.cap_words = Some(scale_section_cap(cap, budget, prof.budget_words, denom));
        }
    }
    scaled
}

fn find_profile(handle: &KbHandle, profile_name: &str) -> Result<OrientProfileSpec, FesError> {
    let profiles = &handle.schema().orient_profiles;
    profiles.get(profile_name).cloned().ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "orient profile '{profile_name}' not defined in KB '{}'",
                handle.name()
            ),
        )
        .with_did_you_mean(profiles.keys().cloned().collect())
    })
}

fn exec_profile_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut OrientIndex<'_>,
    req: &OrientRequest,
    profile_name: &str,
    focal_id: &str,
) -> Result<OrientOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        resolve_profile_orient_entry(scoped, index.as_ref(), req, profile_name, focal_id)?;
    let prof = find_profile(handle, profile_name)?;
    let claim_rel = (!req.from_index && !rel_path.is_empty()).then_some(rel_path.as_str());
    let lease = maybe_claim_orient_lease(
        scoped,
        index.as_mut(),
        handle.name(),
        &clean_id,
        claim_rel,
        req,
    )?;
    let index_ref = index.as_ref();

    let scope = scoped.read_scope();
    let mut focal = if req.from_index {
        load_entry_projection_from_index(scoped, index_ref, handle.name(), &clean_id, None)?
    } else {
        load_entry_projection(scoped, index_ref, handle, &clean_id, &rel_path, None)?
    };
    let raw_focal_fields = focal.fields.clone();
    let budget = req.budget_words.unwrap_or(prof.budget_words);
    let scaled_prof = scale_profile_caps(&prof, req, budget);
    let focal_sec_opt = scaled_prof
        .sections
        .iter()
        .find(|s| s.source == "entry" && s.id.as_deref() == Some("{id}"));
    let mut left_out = Vec::new();
    let whole_focal = focal.clone();
    let focal_fit = ProfileFocal {
        handle,
        prof: &prof,
        section: focal_sec_opt,
        req,
    };
    let mut used_words = focal_fit.fit(&mut focal, 0, &mut left_out);
    let first = FirstFit {
        words: used_words,
        cut: left_out.len(),
    };
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();

    if !req.cold_copy {
        let focal_ctx = FocalOrientCtx {
            handle,
            id: &clean_id,
            title: &focal.title,
            raw_fields: &raw_focal_fields,
            entry_type: &focal.entry_type,
        };
        let mut declared_pack_cards = false;
        for sec in &scaled_prof.sections {
            if sec.source == "entry" && sec.id.as_deref() == Some("{id}") {
                continue;
            }
            if sec.source == "pack_cards" {
                declared_pack_cards = true;
            }
            let mut tracker = SectionBudgetTracker {
                used_words: &mut used_words,
                budget,
                left_out: &mut left_out,
            };
            let sec_hits =
                evaluate_profile_section(scoped, index_ref, &scope, &focal_ctx, sec, &mut tracker)?;
            if !sec_hits.is_empty() {
                sections.insert(sec.name.clone(), sec_hits);
            }
        }
        used_words =
            focal_fit.give_back_unused(&mut focal, whole_focal, first, used_words, &mut left_out);
        if !declared_pack_cards {
            maybe_append_focal_pack_cards(
                scoped,
                index_ref,
                &scope,
                (handle.name(), &focal.title, &raw_focal_fields),
                Some(budget.saturating_sub(used_words)),
                &mut sections,
            );
        }
    }

    let (lease, unreadable_kbs) = if req.cold_copy {
        (cold::redact_cold_copy_lease(lease), Vec::new())
    } else {
        (lease, scoped_orient_unreadable(scoped, req.kb.as_deref()))
    };
    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some(profile_name.to_owned()),
        cold_copy: req.cold_copy,
        from_index: req.from_index,
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: Some(focal),
        lease,
        sections,
        left_out,
        unreadable_kbs,
        warnings: Vec::new(),
    })
}

struct FocalOrientCtx<'a> {
    handle: &'a KbHandle,
    id: &'a str,
    title: &'a str,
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
        let file_ctx = FileSectionCtx {
            handle: focal.handle,
            index,
            scope,
            focal_id: focal.id,
            raw_fields: focal.raw_fields,
        };
        load_file_section_hits(&file_ctx, sec, tracker.left_out)?
    } else if sec.source == "pack_cards" {
        let card_focal = PackCardFocal {
            kb: (!focal.id.is_empty()).then_some(focal.handle.name()),
            title: (!focal.title.is_empty()).then_some(focal.title),
            fields: focal.raw_fields,
        };
        collect_pack_cards_for_section(scoped, index, scope, &card_focal, sec)
    } else {
        let target_refs = resolve_section_targets(scoped, index, scope, focal, sec)?;
        let mut loaded = Vec::new();
        for EntryKey { kb: tkb, id: tid } in target_refs {
            if !scope.contains(&tkb) {
                continue;
            }
            if let Some(hit) = load_hit_for_orient(scoped, index, scope, (&tkb, &tid), &sec.keep) {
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
) -> Result<Vec<EntryKey>, FesError> {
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
) -> Vec<EntryKey> {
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

fn scale_section_cap(cap: usize, req_budget: usize, profile_budget: usize, denom: usize) -> usize {
    if req_budget >= profile_budget || denom == 0 {
        return cap;
    }
    let scaled =
        (u128::from(cap as u64) * u128::from(req_budget as u64)) / u128::from(denom as u64);
    usize::try_from(scaled).unwrap_or(cap).max(1)
}

fn exec_single_arg_orient(
    scoped: &ScopedLibrary<'_>,
    index: &mut OrientIndex<'_>,
    req: &OrientRequest,
    single_arg: &str,
) -> Result<OrientOutcome, FesError> {
    if req.from_index {
        match locate_indexed_entry(
            scoped,
            index.as_ref(),
            req.kb.as_deref(),
            single_arg,
            Capability::Read,
        ) {
            Ok(EntryKey {
                kb: kb_name,
                id: clean_id,
            }) => {
                let lease = maybe_claim_orient_lease(
                    scoped,
                    index.as_mut(),
                    &kb_name,
                    &clean_id,
                    None,
                    req,
                )?;
                let index_ref = index.as_ref();
                let scope = build_orient_read_scope(scoped, true);
                let focal =
                    load_entry_projection_from_index(scoped, index_ref, &kb_name, &clean_id, None)?;
                let handle_opt = scoped.resolve_kb_for(Some(&kb_name), Capability::Read).ok();
                let schema_opt = handle_opt.map(KbHandle::schema);
                finish_single_arg_orient(
                    scoped,
                    index_ref,
                    SingleArgOrientInput {
                        scope: &scope,
                        req,
                        kb_name: &kb_name,
                        clean_id: &clean_id,
                        handle_opt,
                        schema_opt,
                        focal,
                        lease,
                    },
                )
            }
            Err(err) => Err(single_arg_fallback_error(scoped, req, single_arg, err)),
        }
    } else {
        match locate_entry(
            scoped,
            index.as_ref(),
            req.kb.as_deref(),
            single_arg,
            Capability::Read,
        ) {
            Ok((handle, clean_id, rel_path)) => {
                let rel = Some(rel_path.as_str());
                let lease = maybe_claim_orient_lease(
                    scoped,
                    index.as_mut(),
                    handle.name(),
                    &clean_id,
                    rel,
                    req,
                )?;
                let index_ref = index.as_ref();
                let scope = build_orient_read_scope(scoped, false);
                let focal =
                    load_entry_projection(scoped, index_ref, handle, &clean_id, &rel_path, None)?;
                finish_single_arg_orient(
                    scoped,
                    index_ref,
                    SingleArgOrientInput {
                        scope: &scope,
                        req,
                        kb_name: handle.name(),
                        clean_id: &clean_id,
                        handle_opt: Some(handle),
                        schema_opt: Some(handle.schema()),
                        focal,
                        lease,
                    },
                )
            }
            Err(err) => Err(single_arg_fallback_error(scoped, req, single_arg, err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scale_section_cap;

    #[test]
    fn scale_section_cap_scales_proportionally_below_profile_budget() {
        assert_eq!(scale_section_cap(1500, 800, 5000, 5000), 240);
        assert_eq!(scale_section_cap(300, 800, 5000, 5000), 48);
        assert_eq!(scale_section_cap(600, 800, 5000, 5000), 96);
        assert_eq!(scale_section_cap(500, 800, 5000, 5000), 80);
        assert_eq!(scale_section_cap(1400, 800, 5000, 5000), 224);
        assert_eq!(scale_section_cap(700, 800, 5000, 5000), 112);
    }

    #[test]
    fn scale_section_cap_noop_at_or_above_profile_budget() {
        assert_eq!(scale_section_cap(1500, 5000, 5000, 5000), 1500);
        assert_eq!(scale_section_cap(500, 8000, 5000, 5000), 500);
        assert_eq!(scale_section_cap(1, 10, 5000, 5000), 1);
    }
}
