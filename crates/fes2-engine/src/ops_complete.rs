//! Fast warm-cache completion queries (`ids`, `kbs`, `types`, `tags`, `profiles`) for CLI shells.

use crate::library::{discover_library_with_explicit_cwd, KbHandle, LibraryContext};
use crate::library_cache::sync_all_kbs;
use fes2_index::SqliteIndex;
use fes2_model::FesError;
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

/// Parameters for [`complete_candidates`].
#[derive(Debug, Clone)]
pub struct CompleteQuery<'a> {
    pub kb: Option<&'a str>,
    pub prefix: &'a str,
    pub limit: usize,
}

/// Returns up to `query.limit` completion candidates for `kind` using the warm SQLite cache
/// without running a full disk sync when the cache DB already exists.
pub fn complete_candidates(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    kind: CompleteKind,
    query: &CompleteQuery<'_>,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let mut ctx = discover_library_with_explicit_cwd(cwd, cache_dir_override, explicit_cwd)?;
    let prefix_lower = query.prefix.trim().to_ascii_lowercase();
    let limit = query.limit.max(1);

    match kind {
        CompleteKind::Kbs => Ok(complete_kbs(&ctx, &prefix_lower, limit)),
        CompleteKind::Profiles => Ok(complete_profiles(&ctx, query.kb, &prefix_lower, limit)),
        CompleteKind::Types => complete_types(&mut ctx, query.kb, &prefix_lower, limit),
        CompleteKind::Ids => complete_ids(&mut ctx, query.kb, query.prefix, limit),
        CompleteKind::Tags => complete_tags(&mut ctx, query.kb, query.prefix, limit),
    }
}

fn selected_handles<'a>(ctx: &'a LibraryContext, kb_filter: Option<&str>) -> Vec<&'a KbHandle> {
    match kb_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => ctx.resolve_kb(Some(name)).into_iter().collect(),
        None => ctx.handles().collect(),
    }
}

fn open_warm_index(ctx: &mut LibraryContext) -> Result<SqliteIndex, FesError> {
    if ctx.cache_db_path.is_file() {
        if let Ok(ro) = SqliteIndex::open_read_only(&ctx.cache_db_path) {
            return Ok(ro);
        }
    }
    let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
    sync_all_kbs(ctx, &mut index)?;
    Ok(index)
}

fn complete_kbs(ctx: &LibraryContext, prefix_lower: &str, limit: usize) -> Vec<CompleteCandidate> {
    ctx.handles()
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
    kb_filter: Option<&str>,
    prefix_lower: &str,
    limit: usize,
) -> Vec<CompleteCandidate> {
    let mut seen: BTreeMap<String, Option<String>> = BTreeMap::new();
    for handle in selected_handles(ctx, kb_filter) {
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
    kb_filter: Option<&str>,
    prefix_lower: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let mut seen: BTreeMap<String, Option<String>> = BTreeMap::new();
    let kb_names: Vec<String> = selected_handles(ctx, kb_filter)
        .into_iter()
        .map(|h| {
            for (tname, tspec) in &h.schema().types {
                if tname.to_ascii_lowercase().starts_with(prefix_lower) {
                    let desc = tspec.description.clone().filter(|d| !d.trim().is_empty());
                    seen.entry(tname.clone()).or_insert(desc);
                }
            }
            h.name().to_owned()
        })
        .collect();

    if ctx.cache_db_path.is_file() && !kb_names.is_empty() {
        if let Ok(index) = SqliteIndex::open_read_only(&ctx.cache_db_path) {
            if let Ok(disk_types) = index.complete_entry_types(&kb_names, prefix_lower, limit) {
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
    kb_filter: Option<&str>,
    prefix: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let kb_names: Vec<String> = selected_handles(ctx, kb_filter)
        .into_iter()
        .map(|h| h.name().to_owned())
        .collect();
    if kb_names.is_empty() {
        return Ok(Vec::new());
    }
    let index = open_warm_index(ctx)?;
    let rows = index.complete_entry_ids(&kb_names, prefix, limit)?;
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
    kb_filter: Option<&str>,
    prefix: &str,
    limit: usize,
) -> Result<Vec<CompleteCandidate>, FesError> {
    let kb_names: Vec<String> = selected_handles(ctx, kb_filter)
        .into_iter()
        .map(|h| h.name().to_owned())
        .collect();
    if kb_names.is_empty() {
        return Ok(Vec::new());
    }
    let index = open_warm_index(ctx)?;
    let tags = index.complete_tags(&kb_names, prefix, limit)?;
    Ok(tags
        .into_iter()
        .map(|value| CompleteCandidate {
            value,
            description: None,
        })
        .collect())
}
