//! Sorting queue items into the lanes a type's `board:` block declares.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_model::{QueueItem, TypeSpec};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone)]
pub(crate) struct BoardLaneSpec {
    pub name: String,
    pub states: Vec<String>,
    pub include_active_leases: bool,
}

pub(crate) fn board_lanes_for(tspec: &TypeSpec) -> Option<Vec<BoardLaneSpec>> {
    let lanes = &tspec.protocols.claimable.as_ref()?.board.as_ref()?.lanes;
    let out: Vec<BoardLaneSpec> = lanes
        .iter()
        .map(|l| BoardLaneSpec {
            name: l.name.clone(),
            states: l.states.clone(),
            include_active_leases: l.include_active_leases,
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

fn resolve_board_lane(item: &QueueItem, specs: &[BoardLaneSpec]) -> Option<String> {
    if item.lease.is_some()
        || !item
            .effective_status
            .eq_ignore_ascii_case(&item.disk_status)
    {
        if let Some(lane) = specs.iter().find(|l| l.include_active_leases) {
            return Some(lane.name.clone());
        }
        if let Some(lane) = specs.iter().find(|l| {
            l.states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&item.effective_status))
        }) {
            return Some(lane.name.clone());
        }
    }
    specs
        .iter()
        .find(|l| {
            l.states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&item.disk_status))
        })
        .map(|l| l.name.clone())
}

pub(crate) fn project_board_lanes(
    scoped: &ScopedLibrary<'_>,
    handles: &[&KbHandle],
    items: Vec<QueueItem>,
    include_settled: bool,
) -> (Vec<String>, BTreeMap<String, Vec<QueueItem>>) {
    let mut specs_by_type: HashMap<(String, String), Vec<BoardLaneSpec>> = HashMap::new();
    let mut lane_order: Vec<String> = Vec::new();
    let mut lanes: BTreeMap<String, Vec<QueueItem>> = BTreeMap::new();
    let _ = scoped;

    for h in handles {
        for (tname, tspec) in &h.schema().types {
            if let Some(board_specs) = board_lanes_for(tspec) {
                for spec in &board_specs {
                    if !include_settled && super::rules::is_settled_board_lane(tspec, spec) {
                        continue;
                    }
                    if !lanes.contains_key(&spec.name) {
                        lane_order.push(spec.name.clone());
                        lanes.insert(spec.name.clone(), Vec::new());
                    }
                }
                specs_by_type.insert((h.name().to_owned(), tname.clone()), board_specs);
            }
        }
    }

    for item in items {
        if let Some(specs) = specs_by_type.get(&(item.kb.clone(), item.entry_type.clone())) {
            if let Some(lane_name) = resolve_board_lane(&item, specs) {
                lanes.entry(lane_name).or_default().push(item);
                continue;
            }
        }
        lanes
            .entry(item.effective_status.clone())
            .or_default()
            .push(item);
    }

    for lane_name in lanes.keys() {
        if !lane_order.contains(lane_name) {
            lane_order.push(lane_name.clone());
        }
    }

    (lane_order, lanes)
}
