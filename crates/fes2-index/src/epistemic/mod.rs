//! Works out each entry's epistemic state from its meta records: verified, stale, contested or
//! unknown.

pub(crate) mod batch;
pub(crate) mod sql;

use crate::schema::sql::SqliteIndex;
use crate::sql_read::find_row;
use fes2_model::{
    records_retired_by_inline, CompromisedDep, EntryKey, EpistemicPolicySpec, EpistemicState,
    EpistemicSummary, ErrorCode, FesError, MetaRecord, ReadScope,
};
use fes2_patch::{collapse_ascii_whitespace, ItemAnchor, ItemAnchors};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const REDACTED_KB: &str = "<restricted>";
pub const REDACTED_ID: &str = "<restricted>";

pub fn normalize_anchor_quote(quote: Option<&str>) -> Option<String> {
    quote
        .map(collapse_ascii_whitespace)
        .filter(|s| !s.is_empty())
}

pub fn entry_level_supersede_key(source_ref: Option<&str>) -> Option<String> {
    source_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("src:{s}"))
}

/// What a verification is a check of. A later check with the same anchor replaces an earlier one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VerificationAnchor {
    pub target: String,
    pub quote: Option<String>,
    /// The source of a check of the whole entry.
    pub entry_scope: Option<String>,
    /// The item of a list, whose items all have the same `target`.
    pub item: Option<ItemAnchor>,
}

pub fn verification_anchor(rec: &MetaRecord, items: &ItemAnchors<'_>) -> VerificationAnchor {
    let quote = normalize_anchor_quote(rec.quote.as_deref());
    VerificationAnchor {
        target: rec.target.clone(),
        quote: if rec.target == "quote" {
            quote.or_else(|| rec.value_hash.clone())
        } else {
            quote
        },
        entry_scope: (rec.target == "entry")
            .then(|| entry_level_supersede_key(rec.source_ref.as_deref()))
            .flatten(),
        item: items.of(rec),
    }
}

/// Finds the checks in force that are about one of several changed items which share a key, when each
/// of those items has a check of what it says now. Whichever item the old check was about, it has
/// been checked again. Gives the newest of those checks for each.
///
/// `active` holds indices into `records`.
pub fn settled_by_checks_of_each_item(
    records: &[MetaRecord],
    active: &BTreeSet<usize>,
    items: &ItemAnchors<'_>,
) -> BTreeMap<usize, usize> {
    let mut checked: BTreeMap<(&str, usize), usize> = BTreeMap::new();
    let mut unsure = Vec::new();
    for &idx in active {
        let rec = &records[idx];
        if is_migrated_meta_record(rec) {
            continue;
        }
        for item in items.unchanged(rec) {
            checked.insert((rec.target.as_str(), item), idx);
        }
        if let Some(ItemAnchor::OneOf(with_key, _)) = items.of(rec) {
            unsure.push((idx, with_key));
        }
    }
    let mut settled = BTreeMap::new();
    for (idx, with_key) in unsure {
        let target = records[idx].target.as_str();
        let by: Option<Vec<usize>> = with_key
            .iter()
            .map(|&item| checked.get(&(target, item)).copied())
            .collect();
        if let Some(newest) = by.and_then(|by| by.into_iter().max()) {
            settled.insert(idx, newest);
        }
    }
    settled
}

pub use fes2_protocols::{
    is_kb_self_citation_ref, is_kb_self_citation_ref_with_kbs, is_migrated_meta_record,
    is_promoting_verification, is_promoting_verification_with_kbs, only_carries_moved_values,
    retires_superseded_record,
};

/// Returns the indices of active (latest, non-superseded) promoting `Verification` records per
/// anchor. `items` finds the list item a record is about. A record that an `inlined` marker names
/// is not active, so the newest check of the same anchor that no marker names counts instead.
pub fn active_verification_indices_with_kbs(
    records: &[MetaRecord],
    items: &ItemAnchors<'_>,
    policy: &EpistemicPolicySpec,
    known_kbs: Option<&[String]>,
) -> BTreeSet<usize> {
    let superseded_ids: BTreeSet<&str> = records
        .iter()
        .filter(|r| retires_superseded_record(r, policy, known_kbs))
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let inlined = records_retired_by_inline(records);
    let mut active = BTreeSet::new();
    let mut latest_by_anchor: BTreeMap<VerificationAnchor, usize> = BTreeMap::new();
    for (idx, rec) in records.iter().enumerate() {
        if !is_promoting_verification_with_kbs(rec, policy, known_kbs)
            || rec.resolved
            || inlined.contains_key(&idx)
            || superseded_ids.contains(rec.id.as_str())
        {
            continue;
        }
        if is_migrated_meta_record(rec) {
            active.insert(idx);
            continue;
        }
        latest_by_anchor.insert(verification_anchor(rec, items), idx);
    }
    active.extend(latest_by_anchor.into_values());
    for idx in settled_by_checks_of_each_item(records, &active, items).into_keys() {
        active.remove(&idx);
    }
    active
}

fn is_refuted_status(status: Option<&str>) -> bool {
    status.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "refuted" | "retracted" | "rejected"
        )
    })
}

#[derive(Debug, Clone)]
struct DirectNodeSignals {
    direct_status: Option<String>,
    verified_anchors: usize,
    stale_anchors: usize,
    negative_sweeps: usize,
    corroborating_sweeps: usize,
    open_challenges: usize,
    supported_by: Vec<String>,
    contradicted_by: Vec<String>,
}

impl DirectNodeSignals {
    fn is_explicitly_refuted(&self) -> bool {
        is_refuted_status(self.direct_status.as_deref())
    }

    fn local_failure_state(&self) -> Option<(EpistemicState, String)> {
        if self.is_explicitly_refuted() {
            return Some((
                EpistemicState::Refuted,
                format!(
                    "status is '{}'",
                    self.direct_status
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("refuted")
                ),
            ));
        }
        if !self.contradicted_by.is_empty() || self.open_challenges > 0 {
            let reason = if !self.contradicted_by.is_empty() {
                format!("contradicted by {}", self.contradicted_by.join(", "))
            } else {
                format!("{} unresolved challenge(s)", self.open_challenges)
            };
            return Some((EpistemicState::Contested, reason));
        }
        if self.stale_anchors > 0 {
            return Some((
                EpistemicState::Stale,
                format!("{} stale verification anchor(s)", self.stale_anchors),
            ));
        }
        None
    }
}

/// Computes truth-functional `EpistemicSummary` for `(kb, id)` within `scope`, propagating premise
/// failures across `depends_on` while redacting out-of-scope `<kb>:<id>` references.
/// See ADR-0008 and ADR-0010 §3.6.
pub fn compute_epistemic_summary(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    scope: &ReadScope,
) -> Result<EpistemicSummary, FesError> {
    let root = load_direct_signals(index, kb, id, Some(scope))?;
    let compromised_premises = find_compromised_premises(index, kb, id, scope)?;

    let state = if root.is_explicitly_refuted() {
        EpistemicState::Refuted
    } else if !root.contradicted_by.is_empty() || root.open_challenges > 0 {
        EpistemicState::Contested
    } else if root.stale_anchors > 0 {
        EpistemicState::Stale
    } else if !compromised_premises.is_empty() {
        EpistemicState::Compromised
    } else if root.verified_anchors > 0 {
        EpistemicState::Verified
    } else if !root.supported_by.is_empty() || root.corroborating_sweeps > 0 {
        EpistemicState::Supported
    } else {
        EpistemicState::Unverified
    };

    Ok(EpistemicSummary {
        state,
        verified_anchors: root.verified_anchors,
        stale_anchors: root.stale_anchors,
        negative_sweeps: root.negative_sweeps,
        open_challenges: root.open_challenges,
        supported_by: root.supported_by,
        contradicted_by: root.contradicted_by,
        compromised_premises,
    })
}

fn load_direct_signals(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    scope: Option<&ReadScope>,
) -> Result<DirectNodeSignals, FesError> {
    let conn = index.connection();
    let row_opt = find_row(
        conn,
            "SELECT direct_status, verified_anchors, stale_anchors, negative_sweeps, corroborating_sweeps, open_challenges
             FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )?;

    let (direct_status, v_cnt, s_cnt, sw_cnt, corr_cnt, ch_cnt) =
        row_opt.unwrap_or((None, 0, 0, 0, 0, 0));

    let mut supported_by = BTreeSet::new();
    let mut contradicted_by = BTreeSet::new();

    let mut stmt = conn
        .prepare(
            "SELECT e.src_kb, e.src_id, e.via_kb, e.epistemic_role, src.direct_status, via.direct_status
             FROM idx_edge e
             LEFT JOIN idx_entry src
               ON src.kb = e.src_kb AND src.id = e.src_id
             LEFT JOIN idx_entry via
               ON e.via_kb IS NOT NULL AND via.kb = e.via_kb AND via.id = e.via_id
             WHERE e.dst_kb = ?1 AND e.dst_id = ?2 AND e.epistemic_role IN ('supports', 'contradicts')",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let rows = stmt
        .query_map(params![kb, id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    for item in rows {
        let (src_kb, src_id, via_kb, role, src_status, via_status) =
            item.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        if is_refuted_status(src_status.as_deref()) || is_refuted_status(via_status.as_deref()) {
            continue;
        }
        if let Some(sc) = scope {
            if !sc.contains(&src_kb) || via_kb.as_deref().is_some_and(|v| !sc.contains(v)) {
                continue;
            }
        }
        let label = if src_kb == kb {
            src_id
        } else {
            format!("{src_kb}:{src_id}")
        };
        if role == "supports" {
            supported_by.insert(label);
        } else if role == "contradicts" {
            contradicted_by.insert(label);
        }
    }

    Ok(DirectNodeSignals {
        direct_status,
        verified_anchors: usize::try_from(v_cnt).unwrap_or(0),
        stale_anchors: usize::try_from(s_cnt).unwrap_or(0),
        negative_sweeps: usize::try_from(sw_cnt).unwrap_or(0),
        corroborating_sweeps: usize::try_from(corr_cnt).unwrap_or(0),
        open_challenges: usize::try_from(ch_cnt).unwrap_or(0),
        supported_by: supported_by.into_iter().collect(),
        contradicted_by: contradicted_by.into_iter().collect(),
    })
}

fn find_compromised_premises(
    index: &SqliteIndex,
    root_kb: &str,
    root_id: &str,
    scope: &ReadScope,
) -> Result<Vec<CompromisedDep>, FesError> {
    let conn = index.connection();
    let mut visited_visible: BTreeSet<EntryKey> = BTreeSet::new();
    let mut visited_restricted: BTreeSet<EntryKey> = BTreeSet::new();
    visited_visible.insert(EntryKey::new(root_kb, root_id));
    let mut queue: VecDeque<(String, String, bool)> = VecDeque::new();

    for (dep_kb, dep_id, via_kb) in outgoing_dependencies(conn, root_kb, root_id)? {
        let is_restricted =
            !scope.contains(&dep_kb) || via_kb.as_deref().is_some_and(|v| !scope.contains(v));
        let key = EntryKey::new(dep_kb.clone(), dep_id.clone());
        let inserted = if is_restricted {
            !visited_visible.contains(&key) && visited_restricted.insert(key)
        } else {
            visited_visible.insert(key)
        };
        if inserted {
            queue.push_back((dep_kb, dep_id, is_restricted));
        }
    }

    let mut visible_compromised = Vec::new();
    let mut visible_compromised_keys: BTreeSet<EntryKey> = BTreeSet::new();
    let mut restricted_failures: Vec<(EntryKey, EpistemicState)> = Vec::new();
    while let Some((dep_kb, dep_id, is_restricted)) = queue.pop_front() {
        if !index.entry_exists(&dep_kb, &dep_id)? {
            if !is_restricted {
                visible_compromised_keys.insert(EntryKey::new(dep_kb.clone(), dep_id.clone()));
                visible_compromised.push(CompromisedDep {
                    kb: dep_kb,
                    id: dep_id,
                    state: EpistemicState::Unverified,
                    reason: "missing premise entry (broken depends_on link)".to_owned(),
                });
            }
            continue;
        }
        let sig_scope = if scope.contains(&dep_kb) {
            Some(scope)
        } else {
            None
        };
        let signals = load_direct_signals(index, &dep_kb, &dep_id, sig_scope)?;
        if let Some((fail_state, reason)) = signals.local_failure_state() {
            if is_restricted {
                restricted_failures
                    .push((EntryKey::new(dep_kb.clone(), dep_id.clone()), fail_state));
            } else {
                visible_compromised_keys.insert(EntryKey::new(dep_kb.clone(), dep_id.clone()));
                visible_compromised.push(CompromisedDep {
                    kb: dep_kb.clone(),
                    id: dep_id.clone(),
                    state: fail_state,
                    reason,
                });
            }
        }
        for (next_kb, next_id, next_via) in outgoing_dependencies(conn, &dep_kb, &dep_id)? {
            let next_restricted = is_restricted
                || !scope.contains(&next_kb)
                || next_via.as_deref().is_some_and(|v| !scope.contains(v));
            let key = EntryKey::new(next_kb.clone(), next_id.clone());
            let should_enqueue = if next_restricted {
                !visited_visible.contains(&key) && visited_restricted.insert(key)
            } else {
                visited_visible.insert(key)
            };
            if should_enqueue {
                queue.push_back((next_kb, next_id, next_restricted));
            }
        }
    }
    append_redacted_compromised_premises(
        &mut visible_compromised,
        &visible_compromised_keys,
        restricted_failures,
    );
    Ok(visible_compromised)
}

fn append_redacted_compromised_premises(
    visible: &mut Vec<CompromisedDep>,
    visible_keys: &BTreeSet<EntryKey>,
    restricted_failures: Vec<(EntryKey, EpistemicState)>,
) {
    let mut seen_redacted_states: BTreeSet<EpistemicState> = BTreeSet::new();
    for (key, fail_state) in restricted_failures {
        if visible_keys.contains(&key) {
            continue;
        }
        if seen_redacted_states.insert(fail_state) {
            visible.push(CompromisedDep {
                kb: REDACTED_KB.to_owned(),
                id: REDACTED_ID.to_owned(),
                state: fail_state,
                reason: "restricted premise is compromised".to_owned(),
            });
        }
    }
}

fn outgoing_dependencies(
    conn: &rusqlite::Connection,
    kb: &str,
    id: &str,
) -> Result<Vec<(String, String, Option<String>)>, FesError> {
    let mut stmt = conn
        .prepare(
            "SELECT e.dst_kb, e.dst_id, e.via_kb, via.direct_status
             FROM idx_edge e
             LEFT JOIN idx_entry via
               ON e.via_kb IS NOT NULL AND via.kb = e.via_kb AND via.id = e.via_id
             WHERE e.src_kb = ?1 AND e.src_id = ?2 AND e.epistemic_role = 'depends_on'
             ORDER BY e.dst_kb, e.dst_id",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let rows = stmt
        .query_map(params![kb, id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        let (dst_kb, dst_id, via_kb, via_status) =
            r.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        if is_refuted_status(via_status.as_deref()) {
            continue;
        }
        out.push((dst_kb, dst_id, via_kb));
    }
    Ok(out)
}
