//! Expands the type names in a query's `-t` and `exclude_types` filters through declared aliases,
//! and rejects a `-t` type that no searched KB knows. See ADR-0055 §5.3.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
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
