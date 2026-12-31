//! Checks the edges in the index against the topology each relation declares: a `tree` relation
//! gives an entry at most one parent and has no cycles, and a `dag` relation has no cycles.

use crate::library::KbHandle;
use fes2_index::{
    find_edge_cycles, find_relation_cycles, list_relation_edges_in_scope, ScopedEdge, SqliteIndex,
};
use fes2_model::{
    EntryKey, FesError, LintFinding, LintSeverity, ReadScope, RelationTopology, TreeParent,
};
use std::collections::{BTreeMap, BTreeSet};

/// Validates declared relation topology invariants (`tree`, `dag`, `network`, `symmetric`)
/// against `idx_edge` (leaving out links written in entry bodies) inside `ReadScope`.
pub(crate) fn lint_kb_topology(
    handle: &KbHandle,
    index: &SqliteIndex,
    scope: &ReadScope,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let kb = handle.name();
    for (rel_name, rel_spec) in &handle.schema().relations {
        match rel_spec.effective_topology(rel_name) {
            RelationTopology::Tree => {
                let parent_dir = rel_spec.parent.unwrap_or(TreeParent::Dst);
                let edges = list_relation_edges_in_scope(index, scope, rel_name)?;
                check_tree_degree(kb, rel_name, parent_dir, &edges, index, findings)?;
                let cycles = find_edge_cycles(&edges);
                emit_cycle_findings(kb, rel_name, "tree", &cycles, index, findings)?;
            }
            RelationTopology::Dag => {
                let cycles = find_relation_cycles(index, scope, rel_name)?;
                emit_cycle_findings(kb, rel_name, "dag", &cycles, index, findings)?;
            }
            RelationTopology::Network | RelationTopology::Symmetric => {}
        }
    }
    Ok(())
}

fn check_tree_degree(
    kb: &str,
    rel_name: &str,
    parent_dir: TreeParent,
    edges: &[ScopedEdge],
    index: &SqliteIndex,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    match parent_dir {
        TreeParent::Dst => {
            let mut by_child: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
            for e in edges {
                if e.src_kb == kb {
                    by_child
                        .entry(&e.src_id)
                        .or_default()
                        .insert(format!("{}:{}", e.dst_kb, e.dst_id));
                }
            }
            for (child_id, parents) in by_child {
                if parents.len() > 1 {
                    let list: Vec<String> = parents.into_iter().collect();
                    let rel_path = index.entry_rel_path(kb, child_id)?.unwrap_or_default();
                    findings.push(LintFinding::new(
                        kb,
                        Some(child_id.to_owned()),
                        rel_path,
                        LintSeverity::Error,
                        "relation_topology",
                        format!(
                            "tree relation '{rel_name}' (parent: dst) allows at most 1 parent, found {}: {}",
                            list.len(),
                            list.join(", ")
                        ),
                    ));
                }
            }
        }
        TreeParent::Src => {
            let mut by_child: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
            for e in edges {
                if e.dst_kb == kb {
                    by_child
                        .entry(&e.dst_id)
                        .or_default()
                        .insert(format!("{}:{}", e.src_kb, e.src_id));
                }
            }
            for (child_id, parents) in by_child {
                if parents.len() > 1 {
                    let list: Vec<String> = parents.into_iter().collect();
                    let rel_path = index.entry_rel_path(kb, child_id)?.unwrap_or_default();
                    findings.push(LintFinding::new(
                        kb,
                        Some(child_id.to_owned()),
                        rel_path,
                        LintSeverity::Error,
                        "relation_topology",
                        format!(
                            "tree relation '{rel_name}' (parent: src) allows at most 1 parent, found {}: {}",
                            list.len(),
                            list.join(", ")
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn emit_cycle_findings(
    kb: &str,
    rel_name: &str,
    topo_label: &str,
    cycles: &[Vec<EntryKey>],
    index: &SqliteIndex,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for scc in cycles {
        let members: Vec<String> = scc
            .iter()
            .map(|EntryKey { kb: k, id }| format!("{k}:{id}"))
            .collect();
        let cycle_desc = members.join(", ");
        for EntryKey {
            kb: node_kb,
            id: node_id,
        } in scc
        {
            if node_kb != kb {
                continue;
            }
            let rel_path = index.entry_rel_path(kb, node_id)?.unwrap_or_default();
            findings.push(LintFinding::new(
                kb,
                Some(node_id.clone()),
                rel_path,
                LintSeverity::Error,
                "relation_topology",
                format!(
                    "{topo_label} relation '{rel_name}' contains cycle involving [{cycle_desc}]"
                ),
            ));
        }
    }
    Ok(())
}
