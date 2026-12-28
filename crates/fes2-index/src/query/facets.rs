//! Facet counts for `--group-by`, the field values used to sort by a frontmatter field, and the
//! tags and entry ids that contain the query text.

use crate::query::protocol_agg::load_protocol_facet_map;
use crate::query::validate_protocol::parse_protocol_group_by_table_with_schemas;
use crate::read_ops::escape_like_literal;
use crate::schema::sql::SqliteIndex;
use fes2_model::{EntryKey, ErrorCode, FacetBucket, FesError, KbSchema};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::BTreeMap;

pub(crate) use crate::query::sort::{
    cmp_opt_ord, cmp_tie_break, parse_sort_spec_with_schemas, sort_filtered_candidates,
    CandidateRow, OrdF64,
};

pub(crate) type CustomFacetMap = BTreeMap<EntryKey, Vec<String>>;
pub(crate) type ScalarSortMap = BTreeMap<EntryKey, (String, Option<f64>)>;

fn kb_in_clause(searched_kbs: &[String]) -> (String, Vec<SqlValue>) {
    if searched_kbs.len() == 1 {
        (
            "kb = ?".to_owned(),
            vec![SqlValue::Text(searched_kbs[0].clone())],
        )
    } else {
        let ph = vec!["?"; searched_kbs.len()].join(", ");
        let vals = searched_kbs.iter().cloned().map(SqlValue::Text).collect();
        (format!("kb IN ({ph})"), vals)
    }
}

pub(crate) fn load_scalar_sort_map(
    index: &SqliteIndex,
    searched_kbs: &[String],
    field: &str,
) -> Result<ScalarSortMap, FesError> {
    if searched_kbs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let conn = index.connection();
    let (kb_sql, mut args) = kb_in_clause(searched_kbs);
    args.push(SqlValue::Text(field.to_owned()));
    let sql = format!(
        "SELECT kb, id, val_text, val_num FROM idx_field_scalar WHERE {kb_sql} AND field = ?"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<f64>>(3)?,
            ))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;

    let mut out = BTreeMap::new();
    for row in rows {
        let (kb, id, val_text, val_num) =
            row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        out.insert(EntryKey::new(kb, id), (val_text, val_num));
    }
    Ok(out)
}

pub(crate) fn load_custom_facet_map(
    index: &SqliteIndex,
    searched_kbs: &[String],
    field: &str,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<CustomFacetMap, FesError> {
    if searched_kbs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let trimmed = field.trim();
    if parse_protocol_group_by_table_with_schemas(trimmed, searched_kbs, schemas)?.is_some() {
        if let Some(proto_map) = load_protocol_facet_map(index, searched_kbs, trimmed)? {
            return Ok(proto_map);
        }
    }
    let conn = index.connection();
    let (kb_sql, base_args) = kb_in_clause(searched_kbs);
    let mut map: CustomFacetMap = BTreeMap::new();

    let mut scalar_args = base_args.clone();
    scalar_args.push(SqlValue::Text(trimmed.to_owned()));
    collect_facet_rows(
        conn,
        &format!("SELECT kb, id, val_text FROM idx_field_scalar WHERE {kb_sql} AND field = ?"),
        scalar_args,
        &mut map,
    )?;

    let mut list_args = base_args;
    list_args.push(SqlValue::Text(trimmed.to_owned()));
    collect_facet_rows(
        conn,
        &format!("SELECT kb, id, item_text FROM idx_field_list WHERE {kb_sql} AND field = ?"),
        list_args,
        &mut map,
    )?;
    Ok(map)
}

fn collect_facet_rows(
    conn: &rusqlite::Connection,
    sql: &str,
    args: Vec<SqlValue>,
    map: &mut CustomFacetMap,
) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    for row in stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
    {
        let (kb, id, val) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        map.entry(EntryKey::new(kb, id)).or_default().push(val);
    }
    Ok(())
}

pub(crate) fn extract_facet_values(
    cand: &CandidateRow,
    ep_state: fes2_model::EpistemicState,
    group_field: &str,
    facet_lookup: Option<&CustomFacetMap>,
) -> Vec<String> {
    if group_field == "epistemic" || group_field == "epistemic_state" {
        return vec![ep_state.as_str().to_owned()];
    }
    if group_field == "kb" {
        return vec![cand.kb.clone()];
    }
    if group_field == "type" || group_field == "entry_type" {
        return vec![cand.entry_type.clone()];
    }
    if let Some(vals) = facet_lookup.and_then(|m| {
        m.get(&EntryKey::new(cand.kb.clone(), cand.id.clone()))
            .cloned()
    }) {
        if !vals.is_empty() {
            return vals;
        }
    }
    vec!["(unset)".to_owned()]
}

pub(crate) fn finalize_facets(
    group_by: Option<&str>,
    facet_counts: BTreeMap<String, usize>,
) -> BTreeMap<String, Vec<FacetBucket>> {
    let mut facets = BTreeMap::new();
    if let Some(group_field) = group_by {
        let mut buckets: Vec<FacetBucket> = facet_counts
            .into_iter()
            .map(|(value, count)| FacetBucket { value, count })
            .collect();
        buckets.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        facets.insert(group_field.to_owned(), buckets);
    }
    facets
}

pub(crate) fn rescue_tag_and_id_matches(
    index: &SqliteIndex,
    searched_kbs: &[String],
    qtext: &str,
) -> Result<(Vec<String>, Vec<String>), FesError> {
    if searched_kbs.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let needle = qtext.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let like_pat = format!("%{}%", escape_like_literal(&needle));
    let conn = index.connection();

    let tags = query_matching_tags(conn, searched_kbs, &like_pat)?;
    let ids = query_matching_ids(conn, searched_kbs, &like_pat)?;
    Ok((tags, ids))
}

fn query_matching_tags(
    conn: &rusqlite::Connection,
    searched_kbs: &[String],
    like_pat: &str,
) -> Result<Vec<String>, FesError> {
    let (kb_sql, mut args) = kb_in_clause(searched_kbs);
    args.push(SqlValue::Text(like_pat.to_owned()));
    let sql = format!(
        "SELECT DISTINCT item_text
         FROM idx_field_list
         WHERE {kb_sql} AND field = 'tags' AND LOWER(item_text) LIKE ? ESCAPE '\\'
         ORDER BY item_text ASC
         LIMIT 8"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| r.get::<_, String>(0))
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?);
    }
    Ok(out)
}

fn query_matching_ids(
    conn: &rusqlite::Connection,
    searched_kbs: &[String],
    like_pat: &str,
) -> Result<Vec<String>, FesError> {
    let (kb_sql, mut args) = kb_in_clause(searched_kbs);
    args.push(SqlValue::Text(like_pat.to_owned()));
    let sql = format!(
        "SELECT kb, id
         FROM idx_entry
         WHERE {kb_sql} AND LOWER(id) LIKE ? ESCAPE '\\'
         ORDER BY kb ASC, id ASC
         LIMIT 8"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let mut id_vec = Vec::new();
    for row in rows {
        let (kb, id) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        id_vec.push(format!("{kb}:{id}"));
    }
    Ok(id_vec)
}
