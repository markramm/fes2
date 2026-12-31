//! Shell completion candidates (`ids`, `kbs`, `types`, `tags`, `profiles`), read from the index
//! database as it stands when one exists.
//!
//! Only KBs the principal may read are consulted.

use crate::authz::{Authorizer, ScopedLibrary};
use crate::library::cache::sync_specific_kbs;
use crate::library::{discover_library_with_explicit_cwd, KbHandle, LibraryContext};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, FesError, Principal};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Completion category requested by hidden `fes __complete <kind> [prefix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompleteKind {
    Ids,
    Kbs,
    Types,
    Tags,
    Profiles,
}

/// Single completion candidate with optional short human description (used by zsh/fish).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteCandidate {
    pub value: String,
    pub description: Option<String>,
}

/// Parameters for [`complete_candidates`] and [`crate::Engine::complete_candidates_as`].
#[derive(Debug, Clone)]
pub struct CompleteQuery<'a> {
    pub kb: Option<&'a str>,
    pub prefix: &'a str,
    pub limit: usize,
}

/// Returns up to `query.limit` completion candidates for `kind` using the warm SQLite cache
/// with default local principal authorization.
pub fn complete_candidates(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    kind: CompleteKind,
    query: &CompleteQuery<'_>,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let mut engine = crate::Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    if let Some(dir) = cache_dir_override {
        engine = engine.with_cache_dir(dir);
    }
    engine.complete_candidates_as(&Principal::local_default(), kind, query)
}

pub(crate) fn complete_candidates_with_authz(
    engine: &crate::Engine,
    principal: &Principal,
    kind: CompleteKind,
    query: &CompleteQuery<'_>,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let mut ctx = discover_library_with_explicit_cwd(
        &engine.cwd,
        engine.cache_dir_override.as_deref(),
        engine.explicit_cwd,
    )?;
    let prefix_lower = query.prefix.trim().to_ascii_lowercase();
    let limit = query.limit.max(1);

    let kb_names = authorized_kb_names(&ctx, principal, engine.authorizer.as_ref(), query.kb)?;
    if kb_names.is_empty() {
        return Ok(Vec::new());
    }

    match kind {
        CompleteKind::Kbs => Ok(complete_kbs(&ctx, &kb_names, &prefix_lower, limit)),
        CompleteKind::Profiles => Ok(complete_profiles(&ctx, &kb_names, &prefix_lower, limit)),
        CompleteKind::Types => complete_types(&mut ctx, &kb_names, &prefix_lower, limit),
        CompleteKind::Ids => complete_ids(&mut ctx, &kb_names, query.prefix, limit),
        CompleteKind::Tags => complete_tags(&mut ctx, &kb_names, query.prefix, limit),
    }
}

fn authorized_kb_names(
    ctx: &LibraryContext,
    principal: &Principal,
    authorizer: &dyn Authorizer,
    kb_filter: Option<&str>,
) -> Result<Vec<String>, FesError> {
    let scoped = ScopedLibrary::new(ctx, principal, authorizer);
    match kb_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => {
            let handle = scoped.resolve_kb_for(Some(name), Capability::Read)?;
            Ok(vec![handle.name().to_owned()])
        }
        None => Ok(scoped
            .authorized_handles(Capability::Read)
            .into_iter()
            .map(|h| h.name().to_owned())
            .collect()),
    }
}

fn handles_for_names<'a>(ctx: &'a LibraryContext, kb_names: &[String]) -> Vec<&'a KbHandle> {
    kb_names
        .iter()
        .filter_map(|name| ctx.resolve_kb(Some(name)).ok())
        .collect()
}

fn open_warm_index(ctx: &mut LibraryContext, kb_names: &[String]) -> Result<SqliteIndex, FesError> {
    if ctx.cache_db_path.is_file() {
        if let Ok(ro) = SqliteIndex::open_read_only(&ctx.cache_db_path) {
            return Ok(ro);
        }
    }
    let mut index = SqliteIndex::open_without_leases(&ctx.cache_db_path)?;
    sync_specific_kbs(ctx, &mut index, kb_names)?;
    Ok(index)
}

fn complete_kbs(
    ctx: &LibraryContext,
    kb_names: &[String],
    prefix_lower: &str,
    limit: usize,
) -> Vec<CompleteCandidate> {
    handles_for_names(ctx, kb_names)
        .into_iter()
        .filter(|h| h.name().to_ascii_lowercase().starts_with(prefix_lower))
        .take(limit)
        .map(|h| CompleteCandidate {
            value: h.name().to_owned(),
            description: h
                .schema()
                .description
                .clone()
                .filter(|d| !d.trim().is_empty()),
        })
        .collect()
}

fn complete_profiles(
    ctx: &LibraryContext,
    kb_names: &[String],
    prefix_lower: &str,
    limit: usize,
) -> Vec<CompleteCandidate> {
    let mut seen: BTreeMap<String, Option<String>> = BTreeMap::new();
    for handle in handles_for_names(ctx, kb_names) {
        for (name, spec) in &handle.schema().orient_profiles {
            if !name.to_ascii_lowercase().starts_with(prefix_lower) {
                continue;
            }
            let desc = spec.description.clone().filter(|d| !d.trim().is_empty());
            seen.entry(name.clone()).or_insert(desc);
        }
    }
    seen.into_iter()
        .take(limit)
        .map(|(value, description)| CompleteCandidate { value, description })
        .collect()
}

fn complete_types(
    ctx: &mut LibraryContext,
    kb_names: &[String],
    prefix_lower: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let mut seen: BTreeMap<String, Option<String>> = BTreeMap::new();
    for h in handles_for_names(ctx, kb_names) {
        for (tname, tspec) in &h.schema().types {
            if tname.to_ascii_lowercase().starts_with(prefix_lower) {
                let desc = tspec.description.clone().filter(|d| !d.trim().is_empty());
                seen.entry(tname.clone()).or_insert(desc);
            }
        }
    }

    if ctx.cache_db_path.is_file() && !kb_names.is_empty() {
        if let Ok(index) = SqliteIndex::open_read_only(&ctx.cache_db_path) {
            // The types the schemas declare are an answer without these.
            if let Ok(disk_types) = index.complete_entry_types(kb_names, prefix_lower, limit) {
                for ty in disk_types {
                    seen.entry(ty).or_insert(None);
                }
            }
        }
    }

    Ok(seen
        .into_iter()
        .take(limit)
        .map(|(value, description)| CompleteCandidate { value, description })
        .collect())
}

fn complete_ids(
    ctx: &mut LibraryContext,
    kb_names: &[String],
    prefix: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    if kb_names.is_empty() {
        return Ok(Vec::new());
    }
    let index = open_warm_index(ctx, kb_names)?;
    let rows = index.complete_entry_ids(kb_names, prefix, limit)?;
    let qualify_all = prefix.trim().contains(':');
    let mut id_counts: HashMap<&str, usize> = HashMap::new();
    for (_, id, _) in &rows {
        *id_counts.entry(id.as_str()).or_insert(0) += 1;
    }

    Ok(rows
        .iter()
        .map(|(kb, id, title)| {
            let needs_qualify = qualify_all || id_counts.get(id.as_str()).copied().unwrap_or(0) > 1;
            let value = if needs_qualify {
                format!("{kb}:{id}")
            } else {
                id.clone()
            };
            let description = (!title.trim().is_empty()).then(|| title.clone());
            CompleteCandidate { value, description }
        })
        .collect())
}

fn complete_tags(
    ctx: &mut LibraryContext,
    kb_names: &[String],
    prefix: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    if kb_names.is_empty() {
        return Ok(Vec::new());
    }
    let index = open_warm_index(ctx, kb_names)?;
    let tags = index.complete_tags(kb_names, prefix, limit)?;
    Ok(tags
        .into_iter()
        .map(|value| CompleteCandidate {
            value,
            description: None,
        })
        .collect())
}
