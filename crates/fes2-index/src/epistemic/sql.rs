//! Epistemic state computed inside SQLite: a recursive CTE and a `CASE` expression that a query
//! joins to filter or count entries by state.
//!
//! Also the per-KB entry counts and the queue's candidate listing built on them. The SQL must give
//! the same state as `compute_epistemic_summary`.

use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EpistemicState, FesError, ReadScope};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use std::collections::BTreeMap;

/// SQL expression evaluating truth-functional `EpistemicState` for alias `e` (`idx_entry`)
/// against the `scope_kb` / `active_sig` / `vis_comp` / `res_comp` CTEs built by
/// `build_epistemic_cte_for_scope`. Matches `compute_epistemic_summary` identically:
/// - Frontmatter `status: supported` never self-promotes.
/// - Refuted/retracted/rejected `src` or connective `via` entries deactivate edges.
/// - `supports`/`contradicts` edges are filtered by `ReadScope`.
/// - Transitive `depends_on` preserves `compromised` taint without broken-link probes
///   on out-of-scope KBs.
pub(crate) const EPISTEMIC_STATE_CASE_SQL: &str = "CASE
    WHEN LOWER(TRIM(COALESCE(e.direct_status, ''))) IN ('refuted', 'retracted', 'rejected') THEN 'refuted'
    WHEN e.open_challenges > 0 OR EXISTS (
        SELECT 1 FROM active_sig s
        WHERE s.epistemic_role = 'contradicts'
          AND s.dst_kb = e.kb AND s.dst_id = e.id AND s.in_scope = 1
    ) THEN 'contested'
    WHEN e.stale_anchors > 0 THEN 'stale'
    WHEN EXISTS (
        SELECT 1 FROM vis_comp c WHERE c.kb = e.kb AND c.id = e.id
    ) OR EXISTS (
        SELECT 1 FROM res_comp c WHERE c.kb = e.kb AND c.id = e.id
    ) THEN 'compromised'
    WHEN e.verified_anchors > 0 THEN 'verified'
    WHEN e.corroborating_sweeps > 0 OR EXISTS (
        SELECT 1 FROM active_sig s
        WHERE s.epistemic_role = 'supports'
          AND s.dst_kb = e.kb AND s.dst_id = e.id AND s.in_scope = 1
    ) THEN 'supported'
    ELSE 'unverified'
END";

const EPISTEMIC_CTE_BODY: &str = ",
active_dep(src_kb, src_id, dst_kb, dst_id, is_edge_restricted) AS (
    SELECT ed.src_kb, ed.src_id, ed.dst_kb, ed.dst_id,
           CASE WHEN ed.dst_kb NOT IN (SELECT kb FROM scope_kb)
                  OR (ed.via_kb IS NOT NULL AND ed.via_kb NOT IN (SELECT kb FROM scope_kb))
                THEN 1 ELSE 0 END
    FROM idx_edge ed
    LEFT JOIN idx_entry via
      ON ed.via_kb IS NOT NULL AND via.kb = ed.via_kb AND via.id = ed.via_id
    WHERE ed.epistemic_role = 'depends_on'
      AND LOWER(TRIM(COALESCE(via.direct_status, ''))) NOT IN ('refuted', 'retracted', 'rejected')
),
active_sig(dst_kb, dst_id, epistemic_role, in_scope) AS (
    SELECT ed.dst_kb, ed.dst_id, ed.epistemic_role,
           CASE WHEN ed.src_kb IN (SELECT kb FROM scope_kb)
                 AND (ed.via_kb IS NULL OR ed.via_kb IN (SELECT kb FROM scope_kb))
                THEN 1 ELSE 0 END
    FROM idx_edge ed
    LEFT JOIN idx_entry src
      ON src.kb = ed.src_kb AND src.id = ed.src_id
    LEFT JOIN idx_entry via
      ON ed.via_kb IS NOT NULL AND via.kb = ed.via_kb AND via.id = ed.via_id
    WHERE ed.epistemic_role IN ('supports', 'contradicts')
      AND LOWER(TRIM(COALESCE(src.direct_status, ''))) NOT IN ('refuted', 'retracted', 'rejected')
      AND LOWER(TRIM(COALESCE(via.direct_status, ''))) NOT IN ('refuted', 'retracted', 'rejected')
),
dep_targets(kb, id) AS (
    SELECT DISTINCT dst_kb, dst_id FROM active_dep
),
bad_vis(kb, id) AS (
    SELECT t.kb, t.id FROM dep_targets t
    LEFT JOIN idx_entry e ON e.kb = t.kb AND e.id = t.id
    WHERE e.entry_rowid IS NULL
       OR LOWER(TRIM(COALESCE(e.direct_status, ''))) IN ('refuted', 'retracted', 'rejected')
       OR e.open_challenges > 0
       OR e.stale_anchors > 0
       OR EXISTS (
           SELECT 1 FROM active_sig s
           WHERE s.epistemic_role = 'contradicts'
             AND s.dst_kb = t.kb AND s.dst_id = t.id AND s.in_scope = 1
       )
),
bad_res(kb, id) AS (
    SELECT t.kb, t.id FROM dep_targets t
    JOIN idx_entry e ON e.kb = t.kb AND e.id = t.id
    WHERE LOWER(TRIM(COALESCE(e.direct_status, ''))) IN ('refuted', 'retracted', 'rejected')
       OR e.open_challenges > 0
       OR e.stale_anchors > 0
       OR EXISTS (
           SELECT 1 FROM active_sig s
           WHERE s.epistemic_role = 'contradicts'
             AND s.dst_kb = t.kb AND s.dst_id = t.id
             AND (s.in_scope = 1 OR t.kb NOT IN (SELECT kb FROM scope_kb))
       )
),
vis_comp(kb, id) AS (
    SELECT d.src_kb, d.src_id
    FROM active_dep d
    JOIN bad_vis b ON b.kb = d.dst_kb AND b.id = d.dst_id
    WHERE d.is_edge_restricted = 0
    UNION
    SELECT d.src_kb, d.src_id
    FROM active_dep d
    JOIN vis_comp c ON c.kb = d.dst_kb AND c.id = d.dst_id
    WHERE d.is_edge_restricted = 0
),
res_tail(kb, id) AS (
    SELECT kb, id FROM bad_res
    UNION
    SELECT d.src_kb, d.src_id
    FROM active_dep d
    JOIN res_tail r ON r.kb = d.dst_kb AND r.id = d.dst_id
),
res_comp(kb, id) AS (
    SELECT d.src_kb, d.src_id
    FROM active_dep d
    JOIN res_tail r ON r.kb = d.dst_kb AND r.id = d.dst_id
    WHERE d.is_edge_restricted = 1
    UNION
    SELECT d.src_kb, d.src_id
    FROM active_dep d
    JOIN res_comp c ON c.kb = d.dst_kb AND c.id = d.dst_id
    WHERE d.is_edge_restricted = 0
)";

/// Builds the `ReadScope`-parameterized `WITH RECURSIVE` epistemic CTE and its leading bind args.
pub(crate) fn build_epistemic_cte_for_scope(scope: &ReadScope) -> (String, Vec<SqlValue>) {
    let kbs = scope.kbs();
    if kbs.is_empty() {
        return (
            format!("WITH RECURSIVE scope_kb(kb) AS (SELECT NULL WHERE 0){EPISTEMIC_CTE_BODY}"),
            Vec::new(),
        );
    }
    let union_sql = vec!["SELECT ?"; kbs.len()].join(" UNION ALL ");
    let args = kbs.into_iter().map(SqlValue::Text).collect();
    (
        format!("WITH RECURSIVE scope_kb(kb) AS ({union_sql}){EPISTEMIC_CTE_BODY}"),
        args,
    )
}

pub(crate) fn parse_epistemic_state_str(raw: &str) -> EpistemicState {
    match raw {
        "refuted" => EpistemicState::Refuted,
        "contested" => EpistemicState::Contested,
        "stale" => EpistemicState::Stale,
        "compromised" => EpistemicState::Compromised,
        "verified" => EpistemicState::Verified,
        "supported" => EpistemicState::Supported,
        _ => EpistemicState::Unverified,
    }
}

/// Aggregated entry counts by `entry_type` and truth-functional `EpistemicState` for one KB.
#[derive(Debug, Clone, Default)]
pub struct KbIndexCounts {
    pub total_entries: usize,
    pub type_counts: BTreeMap<String, usize>,
    pub epistemic_counts: BTreeMap<String, usize>,
}

/// Pre-projected queue candidate row returned in a single SQL query with computed epistemic state.
#[derive(Debug, Clone)]
pub struct QueueEntryRow {
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub fields_json: String,
    pub content_hash: String,
    pub epistemic_state: EpistemicState,
}

/// Computes `total_entries`, `type_counts`, and `epistemic_counts` for `kb` within `scope`
/// in two aggregated SQL queries.
pub fn summarize_kb_counts(
    index: &SqliteIndex,
    kb: &str,
    scope: &ReadScope,
) -> Result<KbIndexCounts, FesError> {
    let conn = index.connection();
    let mut out = KbIndexCounts::default();

    let mut type_stmt = conn
        .prepare("SELECT entry_type, COUNT(*) FROM idx_entry WHERE kb = ?1 GROUP BY entry_type")
        .map_err(sql_err)?;
    let type_rows = type_stmt
        .query_map(params![kb], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(sql_err)?;
    for row in type_rows {
        let (etype, cnt_i) = row.map_err(sql_err)?;
        let cnt = usize::try_from(cnt_i).unwrap_or(0);
        out.total_entries += cnt;
        out.type_counts.insert(etype, cnt);
    }

    if out.total_entries == 0 {
        return Ok(out);
    }

    let (cte, mut args) = build_epistemic_cte_for_scope(scope);
    args.push(SqlValue::Text(kb.to_owned()));
    let ep_sql = format!(
        "{cte}
         SELECT ({EPISTEMIC_STATE_CASE_SQL}) AS ep_state, COUNT(*)
         FROM idx_entry e
         WHERE e.kb = ?
         GROUP BY ep_state"
    );
    let mut ep_stmt = conn.prepare(&ep_sql).map_err(sql_err)?;
    let ep_rows = ep_stmt
        .query_map(params_from_iter(args), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(sql_err)?;
    for row in ep_rows {
        let (state_key, cnt_i) = row.map_err(sql_err)?;
        let cnt = usize::try_from(cnt_i).unwrap_or(0);
        if cnt > 0 {
            out.epistemic_counts.insert(state_key, cnt);
        }
    }
    Ok(out)
}

/// Loads queue-relevant entries for `kb` restricted to `entry_types` with `ReadScope`-aware
/// SQL-computed epistemic state.
pub fn list_entries_with_epistemic_by_types(
    index: &SqliteIndex,
    kb: &str,
    entry_types: &[String],
    scope: &ReadScope,
) -> Result<Vec<QueueEntryRow>, FesError> {
    if entry_types.is_empty() {
        return Ok(Vec::new());
    }
    let (cte, mut args) = build_epistemic_cte_for_scope(scope);
    let placeholders = vec!["?"; entry_types.len()].join(", ");
    let sql = format!(
        "{cte}
         SELECT e.id, e.title, e.entry_type, e.fields_json, e.content_hash, ({EPISTEMIC_STATE_CASE_SQL}) AS ep_state
         FROM idx_entry e
         WHERE e.kb = ? AND e.entry_type IN ({placeholders})
         ORDER BY e.id ASC"
    );
    args.push(SqlValue::Text(kb.to_owned()));
    for et in entry_types {
        args.push(SqlValue::Text(et.clone()));
    }
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            let ep_raw: String = r.get(5)?;
            Ok(QueueEntryRow {
                id: r.get(0)?,
                title: r.get(1)?,
                entry_type: r.get(2)?,
                fields_json: r.get(3)?,
                content_hash: r.get(4)?,
                epistemic_state: parse_epistemic_state_str(&ep_raw),
            })
        })
        .map_err(sql_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
}
