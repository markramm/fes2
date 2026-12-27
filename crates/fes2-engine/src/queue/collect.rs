//! Reads every claimable item in scope into one [`CollectedQueue`], and orders items for dispatch.

use crate::authz::ScopedLibrary;
use crate::lease_scope::set_indexed_lease_scopes;
use crate::library::KbHandle;
use crate::queue::readiness::has_unresolved_blocker;
use crate::queue::rules::build_queue_item_from_row;
use crate::queue::slots::{claimable_slots_for, ClaimableSlots};
use fes2_index::{list_entries_with_epistemic_by_types, SqliteIndex};
use fes2_model::{Capability, FesError, LeaseRecord, QueueItem};
use std::collections::{HashMap, HashSet};

pub(crate) fn target_handles<'a>(
    scoped: &ScopedLibrary<'a>,
    kb_opt: Option<&str>,
) -> Result<Vec<&'a KbHandle>, FesError> {
    if let Some(kb) = kb_opt {
        Ok(vec![scoped.resolve_kb_for(Some(kb), Capability::Read)?])
    } else {
        Ok(scoped.authorized_handles(Capability::Read))
    }
}

fn register_kb_queue_types(
    h: &KbHandle,
    settled_by_type: &mut HashMap<(String, String), Vec<String>>,
    slots_by_type: &mut HashMap<(String, String), ClaimableSlots>,
) -> Vec<String> {
    let mut relevant_types = Vec::new();
    for (tname, tspec) in &h.schema().types {
        if let Some(slots) = claimable_slots_for(tspec) {
            for sp in h.schema().type_and_aliases(tname) {
                settled_by_type.insert((h.name().to_owned(), sp.to_owned()), slots.settled.clone());
                slots_by_type.insert((h.name().to_owned(), sp.to_owned()), slots.clone());
                relevant_types.push(sp.to_owned());
            }
        } else if let Some(sm) = &tspec.state_machine {
            for sp in h.schema().type_and_aliases(tname) {
                settled_by_type.insert((h.name().to_owned(), sp.to_owned()), sm.settled.clone());
                relevant_types.push(sp.to_owned());
            }
        }
    }
    relevant_types
}

pub(crate) fn collect_queue(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
) -> Result<CollectedQueue, FesError> {
    let handles = target_handles(scoped, kb_opt)?;
    let kb_roots: Vec<(&str, &str)> = handles.iter().map(|h| (h.root_key(), h.name())).collect();
    let kb_names: Vec<&str> = handles.iter().map(|h| h.name()).collect();
    let mut active_leases = index.list_active_leases_for_roots(&kb_roots)?;
    let durable_claims = index.list_durable_claims_for_kbs(&kb_names)?;
    set_indexed_lease_scopes(&mut active_leases, &durable_claims);
    let lease_map: HashMap<(String, String), LeaseRecord> = active_leases
        .iter()
        .map(|l| ((l.kb.clone(), l.id.clone()), l.clone()))
        .collect();

    let mut settled_by_type = HashMap::new();
    let mut slots_by_type = HashMap::new();
    let mut status_by_ref = HashMap::new();
    let mut depends_on_by_ref = HashMap::new();
    let mut parked_by_ref = HashMap::new();
    let mut excluded_by_ref = HashMap::new();
    let mut items = Vec::new();

    let mut valid_leases: HashSet<(String, String)> = HashSet::new();
    for h in handles {
        let relevant_types = register_kb_queue_types(h, &mut settled_by_type, &mut slots_by_type);
        if relevant_types.is_empty() {
            continue;
        }
        let scope = scoped.read_scope();
        for row in list_entries_with_epistemic_by_types(index, h.name(), &relevant_types, &scope)? {
            let key = (h.name().to_owned(), row.entry_type.clone());
            if let Some(slots) = slots_by_type.get(&key) {
                let eid = row.id.clone();
                let etype = row.entry_type.clone();
                let lease = lease_map.get(&(h.name().to_owned(), eid.clone())).cloned();
                let indexed_claim = durable_claims.get(&(h.name().to_owned(), eid.clone()));
                let built = build_queue_item_from_row(h, row, slots, lease, indexed_claim);
                if built.item.lease.is_some() {
                    valid_leases.insert((h.name().to_owned(), eid.clone()));
                }
                status_by_ref.insert(
                    (h.name().to_owned(), eid.clone()),
                    (etype, built.item.disk_status.clone()),
                );
                if !built.depends_on.is_empty() {
                    depends_on_by_ref.insert((h.name().to_owned(), eid.clone()), built.depends_on);
                }
                if let Some(parked) = built.parked_awaiting {
                    parked_by_ref.insert((h.name().to_owned(), eid.clone()), parked);
                }
                if !built.exclusion_reasons.is_empty() {
                    excluded_by_ref.insert((h.name().to_owned(), eid), built.exclusion_reasons);
                }
                items.push(built.item);
            } else if let Some(sm) = h
                .schema()
                .get_type_spec(&row.entry_type)
                .and_then(|t| t.state_machine.as_ref())
            {
                let fields: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(&row.fields_json).unwrap_or_default();
                if let Some(status) = fields.get(&sm.field).and_then(serde_json::Value::as_str) {
                    status_by_ref.insert(
                        (h.name().to_owned(), row.id),
                        (row.entry_type, status.to_owned()),
                    );
                }
            }
        }
    }

    let active_leases: Vec<LeaseRecord> = active_leases
        .into_iter()
        .filter(|l| valid_leases.contains(&(l.kb.clone(), l.id.clone())))
        .collect();

    let mut collected = CollectedQueue {
        items,
        settled_by_type,
        slots_by_type,
        status_by_ref,
        depends_on_by_ref,
        parked_by_ref,
        excluded_by_ref,
        active_leases,
        durable_claims,
    };
    let blocked_flags: Vec<bool> = collected
        .items
        .iter()
        .map(|i| has_unresolved_blocker(i, &collected, scoped, index))
        .collect();
    for (item, is_blocked) in collected.items.iter_mut().zip(blocked_flags) {
        item.blocked = is_blocked;
    }

    Ok(collected)
}

fn priority_sort_key(priority: Option<&str>) -> (u8, f64) {
    let Some(raw) = priority.map(str::trim).filter(|s| !s.is_empty()) else {
        return (4, f64::INFINITY);
    };
    match raw.to_ascii_lowercase().as_str() {
        "critical" => (0, f64::INFINITY),
        "high" => (1, f64::INFINITY),
        "medium" => (2, f64::INFINITY),
        "low" => (3, f64::INFINITY),
        _ => match raw.parse::<f64>() {
            Ok(n) if n.is_finite() => {
                let bucket = if n >= 9.0 {
                    0
                } else if n >= 7.0 {
                    1
                } else if n >= 5.0 {
                    2
                } else {
                    3
                };
                (bucket, -n)
            }
            _ => (4, f64::INFINITY),
        },
    }
}

pub(crate) fn sort_queue_items(items: &mut [QueueItem]) {
    items.sort_by(|a, b| {
        let (ab, an) = priority_sort_key(a.priority.as_deref());
        let (bb, bn) = priority_sort_key(b.priority.as_deref());
        ab.cmp(&bb)
            .then_with(|| an.total_cmp(&bn))
            .then_with(|| {
                let ra = a.rank.unwrap_or(f64::MAX);
                let rb = b.rank.unwrap_or(f64::MAX);
                ra.total_cmp(&rb)
            })
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Every claimable item in scope, with the lookups the queue commands share.
pub(crate) struct CollectedQueue {
    pub items: Vec<QueueItem>,
    pub settled_by_type: HashMap<(String, String), Vec<String>>,
    pub slots_by_type: HashMap<(String, String), ClaimableSlots>,
    pub status_by_ref: HashMap<(String, String), (String, String)>,
    pub depends_on_by_ref: HashMap<(String, String), Vec<String>>,
    pub parked_by_ref: HashMap<(String, String), String>,
    pub excluded_by_ref: HashMap<(String, String), Vec<String>>,
    pub active_leases: Vec<LeaseRecord>,
    pub durable_claims: HashMap<(String, String), fes2_index::IndexedDurableClaim>,
}
