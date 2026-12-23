//! Entry resolution, Option-A duplicate-ID ambiguity detection, path disambiguation,
//! and query type-alias expansion + unknown-type rejection (ADR-0055 §4.5, §5.3).

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_read_not_found::{entry_not_found_in_library, with_letter_case_hint};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, ErrorCode, FesError, QueryRequest};
use std::collections::BTreeSet;

fn resolve_type_validation_handles<'a>(
    scoped: &ScopedLibrary<'a>,
    req: &QueryRequest,
) -> Result<Vec<&'a KbHandle>, FesError> {
    let pre_exclusion: Vec<&KbHandle> = if req.kbs.is_empty() {
        scoped.authorized_handles(Capability::Read)
    } else {
        let mut out = Vec::with_capacity(req.kbs.len());
        for kb in &req.kbs {
            out.push(scoped.resolve_kb_for(Some(kb), Capability::Read)?);
        }
        out
    };
    let excluded: BTreeSet<&str> = req
        .exclude_kbs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let effective: Vec<&KbHandle> = pre_exclusion
        .iter()
        .copied()
        .filter(|h| !excluded.contains(h.name()))
        .collect();
    if effective.is_empty() {
        Ok(pre_exclusion)
    } else {
        Ok(effective)
    }
}

/// Expanded `exclude_types` spellings plus any caller-requested excluded types that matched
/// neither any searched KB's schema/aliases nor any indexed entry on disk.
pub(crate) struct ResolvedExcludeTypes {
    pub expanded: Vec<String>,
    pub dropped_notes: Vec<String>,
}

/// Expands `req.exclude_types` via `TypeSpec.aliases` across searched KBs without failing on
/// unknown types; unknown excluded types are surfaced in `dropped_notes` for `filters_dropped`.
pub(crate) fn resolve_query_exclude_types(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueryRequest,
) -> Result<ResolvedExcludeTypes, FesError> {
    let mut requested = Vec::new();
    for raw in &req.exclude_types {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !requested.contains(&trimmed) {
            requested.push(trimmed);
        }
    }
    if requested.is_empty() {
        return Ok(ResolvedExcludeTypes {
            expanded: Vec::new(),
            dropped_notes: Vec::new(),
        });
    }
    let handles = resolve_type_validation_handles(scoped, req)?;
    let searched_kbs: Vec<String> = handles.iter().map(|h| h.name().to_owned()).collect();
    let mut expanded = Vec::new();
    let mut dropped_notes = Vec::new();
    for ex_ty in requested {
        let mut matched_schema = false;
        for h in &handles {
            let spellings = h.schema().type_and_aliases(ex_ty);
            if !spellings.is_empty() {
                matched_schema = true;
                for sp in spellings {
                    if !expanded.iter().any(|existing: &String| existing == sp) {
                        expanded.push(sp.to_owned());
                    }
                }
            }
        }
        if matched_schema {
            continue;
        }
        if !searched_kbs.is_empty() && index.has_entries_with_type(&searched_kbs, ex_ty)? {
            if !expanded.iter().any(|existing| existing == ex_ty) {
                expanded.push(ex_ty.to_owned());
            }
            continue;
        }
        dropped_notes.push(format!("exclude_type={ex_ty} (unknown type)"));
    }
    Ok(ResolvedExcludeTypes {
        expanded,
        dropped_notes,
    })
}

/// Resolves and validates `-t` / `entry_types` filters against declared types, declared aliases,
/// and (for Format-1 / schema-less KBs) entry types present on disk.
///
/// Returns `Ok(None)` when no type filter was requested, or `Ok(Some(expanded))` containing every
/// canonical + aliased spelling that should match in SQL. Fails with `ErrorCode::InvalidArgument`
/// if any requested type matches neither any searched KB's schema/aliases nor any indexed entry.
pub(crate) fn resolve_and_validate_query_types(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueryRequest,
) -> Result<Option<Vec<String>>, FesError> {
    let mut requested = Vec::new();
    if let Some(t) = req
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        requested.push(t);
    }
    for t in &req.entry_types {
        let trimmed = t.trim();
        if !trimmed.is_empty() && !requested.contains(&trimmed) {
            requested.push(trimmed);
        }
    }
    if requested.is_empty() {
        return Ok(None);
    }

    let handles = resolve_type_validation_handles(scoped, req)?;
    let searched_kbs: Vec<String> = handles.iter().map(|h| h.name().to_owned()).collect();
    if searched_kbs.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "unknown entry type '{}' in library '{}' (no readable KBs)",
                requested[0],
                scoped.library_name()
            ),
        ));
    }

    let mut expanded = Vec::new();
    for req_ty in requested {
        let mut matched_schema = false;
        for h in &handles {
            let spellings = h.schema().type_and_aliases(req_ty);
            if !spellings.is_empty() {
                matched_schema = true;
                for sp in spellings {
                    if !expanded.iter().any(|existing: &String| existing == sp) {
                        expanded.push(sp.to_owned());
                    }
                }
            }
        }
        if matched_schema {
            continue;
        }
        if index.has_entries_with_type(&searched_kbs, req_ty)? {
            if !expanded.iter().any(|existing| existing == req_ty) {
                expanded.push(req_ty.to_owned());
            }
            continue;
        }
        return Err(unknown_query_type_error(
            scoped,
            index,
            &handles,
            &searched_kbs,
            req_ty,
        )?);
    }
    Ok(Some(expanded))
}

fn unknown_query_type_error(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    handles: &[&KbHandle],
    searched_kbs: &[String],
    unknown: &str,
) -> Result<FesError, FesError> {
    let mut known = BTreeSet::new();
    for h in handles {
        for (tname, tspec) in &h.schema().types {
            known.insert(tname.clone());
            for alias in &tspec.aliases {
                known.insert(alias.clone());
            }
        }
    }
    for on_disk in index.distinct_entry_types(searched_kbs)? {
        known.insert(on_disk);
    }
    let ranked = rank_type_suggestions(unknown, &known);
    let scope_label = if searched_kbs.len() == 1 {
        format!("KB '{}'", searched_kbs[0])
    } else {
        format!("library '{}'", scoped.library_name())
    };
    let mut err = FesError::new(
        ErrorCode::InvalidArgument,
        format!("unknown entry type '{unknown}' in {scope_label}"),
    );
    if !ranked.is_empty() {
        err = err
            .with_did_you_mean(ranked.clone())
            .with_suggestion(format!("Known types: {}", ranked.join(", ")));
    }
    Ok(err)
}

fn rank_type_suggestions(query: &str, known: &BTreeSet<String>) -> Vec<String> {
    let q_norm = query.to_ascii_lowercase().replace(['_', ' '], "-");
    let mut scored: Vec<(usize, String)> = known
        .iter()
        .map(|cand| {
            let c_norm = cand.to_ascii_lowercase().replace(['_', ' '], "-");
            let score = if c_norm == q_norm {
                0
            } else if c_norm.contains(&q_norm) || q_norm.contains(&c_norm) {
                1
            } else {
                2 + edit_distance(&q_norm, &c_norm)
            };
            (score, cand.clone())
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, s)| s).collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut cur = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b_chars.len()]
}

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

/// Resolves `id`, `<kb>:<id>`, `<rel_path>.md`, or `<kb>:<rel_path>.md` inside authorized scope.
/// Refuses duplicated IDs inside a KB with `ErrorCode::Ambiguous` listing all candidate paths.
pub(crate) fn locate_entry<'a>(
    scoped: &ScopedLibrary<'a>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    cap: Capability,
) -> Result<(&'a KbHandle, String, String), FesError> {
    let (prefix_kb, split_tail) = fes2_model::split_entry_ref(raw_id);
    // An explicit ADR-0042 entry ID may itself contain `:` (e.g. `draft-conductor:foo:0`).
    // Treat `<prefix>:<tail>` as a KB-qualified handle only when `<prefix>` is a readable KB;
    // otherwise resolve `raw_id` as a bare ID first, falling back to `<prefix>` resolution on miss.
    let prefix_is_readable_kb =
        prefix_kb.is_some_and(|pkb| scoped.resolve_kb_for(Some(pkb), Capability::Read).is_ok());
    let (effective_kb, id_or_path) = if prefix_is_readable_kb {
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
        if let Some(entry_id) = index.entry_id_by_rel_path(handle.name(), &rel_path) {
            return Ok(Some((handle, entry_id, rel_path)));
        }
        return Ok(None);
    }
    let mut matches: Vec<(&'a KbHandle, String)> = Vec::new();
    for h in scoped.authorized_handles(Capability::Read) {
        if let Some(entry_id) = index.entry_id_by_rel_path(h.name(), &rel_path) {
            matches.push((h, entry_id));
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => {
            let (h, entry_id) = matches.remove(0);
            scoped.require_capability(h.name(), cap)?;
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
) -> Result<(String, String), FesError> {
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
        let path_matches: Vec<(String, String)> = permitted_kbs
            .iter()
            .filter_map(|kb| {
                index
                    .entry_id_by_rel_path(kb, &rel_path)
                    .map(|eid| (kb.clone(), eid))
            })
            .collect();
        if path_matches.len() == 1 {
            let (kb, eid) = path_matches[0].clone();
            scoped.require_capability(&kb, cap)?;
            return verify_indexed_path_matches_primary(index, &kb, &eid, &rel_path);
        }
        if path_matches.len() > 1 {
            let cands: Vec<String> = path_matches.into_iter().map(|(kb, _)| kb).collect();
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

    let matches: Vec<String> = permitted_kbs
        .iter()
        .filter(|kb| index.entry_exists(kb, id_or_path))
        .cloned()
        .collect();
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

fn with_hyphenated_id_hint(
    mut err: FesError,
    index: &SqliteIndex,
    kbs: impl IntoIterator<Item = impl AsRef<str>>,
    prefix_kb: &str,
    split_tail: &str,
) -> FesError {
    let candidate = format!("{prefix_kb}-{split_tail}");
    let found = kbs
        .into_iter()
        .any(|kb| index.entry_exists(kb.as_ref(), &candidate));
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
                    if index.has_indexed_kb(&u.kb) {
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
) -> Result<(String, String), FesError> {
    if is_md_path_ref(id_or_path) {
        let rel_path = normalize_rel_path_ref(id_or_path);
        if let Some(eid) = index.entry_id_by_rel_path(kb, &rel_path) {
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
        [_only] => Ok((kb.to_owned(), id_or_path.to_owned())),
        many => Err(ambiguous_id_error(kb, id_or_path, many)),
    }
}

fn verify_indexed_path_matches_primary(
    index: &SqliteIndex,
    kb: &str,
    entry_id: &str,
    rel_path: &str,
) -> Result<(String, String), FesError> {
    if index.entry_rel_path(kb, entry_id).as_deref() == Some(rel_path) {
        return Ok((kb.to_owned(), entry_id.to_owned()));
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!(
            "path '{rel_path}' is a shadowed duplicate of '{kb}:{entry_id}' and is not cached in SQLite index; read directly without --from-index"
        ),
    ))
}
