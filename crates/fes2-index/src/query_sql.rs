use crate::epistemic::{parse_epistemic_state_str, EPISTEMIC_CTE_SQL, EPISTEMIC_STATE_CASE_SQL};
use crate::query::LexicalCandidate;
use crate::query_protocol::ProtocolWherePlan;
use crate::query_sort::{CandidateRow, SortSpec};
use crate::query_where::{CompiledWhere, WhereOp, WhereVal};
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::sql_err;
use fes2_model::{EpistemicState, FesError, QueryRequest};
use fes2_protocols::parse_temporal_bounds;
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::HashMap;

pub(crate) struct SqlFilterPlan {
    pub needs_epistemic_cte: bool,
    pub select_epistemic: bool,
    where_parts: Vec<String>,
    args: Vec<SqlValue>,
}

impl SqlFilterPlan {
    pub(crate) fn build(
        searched_kbs: &[String],
        req: &QueryRequest,
        compiled_where: &[CompiledWhere],
        protocol_plan: &ProtocolWherePlan,
    ) -> Self {
        let select_epistemic = req.epistemic_filter.is_some()
            || matches!(
                req.group_by.as_deref(),
                Some("epistemic" | "epistemic_state")
            );
        let mut plan = Self {
            needs_epistemic_cte: select_epistemic,
            select_epistemic,
            where_parts: Vec::new(),
            args: Vec::new(),
        };
        plan.push_kb_filter(searched_kbs);
        plan.push_type_filter(req);
        plan.push_tag_filter(req);
        plan.push_date_range_filter(req);
        for clause in compiled_where {
            plan.push_compiled_where(clause);
        }
        plan.push_protocol_groups(protocol_plan);
        if let Some(expected_ep) = req.epistemic_filter {
            plan.needs_epistemic_cte = true;
            plan.where_parts
                .push(format!("({EPISTEMIC_STATE_CASE_SQL}) = ?"));
            plan.args
                .push(SqlValue::Text(expected_ep.as_str().to_owned()));
        }
        plan
    }

    fn where_sql(&self) -> String {
        if self.where_parts.is_empty() {
            "1 = 1".to_owned()
        } else {
            self.where_parts.join(" AND ")
        }
    }

    fn cte_prefix(&self) -> &'static str {
        if self.needs_epistemic_cte {
            EPISTEMIC_CTE_SQL
        } else {
            ""
        }
    }

    fn push_kb_filter(&mut self, searched_kbs: &[String]) {
        if searched_kbs.len() == 1 {
            self.where_parts.push("e.kb = ?".to_owned());
            self.args.push(SqlValue::Text(searched_kbs[0].clone()));
        } else {
            let ph = vec!["?"; searched_kbs.len()].join(", ");
            self.where_parts.push(format!("e.kb IN ({ph})"));
            for kb in searched_kbs {
                self.args.push(SqlValue::Text(kb.clone()));
            }
        }
    }

    fn push_type_filter(&mut self, req: &QueryRequest) {
        let mut wanted = Vec::new();
        if let Some(t) = req
            .entry_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            wanted.push(t);
        }
        for t in &req.entry_types {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                wanted.push(trimmed);
            }
        }
        if wanted.is_empty() {
            return;
        }
        if wanted.len() == 1 {
            self.where_parts.push("e.entry_type = ?".to_owned());
            self.args.push(SqlValue::Text(wanted[0].to_owned()));
        } else {
            let ph = vec!["?"; wanted.len()].join(", ");
            self.where_parts.push(format!("e.entry_type IN ({ph})"));
            for t in wanted {
                self.args.push(SqlValue::Text(t.to_owned()));
            }
        }
    }

    fn push_tag_filter(&mut self, req: &QueryRequest) {
        let mut wanted = Vec::new();
        if let Some(t) = req.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            wanted.push(t);
        }
        for t in &req.tags {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                wanted.push(trimmed);
            }
        }
        if wanted.is_empty() {
            return;
        }
        let ph = vec!["?"; wanted.len()].join(", ");
        self.where_parts.push(format!(
            "EXISTS (SELECT 1 FROM idx_field_list fl WHERE fl.kb = e.kb AND fl.id = e.id AND fl.field = 'tags' AND fl.item_text IN ({ph}))"
        ));
        for tag in wanted {
            self.args.push(SqlValue::Text(tag.to_owned()));
        }
    }

    fn push_date_range_filter(&mut self, req: &QueryRequest) {
        let since = req
            .since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let until = req
            .until
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if since.is_none() && until.is_none() {
            return;
        }
        let since_bounds = since.and_then(parse_temporal_bounds);
        let until_bounds = until.and_then(parse_temporal_bounds);

        let mut branches = Vec::new();

        // Branch 1: parsed `date` bounds stored directly on idx_entry.
        let mut b1 = vec![
            "e.date_start_s IS NOT NULL".to_owned(),
            "e.date_end_excl_s IS NOT NULL".to_owned(),
        ];
        if let Some(s) = since {
            if let Some((s_start, _, _)) = since_bounds {
                b1.push("e.date_end_excl_s > ?".to_owned());
                self.args.push(SqlValue::Integer(s_start));
            } else {
                b1.push(
                    "EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '' AND ds.val_text >= ?)"
                        .to_owned(),
                );
                self.args.push(SqlValue::Text(s.to_owned()));
            }
        }
        if let Some(u) = until {
            if let Some((_, u_end_excl, _)) = until_bounds {
                b1.push("e.date_start_s < ?".to_owned());
                self.args.push(SqlValue::Integer(u_end_excl));
            } else {
                b1.push(
                    "EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '' AND ds.val_text <= ?)"
                        .to_owned(),
                );
                self.args.push(SqlValue::Text(u.to_owned()));
            }
        }
        branches.push(format!("({})", b1.join(" AND ")));

        // Branch 2: non-empty unparseable scalar `date` string fallback (excludes NULL/empty).
        let mut b2_conds = vec![
            "ds.kb = e.kb".to_owned(),
            "ds.id = e.id".to_owned(),
            "ds.field = 'date'".to_owned(),
            "TRIM(ds.val_text) != ''".to_owned(),
        ];
        if let Some(s) = since {
            b2_conds.push("ds.val_text >= ?".to_owned());
            self.args.push(SqlValue::Text(s.to_owned()));
        }
        if let Some(u) = until {
            b2_conds.push("ds.val_text <= ?".to_owned());
            self.args.push(SqlValue::Text(u.to_owned()));
        }
        branches.push(format!(
            "(e.date_start_s IS NULL AND EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE {}))",
            b2_conds.join(" AND ")
        ));

        // Branch 3: idx_temporal fallback when entry has no non-empty scalar `date`.
        let temporal_ok = since.is_none_or(|_| since_bounds.is_some())
            && until.is_none_or(|_| until_bounds.is_some());
        if temporal_ok {
            let since_s = since_bounds.map_or(i64::MIN, |(s, _, _)| s);
            let until_excl_s = until_bounds.map_or(i64::MAX, |(_, e, _)| e);
            branches.push(
                "(e.date_start_s IS NULL \
                  AND NOT EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '') \
                  AND EXISTS (SELECT 1 FROM idx_temporal t WHERE t.kb = e.kb AND t.id = e.id AND t.start_s < ? AND t.end_excl_s > ?))"
                    .to_owned(),
            );
            self.args.push(SqlValue::Integer(until_excl_s));
            self.args.push(SqlValue::Integer(since_s));
        }

        self.where_parts
            .push(format!("({})", branches.join(" OR ")));
    }

    fn push_compiled_where(&mut self, clause: &CompiledWhere) {
        let mut branches = Vec::new();
        let field = &clause.field;

        // 1. Scalar field match
        let (scalar_pred, mut scalar_args) = build_scalar_op_sql(&clause.op);
        branches.push(format!(
            "EXISTS (SELECT 1 FROM idx_field_scalar s WHERE s.kb = e.kb AND s.id = e.id AND s.field = ? AND {scalar_pred})"
        ));
        self.args.push(SqlValue::Text(field.clone()));
        self.args.append(&mut scalar_args);

        // 2. List field match (only when scalar field is absent for this entry)
        if let Some((list_sql, mut list_args)) = build_list_op_sql(field, &clause.op) {
            branches.push(format!(
                "(NOT EXISTS (SELECT 1 FROM idx_field_scalar s WHERE s.kb = e.kb AND s.id = e.id AND s.field = ?) AND {list_sql})"
            ));
            self.args.push(SqlValue::Text(field.clone()));
            self.args.append(&mut list_args);
        }

        // 3. Builtin idx_entry column fallback (when neither scalar nor list row exists)
        if let Some(col_expr) = builtin_entry_col(field) {
            if let Some((b_sql, mut b_args)) = build_builtin_op_sql(col_expr, &clause.op) {
                branches.push(format!(
                    "(NOT EXISTS (SELECT 1 FROM idx_field_scalar s WHERE s.kb = e.kb AND s.id = e.id AND s.field = ?) \
                      AND NOT EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ?) \
                      AND {b_sql})"
                ));
                self.args.push(SqlValue::Text(field.clone()));
                self.args.push(SqlValue::Text(field.clone()));
                self.args.append(&mut b_args);
            }
        }

        self.where_parts
            .push(format!("({})", branches.join(" OR ")));
    }

    fn push_protocol_groups(&mut self, plan: &ProtocolWherePlan) {
        for group in plan.sql_pushable_groups() {
            let mut conds = vec!["p.kb = e.kb".to_owned(), "p.id = e.id".to_owned()];
            conds.extend(group.sql_preds.iter().cloned());
            self.where_parts.push(format!(
                "EXISTS (SELECT 1 FROM {} p WHERE {})",
                group.table.sql_table(),
                conds.join(" AND ")
            ));
            self.args.extend(group.args.iter().cloned());
        }
    }
}

fn builtin_entry_col(field: &str) -> Option<&'static str> {
    match field {
        "kb" => Some("e.kb"),
        "id" => Some("e.id"),
        "title" => Some("e.title"),
        "entry_type" => Some("e.entry_type"),
        _ => None,
    }
}

fn build_scalar_op_sql(op: &WhereOp) -> (String, Vec<SqlValue>) {
    match op {
        WhereOp::Eq(rhs) => scalar_eq_or_ne(rhs, true),
        WhereOp::Ne(rhs) => scalar_eq_or_ne(rhs, false),
        WhereOp::Gt(rhs) => scalar_ord(rhs, ">"),
        WhereOp::Gte(rhs) => scalar_ord(rhs, ">="),
        WhereOp::Lt(rhs) => scalar_ord(rhs, "<"),
        WhereOp::Lte(rhs) => scalar_ord(rhs, "<="),
        WhereOp::In(items) => {
            if items.iter().all(|v| v.num.is_none()) {
                let ph = vec!["?"; items.len()].join(", ");
                let args = items
                    .iter()
                    .map(|v| SqlValue::Text(v.text.clone()))
                    .collect();
                (format!("s.val_text IN ({ph})"), args)
            } else {
                let mut parts = Vec::with_capacity(items.len());
                let mut args = Vec::new();
                for item in items {
                    let (p, mut a) = scalar_eq_or_ne(item, true);
                    parts.push(p);
                    args.append(&mut a);
                }
                (format!("({})", parts.join(" OR ")), args)
            }
        }
    }
}

fn scalar_eq_or_ne(rhs: &WhereVal, is_eq: bool) -> (String, Vec<SqlValue>) {
    let cmp = if is_eq { "=" } else { "!=" };
    if let Some(num) = rhs.num {
        (
            format!("((s.val_num IS NOT NULL AND s.val_num {cmp} ?) OR (s.val_num IS NULL AND s.val_text {cmp} ?))"),
            vec![SqlValue::Real(num), SqlValue::Text(rhs.text.clone())],
        )
    } else {
        (
            format!("s.val_text {cmp} ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )
    }
}

fn scalar_ord(rhs: &WhereVal, cmp: &str) -> (String, Vec<SqlValue>) {
    if let Some(num) = rhs.num {
        (
            format!("(s.val_num IS NOT NULL AND s.val_num {cmp} ?)"),
            vec![SqlValue::Real(num)],
        )
    } else {
        (
            format!("s.val_text {cmp} ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )
    }
}

fn build_list_op_sql(field: &str, op: &WhereOp) -> Option<(String, Vec<SqlValue>)> {
    match op {
        WhereOp::Eq(rhs) => Some((
            "EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text = ?)".to_owned(),
            vec![SqlValue::Text(field.to_owned()), SqlValue::Text(rhs.text.clone())],
        )),
        WhereOp::Ne(rhs) => Some((
            "(EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ?) \
              AND NOT EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text = ?))".to_owned(),
            vec![
                SqlValue::Text(field.to_owned()),
                SqlValue::Text(field.to_owned()),
                SqlValue::Text(rhs.text.clone()),
            ],
        )),
        WhereOp::In(items) => {
            let ph = vec!["?"; items.len()].join(", ");
            let mut args = vec![SqlValue::Text(field.to_owned())];
            for item in items {
                args.push(SqlValue::Text(item.text.clone()));
            }
            Some((
                format!(
                    "EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text IN ({ph}))"
                ),
                args,
            ))
        }
        WhereOp::Gt(_) | WhereOp::Gte(_) | WhereOp::Lt(_) | WhereOp::Lte(_) => None,
    }
}

fn build_builtin_op_sql(col: &str, op: &WhereOp) -> Option<(String, Vec<SqlValue>)> {
    match op {
        WhereOp::Eq(rhs) => Some((format!("{col} = ?"), vec![SqlValue::Text(rhs.text.clone())])),
        WhereOp::Ne(rhs) => Some((
            format!("{col} != ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )),
        WhereOp::Gt(rhs) => builtin_ord(col, rhs, ">"),
        WhereOp::Gte(rhs) => builtin_ord(col, rhs, ">="),
        WhereOp::Lt(rhs) => builtin_ord(col, rhs, "<"),
        WhereOp::Lte(rhs) => builtin_ord(col, rhs, "<="),
        WhereOp::In(items) => {
            let ph = vec!["?"; items.len()].join(", ");
            let args = items
                .iter()
                .map(|v| SqlValue::Text(v.text.clone()))
                .collect();
            Some((format!("{col} IN ({ph})"), args))
        }
    }
}

fn builtin_ord(col: &str, rhs: &WhereVal, cmp: &str) -> Option<(String, Vec<SqlValue>)> {
    if rhs.num.is_some() {
        return None;
    }
    Some((
        format!("{col} {cmp} ?"),
        vec![SqlValue::Text(rhs.text.clone())],
    ))
}

/// Returns `(optional_join_sql, order_by_sql)` when `spec` can be sorted directly in SQL
/// for non-text queries (where `score` is `None`).
pub(crate) fn non_text_sql_order(spec: &SortSpec) -> Option<(&'static str, &'static str)> {
    match spec {
        SortSpec::ScoreDesc | SortSpec::ScoreAsc => Some(("", "e.kb ASC, e.id ASC")),
        SortSpec::MtimeDesc => Some(("", "e.mtime_ns DESC, e.kb ASC, e.id ASC")),
        SortSpec::MtimeAsc => Some(("", "e.mtime_ns ASC, e.kb ASC, e.id ASC")),
        SortSpec::TitleAsc => Some(("", "LOWER(e.title) ASC, e.title ASC, e.kb ASC, e.id ASC")),
        SortSpec::TitleDesc => Some(("", "LOWER(e.title) DESC, e.title DESC, e.kb ASC, e.id ASC")),
        SortSpec::IdAsc => Some(("", "e.id ASC, e.kb ASC")),
        SortSpec::IdDesc => Some(("", "e.id DESC, e.kb ASC")),
        SortSpec::DateDesc => Some((
            "LEFT JOIN idx_field_scalar sort_d ON sort_d.kb = e.kb AND sort_d.id = e.id AND sort_d.field = 'date'",
            "CASE WHEN sort_d.val_text IS NULL THEN 1 ELSE 0 END ASC, sort_d.val_text DESC, e.kb ASC, e.id ASC",
        )),
        SortSpec::DateAsc => Some((
            "LEFT JOIN idx_field_scalar sort_d ON sort_d.kb = e.kb AND sort_d.id = e.id AND sort_d.field = 'date'",
            "CASE WHEN sort_d.val_text IS NULL THEN 1 ELSE 0 END ASC, sort_d.val_text ASC, e.kb ASC, e.id ASC",
        )),
        SortSpec::ImportanceDesc | SortSpec::ImportanceAsc | SortSpec::Protocol { .. } => None,
    }
}

pub(crate) type CandidateWithEp = (CandidateRow, Option<EpistemicState>);

fn select_columns_sql(select_epistemic: bool) -> String {
    if select_epistemic {
        format!(
            "e.entry_rowid, e.kb, e.id, e.title, e.entry_type, e.rel_path, e.content_hash, e.summary, e.mtime_ns, ({EPISTEMIC_STATE_CASE_SQL}) AS ep_state"
        )
    } else {
        "e.entry_rowid, e.kb, e.id, e.title, e.entry_type, e.rel_path, e.content_hash, e.summary, e.mtime_ns, NULL AS ep_state".to_owned()
    }
}

fn map_candidate_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CandidateWithEp> {
    let ep_opt: Option<String> = r.get(9)?;
    let row = CandidateRow {
        entry_rowid: r.get(0)?,
        kb: r.get(1)?,
        id: r.get(2)?,
        title: r.get(3)?,
        entry_type: r.get(4)?,
        rel_path: r.get(5)?,
        content_hash: r.get(6)?,
        summary: r.get(7)?,
        mtime_ns: r.get(8)?,
        score: None,
        fts_expr: None,
    };
    Ok((row, ep_opt.as_deref().map(parse_epistemic_state_str)))
}

/// Executes a non-text filtered query with SQL `COUNT(*)` + `ORDER BY ... LIMIT ? OFFSET ?`.
pub(crate) fn run_filtered_non_text_paged(
    index: &SqliteIndex,
    plan: &SqlFilterPlan,
    (join_sql, order_sql): (&str, &str),
    limit: usize,
    offset: usize,
) -> Result<(usize, Vec<CandidateWithEp>), FesError> {
    let conn = index.connection();
    let cte = plan.cte_prefix();
    let where_sql = plan.where_sql();

    let count_sql = format!("{cte} SELECT COUNT(*) FROM idx_entry e WHERE {where_sql}");
    let total_i64: i64 = conn
        .query_row(
            &count_sql,
            params_from_iter(plan.args.iter().cloned()),
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    let total = usize::try_from(total_i64).unwrap_or(0);
    if total == 0 || offset >= total {
        return Ok((total, Vec::new()));
    }

    let cols = select_columns_sql(plan.select_epistemic);
    let page_sql = format!(
        "{cte} SELECT {cols} FROM idx_entry e {join_sql} WHERE {where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?"
    );
    let mut page_args = plan.args.clone();
    page_args.push(SqlValue::Integer(
        i64::try_from(limit.max(1)).unwrap_or(i64::MAX),
    ));
    page_args.push(SqlValue::Integer(i64::try_from(offset).unwrap_or(i64::MAX)));

    let mut stmt = conn.prepare(&page_sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(page_args), map_candidate_row)
        .map_err(sql_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql_err)?;
    Ok((total, rows))
}

/// Executes a non-text filtered query returning all matching candidates in one SQL query.
pub(crate) fn run_filtered_non_text_all(
    index: &SqliteIndex,
    plan: &SqlFilterPlan,
) -> Result<Vec<CandidateWithEp>, FesError> {
    let conn = index.connection();
    let cte = plan.cte_prefix();
    let where_sql = plan.where_sql();
    let cols = select_columns_sql(plan.select_epistemic);
    let sql = format!(
        "{cte} SELECT {cols} FROM idx_entry e WHERE {where_sql} ORDER BY e.kb ASC, e.id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(
            params_from_iter(plan.args.iter().cloned()),
            map_candidate_row,
        )
        .map_err(sql_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql_err)?;
    Ok(rows)
}

/// Batch-hydrates and SQL-filters lexical/semantic candidates while preserving original rank order.
pub(crate) fn run_filtered_lexical_batch(
    index: &SqliteIndex,
    plan: &SqlFilterPlan,
    candidates: &[LexicalCandidate],
) -> Result<Vec<CandidateWithEp>, FesError> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    const CHUNK_SIZE: usize = 400;
    let conn = index.connection();
    let cte = plan.cte_prefix();
    let where_sql = plan.where_sql();
    let cols = select_columns_sql(plan.select_epistemic);
    let mut hydrated: HashMap<i64, CandidateWithEp> = HashMap::new();

    for chunk in candidates.chunks(CHUNK_SIZE) {
        let ph = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "{cte} SELECT {cols} FROM idx_entry e WHERE e.entry_rowid IN ({ph}) AND {where_sql}"
        );
        let mut args = Vec::with_capacity(chunk.len() + plan.args.len());
        for lc in chunk {
            args.push(SqlValue::Integer(lc.entry_rowid));
        }
        args.extend(plan.args.iter().cloned());
        let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), map_candidate_row)
            .map_err(sql_err)?;
        for item in rows {
            let (row, ep) = item.map_err(sql_err)?;
            hydrated.insert(row.entry_rowid, (row, ep));
        }
    }

    let mut ordered = Vec::with_capacity(hydrated.len());
    for lc in candidates {
        if let Some((mut row, ep)) = hydrated.remove(&lc.entry_rowid) {
            row.score = Some(lc.score);
            row.fts_expr = Some(lc.fts_expr.clone());
            ordered.push((row, ep));
        }
    }
    Ok(ordered)
}
