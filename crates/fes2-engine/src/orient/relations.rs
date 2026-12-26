//! Follows `relation->relation` path expressions from a focal entry within a read scope.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, ReadScope};
use std::collections::BTreeSet;

pub(crate) fn follow_relation_paths(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    start_handle: &KbHandle,
    start_id: &str,
    paths: &[String],
) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let start_pair = (start_handle.name().to_owned(), start_id.to_owned());
    for path_expr in paths {
        let hops: Vec<&str> = path_expr.split("->").map(str::trim).collect();
        let mut frontier = vec![start_pair.clone()];
        for hop in hops {
            let mut next_frontier = BTreeSet::new();
            for (cur_kb, cur_id) in &frontier {
                let schema = scoped
                    .resolve_kb_for(Some(cur_kb), Capability::Read)
                    .map_or_else(|_| start_handle.schema(), KbHandle::schema);
                for (nxt_kb, nxt_id) in
                    index.step_relation_hop_in_scope(cur_kb, schema, cur_id, hop, scope)
                {
                    next_frontier.insert((nxt_kb, nxt_id));
                }
            }
            frontier = next_frontier.into_iter().collect();
        }
        for pair in frontier {
            if pair != start_pair && seen.insert(pair.clone()) {
                ordered.push(pair);
            }
        }
    }
    ordered
}
