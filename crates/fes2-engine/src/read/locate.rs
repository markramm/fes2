//! Resolves an entry reference (`id`, `<kb>:<id>` or a `.md` path) to one file.
//!
//! An id that more than one file in a KB uses is refused as ambiguous, with the candidate paths
//! listed. A path picks one of them. See ADR-0055 §4.5.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::read::not_found::{entry_not_found_in_library, with_letter_case_hint};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryKey, ErrorCode, FesError};
use std::collections::BTreeSet;

fn is_md_path_ref(raw: &str) -> bool {
    raw.len() > 3 && raw[raw.len() - 3..].eq_ignore_ascii_case(".md")
}

fn normalize_rel_path_ref(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let mut trimmed = normalized.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

fn ambiguous_id_error(kb: &str, id: &str, paths: &[String]) -> FesError {
    let example = paths.first().map_or("path/to/file.md", String::as_str);
    FesError::new(
        ErrorCode::Ambiguous,
        format!(
            "entry id '{id}' in KB '{kb}' is ambiguous; matches {} files: {}",
            paths.len(),
            paths.join(", ")
        ),
    )
    .with_candidate_paths(paths.to_vec())
    .with_suggestion(format!(
        "Disambiguate with a KB-relative file path (e.g. '{kb}:{example}' or '{example}') or resolve the duplicate ID reported by `fes lint`."
    ))
}

/// Whether the caller said which KB it means, with `kb_opt` or a `<kb>:` prefix.
pub(crate) fn names_kb(scoped: &ScopedLibrary<'_>, kb_opt: Option<&str>, raw_id: &str) -> bool {
    kb_opt.is_some() || has_readable_kb_prefix(scoped, raw_id)
}

fn has_readable_kb_prefix(scoped: &ScopedLibrary<'_>, raw_id: &str) -> bool {
    fes2_model::split_entry_ref(raw_id)
        .0
        .is_some_and(|kb| scoped.resolve_kb_for(Some(kb), Capability::Read).is_ok())
}

/// Resolves `id`, `<kb>:<id>`, `<rel_path>.md`, or `<kb>:<rel_path>.md` inside authorized scope.
/// Refuses duplicated IDs inside a KB with `ErrorCode::Ambiguous` listing all candidate paths.
/// Unless `cap` is `Read`, a reference without a KB is refused while a KB that could take the write
/// cannot be read.
pub(crate) fn locate_entry<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    cap: Capability,
) -> Result<(&'a KbHandle, String, String), FesError> {
    locate(scoped, index, kb_opt, raw_id, cap, None)
}

/// `locate_entry` for a worker that renews or releases its own lease. A bare id is accepted while
/// another KB cannot be read if the lease shows which entry `holder` means (`lease_names_kb`).
pub(crate) fn locate_leased_entry<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    holder: &str,
) -> Result<(&'a KbHandle, String, String), FesError> {
    locate(
        scoped,
        index,
        kb_opt,
        raw_id,
        Capability::Claim,
        Some(holder),
    )
}

/// Whether `holder` has an active lease on `raw_id` in `found`, and none that could be on the same
/// id in the KB that cannot be read.
///
/// The lease store is outside the KBs, so it also shows leases in that KB, except a durable one
/// claimed with another cache. An expired lease there still counts: the worker may not know that
/// it ran out. A path does not count as an id, because that KB may have another entry there.
/// Neither does `<kb>:<id>` with that KB's own name, which only looks like an id of `found`.
fn lease_names_kb(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    found: &KbHandle,
    raw_id: &str,
    holder: &str,
) -> Result<bool, FesError> {
    let unreadable = scoped.unreadable_write_targets(Capability::Claim);
    let names_unreadable_kb = fes2_model::split_entry_ref(raw_id)
        .0
        .is_some_and(|kb| unreadable.contains(&kb));
    if names_unreadable_kb || is_md_path_ref(raw_id) {
        return Ok(false);
    }
    // These KBs were searched and do not have the id, so a lease left there means nothing. Names
    // are compared too, because worktrees share a root key.
    let searched: Vec<(&str, &str)> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .filter(|h| h.name() != found.name() && !unreadable.contains(&h.name()))
        .map(|h| (h.lease_key(raw_id).kb_root_key, h.name()))
        .collect();
    let found_root = found.lease_key(raw_id).kb_root_key;
    let mut held_in_found = false;
    for lease in index.leases_held_on(raw_id, holder)? {
        if lease.kb_root_key == found_root && lease.kb == found.name() {
            held_in_found = !lease.expired;
        } else if unreadable.contains(&lease.kb.as_str())
            || (!lease.expired
                && !searched.contains(&(lease.kb_root_key.as_str(), lease.kb.as_str())))
        {
            return Ok(false);
        }
    }
    Ok(held_in_found)
}

fn locate<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    cap: Capability,
    lease_holder: Option<&str>,
) -> Result<(&'a KbHandle, String, String), FesError> {
    let (prefix_kb, split_tail) = fes2_model::split_entry_ref(raw_id);
    // An explicit entry ID (ADR-0042) may itself contain `:` (e.g. `draft-conductor:foo:0`).
    // Treat `<prefix>:<tail>` as a KB-qualified handle only when `<prefix>` is a readable KB;
    // otherwise resolve `raw_id` as a bare ID first, falling back to `<prefix>` resolution on miss.
    let (effective_kb, id_or_path) = if has_readable_kb_prefix(scoped, raw_id) {
        (prefix_kb, split_tail)
    } else if kb_opt.is_some() {
        (kb_opt, raw_id)
    } else {
        (None, raw_id)
    };
    if is_md_path_ref(id_or_path) {
        if let Some(res) = try_locate_by_rel_path(scoped, index, effective_kb, id_or_path, cap)? {
            return Ok(res);
        }
    }
    if let Some(kb) = effective_kb {
        let handle = scoped.resolve_kb_for(Some(kb), Capability::Read)?;
        scoped.require_capability(handle.name(), cap)?;
        let paths = index.entry_rel_paths_for_id(handle.name(), id_or_path)?;
        return match paths.as_slice() {
            [] => {
                let err = FesError::new(
                    ErrorCode::NotFound,
                    format!("entry '{id_or_path}' not found in KB '{}'", handle.name()),
                );
                Err(with_letter_case_hint(
                    err,
                    index,
                    [handle.name()],
                    id_or_path,
                ))
            }
            [only] => Ok((handle, id_or_path.to_owned(), only.clone())),
            many => Err(ambiguous_id_error(handle.name(), id_or_path, many)),
        };
    }

    let mut matches: Vec<(&'a KbHandle, Vec<String>)> = Vec::new();
    for h in scoped.authorized_handles(Capability::Read) {
        let paths = index.entry_rel_paths_for_id(h.name(), id_or_path)?;
        if !paths.is_empty() {
            matches.push((h, paths));
        }
    }
    match matches.len() {
        0 => {
            if let Some(pkb) = prefix_kb {
                if let Err(err) = scoped.resolve_kb_for(Some(pkb), Capability::Read) {
                    if err.code == ErrorCode::KbNotFound {
                        let kbs = scoped.authorized_handles(Capability::Read);
                        return Err(with_hyphenated_id_hint(
                            err,
                            index,
                            kbs.iter().map(|h| h.name()),
                            pkb,
                            split_tail,
                        ));
                    }
                    return Err(err);
                }
            }
            let handles = scoped.authorized_handles(Capability::Read);
            let kbs = handles.iter().map(|h| h.name());
            let err = entry_not_found_in_library(scoped, id_or_path);
            Err(with_letter_case_hint(err, index, kbs, id_or_path))
        }
        1 => {
            let (h, paths) = matches.remove(0);
            scoped.require_capability(h.name(), cap)?;
            if let Err(refusal) = scoped.require_no_unreadable_rival(h.name(), id_or_path, cap) {
                let leased = match lease_holder {
                    Some(holder) => lease_names_kb(scoped, index, h, raw_id, holder)?,
                    None => false,
                };
                if !leased {
                    return Err(refusal);
                }
            }
            if paths.len() == 1 {
                Ok((h, id_or_path.to_owned(), paths[0].clone()))
            } else {
                Err(ambiguous_id_error(h.name(), id_or_path, &paths))
            }
        }
        _ => {
            let cands: Vec<String> = matches.iter().map(|(h, _)| h.name().to_owned()).collect();
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "entry '{id_or_path}' exists in multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{id_or_path}'",
                    cands.join(", ")
                ),
            )
            .with_candidate_kbs(cands))
        }
    }
}

fn try_locate_by_rel_path<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    effective_kb: Option<&str>,
    raw_rel: &str,
    cap: Capability,
) -> Result<Option<(&'a KbHandle, String, String)>, FesError> {
    let rel_path = normalize_rel_path_ref(raw_rel);
    if let Some(kb) = effective_kb {
        let handle = scoped.resolve_kb_for(Some(kb), Capability::Read)?;
        scoped.require_capability(handle.name(), cap)?;
        if let Some(entry_id) = index.entry_id_by_rel_path(handle.name(), &rel_path)? {
            return Ok(Some((handle, entry_id, rel_path)));
        }
        return Ok(None);
    }
    let mut matches: Vec<(&'a KbHandle, String)> = Vec::new();
    for h in scoped.authorized_handles(Capability::Read) {
        if let Some(entry_id) = index.entry_id_by_rel_path(h.name(), &rel_path)? {
            matches.push((h, entry_id));
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => {
            let (h, entry_id) = matches.remove(0);
            scoped.require_capability(h.name(), cap)?;
            scoped.require_no_unreadable_rival(h.name(), &rel_path, cap)?;
            Ok(Some((h, entry_id, rel_path)))
        }
        _ => {
            let cands: Vec<String> = matches.iter().map(|(h, _)| h.name().to_owned()).collect();
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "path '{rel_path}' exists in multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{rel_path}'",
                    cands.join(", ")
                ),
            )
            .with_candidate_kbs(cands))
        }
    }
}

/// Resolves an entry inside SQLite index for `--from-index`, still refusing ambiguous duplicate IDs.
pub(crate) fn locate_indexed_entry(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    cap: Capability,
) -> Result<EntryKey, FesError> {
    let (prefix_kb, split_tail) = fes2_model::split_entry_ref(raw_id);
    let prefix_is_accessible = prefix_kb.is_some_and(|pkb| {
        ensure_indexed_kb_accessible(scoped, index, pkb, Capability::Read).is_ok()
    });
    let (effective_kb, id_or_path) = if prefix_is_accessible {
        (prefix_kb, split_tail)
    } else if kb_opt.is_some() {
        (kb_opt, raw_id)
    } else {
        (None, raw_id)
    };
    if let Some(kb) = effective_kb {
        ensure_indexed_kb_accessible(scoped, index, kb, cap)?;
        return resolve_single_indexed_kb(index, kb, id_or_path);
    }

    let mut permitted_kbs: BTreeSet<String> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .map(|h| h.name().to_owned())
        .collect();
    for u in scoped.unreadable_kbs() {
        permitted_kbs.insert(u.kb);
    }
    if is_md_path_ref(id_or_path) {
        let rel_path = normalize_rel_path_ref(id_or_path);
        let mut path_matches: Vec<EntryKey> = Vec::new();
        for kb in &permitted_kbs {
            if let Some(eid) = index.entry_id_by_rel_path(kb, &rel_path)? {
                path_matches.push(EntryKey::new(kb.clone(), eid));
            }
        }
        if path_matches.len() == 1 {
            let EntryKey { kb, id: eid } = path_matches[0].clone();
            scoped.require_capability(&kb, cap)?;
            return verify_indexed_path_matches_primary(index, &kb, &eid, &rel_path);
        }
        if path_matches.len() > 1 {
            let cands: Vec<String> = path_matches
                .into_iter()
                .map(|EntryKey { kb, .. }| kb)
                .collect();
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "path '{rel_path}' exists in multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{rel_path}'",
                    cands.join(", ")
                ),
            )
            .with_candidate_kbs(cands));
        }
    }

    let mut matches: Vec<String> = Vec::new();
    for kb in &permitted_kbs {
        if index.entry_exists(kb, id_or_path)? {
            matches.push(kb.clone());
        }
    }
    match matches.len() {
        0 => {
            if let Some(pkb) = prefix_kb {
                if let Err(err) = ensure_indexed_kb_accessible(scoped, index, pkb, cap) {
                    if err.code == ErrorCode::KbNotFound {
                        return Err(with_hyphenated_id_hint(
                            err,
                            index,
                            permitted_kbs.iter().map(String::as_str),
                            pkb,
                            split_tail,
                        ));
                    }
                    return Err(err);
                }
            }
            let err = FesError::new(
                ErrorCode::NotFound,
                format!(
                    "entry '{id_or_path}' not found in SQLite index for library '{}'",
                    scoped.library_name()
                ),
            );
            let kbs = permitted_kbs.iter().map(String::as_str);
            Err(with_letter_case_hint(err, index, kbs, id_or_path))
        }
        1 => {
            let kb = matches[0].clone();
            scoped.require_capability(&kb, cap)?;
            resolve_single_indexed_kb(index, &kb, id_or_path)
        }
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "entry '{id_or_path}' exists in multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{id_or_path}'",
                matches.join(", ")
            ),
        )
        .with_candidate_kbs(matches)),
    }
}

/// Returns the index error instead of `err` when the index cannot be read, since `err` may then be
/// wrong too.
fn with_hyphenated_id_hint(
    mut err: FesError,
    index: &SqliteIndex,
    kbs: impl IntoIterator<Item = impl AsRef<str>>,
    prefix_kb: &str,
    split_tail: &str,
) -> FesError {
    let candidate = format!("{prefix_kb}-{split_tail}");
    let mut found = false;
    for kb in kbs {
        match index.entry_exists(kb.as_ref(), &candidate) {
            Ok(exists) => found |= exists,
            Err(unread) => return unread,
        }
    }
    if found {
        let mut dym = err.did_you_mean().to_vec();
        if !dym.iter().any(|d| d == &candidate) {
            dym.push(candidate.clone());
        }
        err = err
            .with_suggestion(format!("did you mean `{candidate}`?"))
            .with_did_you_mean(dym);
    }
    err
}

fn ensure_indexed_kb_accessible(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    cap: Capability,
) -> Result<(), FesError> {
    let is_readable = scoped.resolve_kb_for(Some(kb), Capability::Read).is_ok();
    let is_unreadable = scoped.find_unreadable(kb).is_some();
    if !is_readable && !is_unreadable {
        if let Err(err) = scoped.resolve_kb_for(Some(kb), Capability::Read) {
            if err.code == ErrorCode::KbNotFound {
                let mut candidates: BTreeSet<String> =
                    scoped.read_scope().kbs().into_iter().collect();
                for u in scoped.unreadable_kbs() {
                    if index.has_indexed_kb(&u.kb)? {
                        candidates.insert(u.kb);
                    }
                }
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "knowledge base '{kb}' not found in library '{}'",
                        scoped.library_name()
                    ),
                )
                .with_candidate_kbs(candidates.into_iter().collect()));
            }
            return Err(err);
        }
    }
    scoped.require_capability(kb, cap)
}

fn resolve_single_indexed_kb(
    index: &SqliteIndex,
    kb: &str,
    id_or_path: &str,
) -> Result<EntryKey, FesError> {
    if is_md_path_ref(id_or_path) {
        let rel_path = normalize_rel_path_ref(id_or_path);
        if let Some(eid) = index.entry_id_by_rel_path(kb, &rel_path)? {
            return verify_indexed_path_matches_primary(index, kb, &eid, &rel_path);
        }
    }
    let paths = index.entry_rel_paths_for_id(kb, id_or_path)?;
    match paths.as_slice() {
        [] => {
            let err = FesError::new(
                ErrorCode::NotFound,
                format!("entry '{id_or_path}' not found in SQLite index for KB '{kb}'"),
            );
            Err(with_letter_case_hint(err, index, [kb], id_or_path))
        }
        [_only] => Ok(EntryKey::new(kb, id_or_path)),
        many => Err(ambiguous_id_error(kb, id_or_path, many)),
    }
}

fn verify_indexed_path_matches_primary(
    index: &SqliteIndex,
    kb: &str,
    entry_id: &str,
    rel_path: &str,
) -> Result<EntryKey, FesError> {
    if index.entry_rel_path(kb, entry_id)?.as_deref() == Some(rel_path) {
        return Ok(EntryKey::new(kb, entry_id));
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!(
            "path '{rel_path}' is a shadowed duplicate of '{kb}:{entry_id}' and is not cached in SQLite index; read directly without --from-index"
        ),
    ))
}
