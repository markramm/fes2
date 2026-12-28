//! Epistemic state for a whole page of query hits, from a few batched queries instead of one graph
//! walk per hit.
//!
//! Each result must equal what `compute_epistemic_summary` returns for that entry: the same read
//! scope rules, and the same spread of a failed premise along `depends_on`.

use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EntryKey, EpistemicState, FesError, ReadScope};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

const PAIR_BATCH_SIZE: usize = 150;

#[derive(Debug, Clone, Default)]
struct BatchNodeSignals {
    direct_status: Option<String>,
    verified_anchors: i64,
    stale_anchors: i64,
    corroborating_sweeps: i64,
    open_challenges: i64,
    has_scoped_supports: bool,
    has_scoped_contradicts: bool,
    has_unscoped_contradicts: bool,
}

type DepEdgeMap = HashMap<EntryKey, Vec<(String, String, Option<String>)>>;
type NodeSignalMap = HashMap<EntryKey, Option<BatchNodeSignals>>;

fn is_refuted_status(status: Option<&str>) -> bool {
    status.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "refuted" | "retracted" | "rejected"
        )
    })
}

impl BatchNodeSignals {
    fn is_refuted(&self) -> bool {
        is_refuted_status(self.direct_status.as_deref())
    }

    fn has_local_failure(&self, in_scope_kb: bool) -> bool {
        let contradicted = if in_scope_kb {
            self.has_scoped_contradicts
        } else {
            self.has_unscoped_contradicts
        };
        self.is_refuted() || contradicted || self.open_challenges > 0 || self.stale_anchors > 0
    }
}

/// Resolves `EpistemicState` for a batch of `(kb, id)` page hits in batched SQL waves rather than
/// N+1 per-hit queries, matching `compute_epistemic_summary` (`ReadScope` redaction + `depends_on`
/// propagation) identically.
pub(crate) fn batch_resolve_epistemic_states(
    index: &SqliteIndex,
    keys: &[EntryKey],
    scope: &ReadScope,
) -> Result<BTreeMap<EntryKey, EpistemicState>, FesError> {
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut unique_roots = Vec::with_capacity(keys.len());
    let mut seen_roots = HashSet::with_capacity(keys.len());
    for pair in keys {
        if seen_roots.insert(pair.clone()) {
            unique_roots.push(pair.clone());
        }
    }

    let mut nodes: NodeSignalMap = HashMap::with_capacity(unique_roots.len() * 2);
    load_batch_node_signals(index, &unique_roots, scope, &mut nodes)?;

    let mut frontier: Vec<EntryKey> = unique_roots
        .iter()
        .filter(|pair| {
            nodes
                .get(*pair)
                .and_then(Option::as_ref)
                .is_some_and(|sig| {
                    !sig.is_refuted()
                        && !sig.has_scoped_contradicts
                        && sig.open_challenges <= 0
                        && sig.stale_anchors <= 0
                })
        })
        .cloned()
        .collect();

    let mut dep_edges: DepEdgeMap = HashMap::new();
    let mut expanded: HashSet<EntryKey> = frontier.iter().cloned().collect();
    while !frontier.is_empty() {
        let unseen_targets = load_batch_outgoing_deps(index, &frontier, &nodes, &mut dep_edges)?;
        if unseen_targets.is_empty() {
            break;
        }
        load_batch_node_signals(index, &unseen_targets, scope, &mut nodes)?;
        let mut next_frontier = Vec::new();
        for target in unseen_targets {
            let should_expand = nodes
                .get(&target)
                .and_then(Option::as_ref)
                .is_some_and(|sig| !sig.has_local_failure(scope.contains(&target.kb)));
            if should_expand && expanded.insert(target.clone()) {
                next_frontier.push(target);
            }
        }
        frontier = next_frontier;
    }

    let mut out = BTreeMap::new();
    for root in unique_roots {
        let sig = nodes
            .get(&root)
            .and_then(Option::as_ref)
            .cloned()
            .unwrap_or_default();
        let state = evaluate_root_state(&root, &sig, scope, &nodes, &dep_edges);
        out.insert(root, state);
    }
    Ok(out)
}

fn evaluate_root_state(
    root: &EntryKey,
    sig: &BatchNodeSignals,
    scope: &ReadScope,
    nodes: &NodeSignalMap,
    dep_edges: &DepEdgeMap,
) -> EpistemicState {
    if sig.is_refuted() {
        EpistemicState::Refuted
    } else if sig.has_scoped_contradicts || sig.open_challenges > 0 {
        EpistemicState::Contested
    } else if sig.stale_anchors > 0 {
        EpistemicState::Stale
    } else if root_has_compromised_premise(root, scope, nodes, dep_edges) {
        EpistemicState::Compromised
    } else if sig.verified_anchors > 0 {
        EpistemicState::Verified
    } else if sig.has_scoped_supports || sig.corroborating_sweeps > 0 {
        EpistemicState::Supported
    } else {
        EpistemicState::Unverified
    }
}

fn root_has_compromised_premise(
    root: &EntryKey,
    scope: &ReadScope,
    nodes: &NodeSignalMap,
    dep_edges: &DepEdgeMap,
) -> bool {
    let Some(first_edges) = dep_edges.get(root).filter(|v| !v.is_empty()) else {
        return false;
    };
    let mut visited_visible: BTreeSet<EntryKey> = BTreeSet::new();
    let mut visited_restricted: BTreeSet<EntryKey> = BTreeSet::new();
    visited_visible.insert(root.clone());
    let mut queue: VecDeque<(String, String, bool)> = VecDeque::new();

    for (dep_kb, dep_id, via_kb) in first_edges {
        let is_restricted =
            !scope.contains(dep_kb) || via_kb.as_deref().is_some_and(|v| !scope.contains(v));
        let key = EntryKey::new(dep_kb.clone(), dep_id.clone());
        let inserted = if is_restricted {
            !visited_visible.contains(&key) && visited_restricted.insert(key)
        } else {
            visited_visible.insert(key)
        };
        if inserted {
            queue.push_back((dep_kb.clone(), dep_id.clone(), is_restricted));
        }
    }

    while let Some((dep_kb, dep_id, is_restricted)) = queue.pop_front() {
        let key = EntryKey::new(dep_kb.clone(), dep_id.clone());
        let Some(Some(sig)) = nodes.get(&key) else {
            if !is_restricted {
                return true;
            }
            continue;
        };
        if sig.has_local_failure(scope.contains(&dep_kb)) {
            return true;
        }
        if let Some(next_edges) = dep_edges.get(&key) {
            for (next_kb, next_id, next_via) in next_edges {
                let next_restricted = is_restricted
                    || !scope.contains(next_kb)
                    || next_via.as_deref().is_some_and(|v| !scope.contains(v));
                let next_key = EntryKey::new(next_kb.clone(), next_id.clone());
                let should_enqueue = if next_restricted {
                    !visited_visible.contains(&next_key) && visited_restricted.insert(next_key)
                } else {
                    visited_visible.insert(next_key)
                };
                if should_enqueue {
                    queue.push_back((next_kb.clone(), next_id.clone(), next_restricted));
                }
            }
        }
    }
    false
}

fn load_batch_node_signals(
    index: &SqliteIndex,
    pairs: &[EntryKey],
    scope: &ReadScope,
    nodes: &mut NodeSignalMap,
) -> Result<(), FesError> {
    let conn = index.connection();
    for pair in pairs {
        nodes.entry(pair.clone()).or_insert(None);
    }
    for chunk in pairs.chunks(PAIR_BATCH_SIZE) {
        let (entry_pred, entry_args) = build_pair_or_sql("kb", "id", chunk);
        let entry_sql = format!(
            "SELECT kb, id, direct_status, verified_anchors, stale_anchors, corroborating_sweeps, open_challenges
             FROM idx_entry WHERE {entry_pred}"
        );
        let mut stmt = conn.prepare(&entry_sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(entry_args), |r| {
                Ok((
                    EntryKey::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    BatchNodeSignals {
                        direct_status: r.get(2)?,
                        verified_anchors: r.get(3)?,
                        stale_anchors: r.get(4)?,
                        corroborating_sweeps: r.get(5)?,
                        open_challenges: r.get(6)?,
                        has_scoped_supports: false,
                        has_scoped_contradicts: false,
                        has_unscoped_contradicts: false,
                    },
                ))
            })
            .map_err(sql_err)?;
        for item in rows {
            let (key, sig) = item.map_err(sql_err)?;
            nodes.insert(key, Some(sig));
        }

        let (edge_pred, edge_args) = build_pair_or_sql("e.dst_kb", "e.dst_id", chunk);
        let edge_sql = format!(
            "SELECT e.dst_kb, e.dst_id, e.src_kb, e.via_kb, e.epistemic_role, src.direct_status, via.direct_status
             FROM idx_edge e
             LEFT JOIN idx_entry src ON src.kb = e.src_kb AND src.id = e.src_id
             LEFT JOIN idx_entry via ON e.via_kb IS NOT NULL AND via.kb = e.via_kb AND via.id = e.via_id
             WHERE e.epistemic_role IN ('supports', 'contradicts') AND ({edge_pred})"
        );
        let mut estmt = conn.prepare(&edge_sql).map_err(sql_err)?;
        let erows = estmt
            .query_map(params_from_iter(edge_args), |r| {
                Ok((
                    EntryKey::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(sql_err)?;
        for item in erows {
            let (dst_key, src_kb, via_kb, role, src_st, via_st) = item.map_err(sql_err)?;
            if is_refuted_status(src_st.as_deref()) || is_refuted_status(via_st.as_deref()) {
                continue;
            }
            let Some(Some(sig)) = nodes.get_mut(&dst_key) else {
                continue;
            };
            let in_scope =
                scope.contains(&src_kb) && via_kb.as_deref().is_none_or(|v| scope.contains(v));
            if role == "contradicts" {
                sig.has_unscoped_contradicts = true;
                if in_scope {
                    sig.has_scoped_contradicts = true;
                }
            } else if role == "supports" && in_scope {
                sig.has_scoped_supports = true;
            }
        }
    }
    Ok(())
}

fn load_batch_outgoing_deps(
    index: &SqliteIndex,
    frontier: &[EntryKey],
    known_nodes: &NodeSignalMap,
    dep_edges: &mut DepEdgeMap,
) -> Result<Vec<EntryKey>, FesError> {
    let conn = index.connection();
    let mut unseen = Vec::new();
    let mut unseen_set = HashSet::new();
    for chunk in frontier.chunks(PAIR_BATCH_SIZE) {
        let (pred, args) = build_pair_or_sql("e.src_kb", "e.src_id", chunk);
        let sql = format!(
            "SELECT e.src_kb, e.src_id, e.dst_kb, e.dst_id, e.via_kb, via.direct_status
             FROM idx_edge e
             LEFT JOIN idx_entry via ON e.via_kb IS NOT NULL AND via.kb = e.via_kb AND via.id = e.via_id
             WHERE e.epistemic_role = 'depends_on' AND ({pred})
             ORDER BY e.src_kb, e.src_id, e.dst_kb, e.dst_id"
        );
        let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok((
                    EntryKey::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(sql_err)?;
        for item in rows {
            let (src_key, dst_kb, dst_id, via_kb, via_st) = item.map_err(sql_err)?;
            if is_refuted_status(via_st.as_deref()) {
                continue;
            }
            let dst_key = EntryKey::new(dst_kb.clone(), dst_id.clone());
            if !known_nodes.contains_key(&dst_key) && unseen_set.insert(dst_key.clone()) {
                unseen.push(dst_key);
            }
            dep_edges
                .entry(src_key)
                .or_default()
                .push((dst_kb, dst_id, via_kb));
        }
    }
    Ok(unseen)
}

fn build_pair_or_sql(kb_col: &str, id_col: &str, pairs: &[EntryKey]) -> (String, Vec<SqlValue>) {
    let mut parts = Vec::with_capacity(pairs.len());
    let mut args = Vec::with_capacity(pairs.len() * 2);
    for key in pairs {
        parts.push(format!("({kb_col} = ? AND {id_col} = ?)"));
        args.push(SqlValue::Text(key.kb.clone()));
        args.push(SqlValue::Text(key.id.clone()));
    }
    (parts.join(" OR "), args)
}
