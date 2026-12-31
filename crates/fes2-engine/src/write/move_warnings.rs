//! What `fes move` leaves broken and only reports: frontmatter references, the meta ledger under
//! the old id, and embedded assets that were found beside the moved note.

use crate::library::KbHandle;
use crate::write::move_links::{resolves_to_moved_file, MoveTargetCtx};
use crate::write::paths::{keep_records_hint, read_meta_file_bytes_safe};
use crate::ScopedLibrary;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryId, FesError};
use fes2_patch::{link_target_names_entry, parse_entry_lenient};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

/// Whether `rel`, a path relative to the KB root, exists.
pub(crate) fn kb_file_exists(handle: &KbHandle, rel: &str) -> bool {
    let path = Path::new(rel);
    path.components().all(|c| matches!(c, Component::Normal(_)))
        && handle.root_dir().join(path).exists()
}

pub(crate) fn move_warnings(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    target: &MoveTargetCtx<'_>,
    new_id: &str,
) -> Result<Vec<String>, FesError> {
    let mut out = Vec::new();
    out.extend(broken_frontmatter_refs(scoped, index, target, new_id)?);
    out.extend(stranded_meta_ledger(index, target, new_id)?);
    out.extend(assets_left_behind(target));
    Ok(out)
}

fn broken_frontmatter_refs(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    target: &MoveTargetCtx<'_>,
    new_id: &str,
) -> Result<Option<String>, FesError> {
    let kb_name = target.handle.name();
    let readable: BTreeSet<&str> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .map(KbHandle::name)
        .collect();
    let mut broken: BTreeMap<String, bool> = BTreeMap::new();
    let mut found = BTreeSet::new();
    for r in index.list_frontmatter_refs(kb_name)? {
        if !readable.contains(r.kb.as_str()) {
            continue;
        }
        let breaks = match broken.get(&r.target) {
            Some(known) => *known,
            None => {
                let breaks = link_target_names_entry(&r.target, target.old_id, target.old_rel)
                    && !link_target_names_entry(&r.target, new_id, target.new_rel)
                    && resolves_to_moved_file(index, target, &r.target)?;
                broken.insert(r.target, breaks);
                breaks
            }
        };
        if !breaks {
            continue;
        }
        let path = if r.kb == kb_name && r.id == target.old_id {
            target.new_rel.to_owned()
        } else {
            index.entry_rel_path(&r.kb, &r.id)?.unwrap_or(r.id)
        };
        found.insert(format!("{}:{path} ({})", r.kb, r.relation));
    }
    if found.is_empty() {
        return Ok(None);
    }
    let places: Vec<String> = found.into_iter().collect();
    Ok(Some(format!(
        "{} frontmatter reference(s) to '{}' will no longer resolve and are not rewritten; point them at '{new_id}': {}",
        places.len(),
        target.old_id,
        places.join(", ")
    )))
}

/// The ledger stays under the old id, so the moved entry no longer has its records.
fn stranded_meta_ledger(
    index: &SqliteIndex,
    target: &MoveTargetCtx<'_>,
    new_id: &str,
) -> Result<Option<String>, FesError> {
    let id_owner = index.entry_rel_path(target.handle.name(), target.old_id)?;
    if new_id == target.old_id || id_owner.as_deref() != Some(target.old_rel) {
        return Ok(None);
    }
    let Ok(old) = EntryId::parse_lenient(target.old_id) else {
        return Ok(None);
    };
    if matches!(read_meta_file_bytes_safe(target.handle, &old), Ok(None)) {
        return Ok(None);
    }
    Ok(Some(format!(
        "the meta records of '{}' stay in '.kb/meta/{}' and do not follow the entry to its new id '{new_id}'. {}",
        target.old_id,
        old.encoded_meta_filename(),
        keep_records_hint(target.old_id, new_id)
    )))
}

/// `![[pic.png]]` is looked up from the KB root, then beside the note, and cannot hold `..`.
fn assets_left_behind(target: &MoveTargetCtx<'_>) -> Vec<String> {
    let folder = |rel: &str| {
        rel.rsplit_once('/')
            .map_or(String::new(), |(d, _)| format!("{d}/"))
    };
    let (old_dir, new_dir) = (folder(target.old_rel), folder(target.new_rel));
    if old_dir == new_dir {
        return Vec::new();
    }
    let Ok(parsed) = parse_entry_lenient(target.source_raw, target.old_id) else {
        return Vec::new();
    };
    let exists = |rel: &str| kb_file_exists(target.handle, rel);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for embed in &parsed.asset_embeds {
        let asset = embed.raw_path.strip_prefix("./").unwrap_or(&embed.raw_path);
        let beside_note = format!("{old_dir}{asset}");
        if seen.insert(asset) && !exists(asset) && exists(&beside_note) {
            out.push(format!(
                "embedded asset '{asset}' on line {} is in the folder the note leaves; embed it as '{beside_note}'",
                embed.line
            ));
        }
    }
    out
}
