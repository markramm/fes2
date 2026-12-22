//! Parameterless `fes orient <profile>`: profiles whose every section is static (an `entry` with a
//! literal `id:` or a `file` with a literal `path:`) need no focal entry, so they run without an ID.
//! Any section that interpolates `{id}` / `{field}` or walks the graph from the focal entry
//! (`refs`, `siblings`, `hubs`) still requires one and keeps returning `INVALID_ARGUMENT`.

use super::{evaluate_profile_section, FocalOrientCtx, OrientIndex};
use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_orient_budget::SectionBudgetTracker;
use crate::ops_orient_index::scoped_orient_unreadable;
use crate::ops_read::{locate_entry, locate_indexed_entry};
use fes2_model::{
    Capability, EntryHit, ErrorCode, FesError, OrientOutcome, OrientProfileSpec, OrientRequest,
    OrientSectionSpec,
};
use std::collections::BTreeMap;

fn section_texts(sec: &OrientSectionSpec) -> impl Iterator<Item = &str> {
    [
        &sec.id,
        &sec.from,
        &sec.path,
        &sec.fallback_glob,
        &sec.section,
    ]
    .into_iter()
    .filter_map(|o| o.as_deref())
}

/// First section of `prof` that depends on a focal entry, if any.
pub(crate) fn focal_dependent_section(prof: &OrientProfileSpec) -> Option<&OrientSectionSpec> {
    prof.sections.iter().find(|sec| {
        !matches!(sec.source.as_str(), "entry" | "file" | "pack_cards")
            || section_texts(sec).any(|t| t.contains('{'))
    })
}

/// Err when `name` is a declared profile that still needs an entry ID.
pub(crate) fn requires_entry_error(name: &str, sec: &OrientSectionSpec) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "orient profile '{name}' requires an entry ID: 'fes orient {name} <id>' (section '{}' depends on the focal entry)",
            sec.name
        ),
    )
}

fn matching_profiles<'a>(
    scoped: &ScopedLibrary<'a>,
    req: &OrientRequest,
    name: &str,
) -> Vec<&'a KbHandle> {
    scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .filter(|h| req.kb.as_deref().is_none_or(|kb| h.name() == kb))
        .filter(|h| h.schema().orient_profiles.contains_key(name))
        .collect()
}

fn entry_exists(
    scoped: &ScopedLibrary<'_>,
    index: &fes2_index::SqliteIndex,
    req: &OrientRequest,
    arg: &str,
) -> bool {
    let kb = req.kb.as_deref();
    let lookup = if req.from_index {
        locate_indexed_entry(scoped, index, kb, arg, Capability::Read).err()
    } else {
        locate_entry(scoped, index, kb, arg, Capability::Read).err()
    };
    // Any error other than NOT_FOUND (e.g. an ambiguous ID) means the name does resolve to
    // entries, so the entry path must report it instead of silently running the profile.
    lookup.is_none_or(|err| err.code != ErrorCode::NotFound)
}

/// Runs `fes orient <arg>` as a parameterless profile when `arg` is not an entry but names a
/// profile whose sections are all static. `None` means "not applicable; use the legacy path".
pub(super) fn try_exec_static_profile(
    scoped: &ScopedLibrary<'_>,
    index: &OrientIndex<'_>,
    req: &OrientRequest,
    arg: &str,
) -> Option<Result<OrientOutcome, FesError>> {
    let index = index.as_ref();
    let handles = matching_profiles(scoped, req, arg);
    let first = *handles.first()?;
    let prof = first.schema().orient_profiles.get(arg)?;
    if focal_dependent_section(prof).is_some() || entry_exists(scoped, index, req, arg) {
        return None;
    }
    if handles.len() > 1 {
        let names: Vec<&str> = handles.iter().map(|h| h.name()).collect();
        return Some(Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "orient profile '{arg}' is declared in several KBs ({}); pass --kb <name>",
                names.join(", ")
            ),
        )));
    }
    Some(run_static_profile(scoped, index, req, (first, arg, prof)))
}

fn run_static_profile(
    scoped: &ScopedLibrary<'_>,
    index: &fes2_index::SqliteIndex,
    req: &OrientRequest,
    (handle, name, prof): (&KbHandle, &str, &OrientProfileSpec),
) -> Result<OrientOutcome, FesError> {
    if req.claim_worker.is_some() || req.cold_copy {
        let flag = if req.claim_worker.is_some() {
            "--claim"
        } else {
            "--cold-copy"
        };
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "orient {flag} requires a target entry ID (profile '{name}' has no focal entry)"
            ),
        ));
    }
    let scope = scoped.read_scope();
    let raw_fields = BTreeMap::new();
    let ctx = FocalOrientCtx {
        handle,
        id: "",
        title: "",
        raw_fields: &raw_fields,
        entry_type: "",
    };
    let budget = req.budget_words.unwrap_or(prof.budget_words);
    let (mut used_words, mut left_out) = (0usize, Vec::new());
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
    for sec in &prof.sections {
        let mut tracker = SectionBudgetTracker {
            used_words: &mut used_words,
            budget,
            left_out: &mut left_out,
        };
        let hits = evaluate_profile_section(scoped, index, &scope, &ctx, sec, &mut tracker)?;
        if !hits.is_empty() {
            sections.insert(sec.name.clone(), hits);
        }
    }
    Ok(OrientOutcome {
        library: scoped.library_name().to_owned(),
        profile: Some(name.to_owned()),
        cold_copy: false,
        from_index: req.from_index,
        kbs: Vec::new(),
        epistemic_counts: BTreeMap::new(),
        focal_entry: None,
        lease: None,
        sections,
        left_out,
        unreadable_kbs: scoped_orient_unreadable(scoped, req.kb.as_deref()),
        warnings: Vec::new(),
    })
}
