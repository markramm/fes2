use crate::schema_sql::SqliteIndex;
use fes2_model::{
    CompromisedDep, EpistemicState, EpistemicSummary, ErrorCode, FesError, MetaKind, MetaRecord,
};
use fes2_patch::collapse_ascii_whitespace;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub fn normalize_anchor_quote(quote: Option<&str>) -> Option<String> {
    quote
        .map(collapse_ascii_whitespace)
        .filter(|s| !s.is_empty())
}

pub fn is_promoting_verification(rec: &MetaRecord) -> bool {
    if rec.kind != MetaKind::Verification {
        return false;
    }
    let verdict_lower = rec.verdict.as_deref().map(str::to_ascii_lowercase);
    if matches!(
        verdict_lower.as_deref(),
        Some("wrong" | "overstated" | "understated" | "unconfirmed")
    ) {
        return false;
    }
    let is_kb_self_cite = rec
        .source_ref
        .as_deref()
        .is_some_and(|s| s.trim().to_ascii_lowercase().starts_with("kb:"));
    let is_tier3 = rec
        .data
        .get("source_tier")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("3"));
    !is_kb_self_cite && !is_tier3
}

/// Returns the indices of active (latest, non-superseded) promoting `Verification` records per `(target, quote)`.
pub fn active_verification_indices(records: &[MetaRecord]) -> BTreeSet<usize> {
    let superseded_ids: BTreeSet<&str> = records
        .iter()
        .filter(|r| r.resolved || is_promoting_verification(r))
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let mut latest_by_anchor: BTreeMap<(String, Option<String>), usize> = BTreeMap::new();
    for (idx, rec) in records.iter().enumerate() {
        if !is_promoting_verification(rec)
            || rec.resolved
            || superseded_ids.contains(rec.id.as_str())
        {
            continue;
        }
        let key = (rec.target.clone(), normalize_anchor_quote(rec.quote.as_deref()));
        latest_by_anchor.insert(key, idx);
    }
    latest_by_anchor.into_values().collect()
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
        self.direct_status.as_deref().is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "refuted" | "retracted" | "rejected"
            )
        })
    }

    fn local_failure_state(&self) -> Option<(EpistemicState, String)> {
        if self.is_explicitly_refuted() {
            return Some((
                EpistemicState::Refuted,
                format!(
                    "status is '{}'",
                    self.direct_status.as_deref().unwrap_or("refuted")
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

/// Computes truth-functional `EpistemicSummary` for `(kb, id)`, propagating premise failures across `depends_on`.
pub fn compute_epistemic_summary(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
) -> Result<EpistemicSummary, FesError> {
    let root = load_direct_signals(index, kb, id)?;
    let compromised_premises = find_compromised_premises(index, kb, id)?;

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
    } else if !root.supported_by.is_empty()
        || root.corroborating_sweeps > 0
        || root
            .direct_status
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("supported"))
    {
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
) -> Result<DirectNodeSignals, FesError> {
    let conn = index.connection();
    let row_opt = conn
        .query_row(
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
        )
        .ok();

    let (direct_status, v_cnt, s_cnt, sw_cnt, corr_cnt, ch_cnt) =
        row_opt.unwrap_or((None, 0, 0, 0, 0, 0));

    let mut supported_by = BTreeSet::new();
    let mut contradicted_by = BTreeSet::new();

    let mut stmt = conn
        .prepare(
            "SELECT src_kb, src_id, epistemic_role FROM idx_link
             WHERE dst_kb = ?1 AND dst_id = ?2 AND epistemic_role IN ('supports', 'contradicts')",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let rows = stmt
        .query_map(params![kb, id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    for item in rows {
        let (src_kb, src_id, role) =
            item.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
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
) -> Result<Vec<CompromisedDep>, FesError> {
    let conn = index.connection();
    let mut visited = BTreeSet::new();
    visited.insert((root_kb.to_owned(), root_id.to_owned()));
    let mut queue = VecDeque::new();

    for dep in outgoing_dependencies(conn, root_kb, root_id)? {
        if visited.insert(dep.clone()) {
            queue.push_back(dep);
        }
    }

    let mut compromised = Vec::new();
    while let Some((dep_kb, dep_id)) = queue.pop_front() {
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![dep_kb, dep_id],
                |_| Ok(true),
            )
            .unwrap_or(false);
        if !exists {
            compromised.push(CompromisedDep {
                kb: dep_kb,
                id: dep_id,
                state: EpistemicState::Unverified,
                reason: "missing premise entry (broken depends_on link)".to_owned(),
            });
            continue;
        }
        let signals = load_direct_signals(index, &dep_kb, &dep_id)?;
        if let Some((fail_state, reason)) = signals.local_failure_state() {
            compromised.push(CompromisedDep {
                kb: dep_kb.clone(),
                id: dep_id.clone(),
                state: fail_state,
                reason,
            });
        }
        for next_dep in outgoing_dependencies(conn, &dep_kb, &dep_id)? {
            if visited.insert(next_dep.clone()) {
                queue.push_back(next_dep);
            }
        }
    }
    Ok(compromised)
}

fn outgoing_dependencies(
    conn: &rusqlite::Connection,
    kb: &str,
    id: &str,
) -> Result<Vec<(String, String)>, FesError> {
    let mut stmt = conn
        .prepare(
            "SELECT dst_kb, dst_id FROM idx_link
             WHERE src_kb = ?1 AND src_id = ?2 AND epistemic_role = 'depends_on'
             ORDER BY dst_kb, dst_id",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let rows = stmt
        .query_map(params![kb, id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?);
    }
    Ok(out)
}
