//! Follows `relation->relation` path expressions from a focal entry within a read scope.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryKey, FesError, ReadScope};
use std::collections::BTreeSet;

pub(crate) fn follow_relation_paths(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    start_handle: &KbHandle,
    start_id: &str,
    paths: &[String],
) -> Result<Vec<EntryKey>, FesError> {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let start = EntryKey::new(start_handle.name(), start_id);
    for path_expr in paths {
        let hops: Vec<&str> = path_expr.split("->").map(str::trim).collect();
        let mut frontier = vec![start.clone()];
        for hop in hops {
            let mut next_frontier = BTreeSet::new();
            for cur in &frontier {
                let schema = scoped
                    .resolve_kb_for(Some(&cur.kb), Capability::Read)
                    .map_or_else(|_| start_handle.schema(), KbHandle::schema);
                next_frontier.extend(
                    index.step_relation_hop_in_scope(&cur.kb, schema, &cur.id, hop, scope)?,
                );
            }
            frontier = next_frontier.into_iter().collect();
        }
        for key in frontier {
            if key != start && seen.insert(key.clone()) {
                ordered.push(key);
            }
        }
    }
    Ok(ordered)
}
