use crate::query_protocol_agg::load_protocol_facet_map;
use crate::query_where::{entry_where_matches, CompiledWhere};
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FacetBucket, FesError, QueryRequest};
use fes2_protocols::parse_temporal_bounds;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) use crate::query_sort::{
    cmp_opt_ord, cmp_tie_break, parse_sort_spec, sort_filtered_candidates, CandidateRow, OrdF64,
};

pub(crate) type CustomFacetMap = BTreeMap<(String, String), Vec<String>>;
pub(crate) type ScalarSortMap = BTreeMap<(String, String), (String, Option<f64>)>;

pub(crate) fn passes_structural_filters(
    index: &SqliteIndex,
    cand: &CandidateRow,
    req: &QueryRequest,
    compiled_where: &[CompiledWhere],
) -> Result<bool, FesError> {
    if !matches_entry_types(&cand.entry_type, req) {
        return Ok(false);
    }
    if !matches_tags(index, &cand.kb, &cand.id, req)? {
        return Ok(false);
    }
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
    if (since.is_some() || until.is_some())
        && !entry_date_in_range(index, &cand.kb, &cand.id, since, until)?
    {
        return Ok(false);
    }
    for clause in compiled_where {
        if !entry_where_matches(index, cand, clause)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_entry_types(entry_type: &str, req: &QueryRequest) -> bool {
    let mut has_filter = false;
    if let Some(t) = req
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        has_filter = true;
        if entry_type == t {
            return true;
        }
    }
    for t in &req.entry_types {
        let trimmed = t.trim();
        if trimmed.is_empty() {
            continue;
        }
        has_filter = true;
        if entry_type == trimmed {
            return true;
        }
    }
    !has_filter
}

fn matches_tags(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    req: &QueryRequest,
) -> Result<bool, FesError> {
    let mut wanted: Vec<&str> = Vec::new();
    if let Some(tag) = req.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        wanted.push(tag);
    }
    for tag in &req.tags {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            wanted.push(trimmed);
        }
    }
    if wanted.is_empty() {
        return Ok(true);
    }
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT item_text FROM idx_field_list WHERE kb = ?1 AND id = ?2 AND field = 'tags'",
        )
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let rows = stmt
        .query_map(params![kb, id], |r| r.get::<_, String>(0))
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    for row in rows {
        let item = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if wanted.iter().any(|w| *w == item) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn entry_date_in_range(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    since: Option<&str>,
    until: Option<&str>,
) -> Result<bool, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT val_text FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = 'date'",
        )
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let date_val: Option<String> = match stmt.query_row(params![kb, id], |r| r.get(0)) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(FesError::new(ErrorCode::IndexError, e.to_string())),
    };
    let Some(date_str) = date_val else {
        return entry_temporal_in_range(index, kb, id, since, until);
    };
    if let Some((entry_start, entry_end_excl, _)) = parse_temporal_bounds(&date_str) {
        if let Some(s) = since {
            if let Some((s_start, _, _)) = parse_temporal_bounds(s) {
                if entry_end_excl <= s_start {
                    return Ok(false);
                }
            } else if date_str.as_str() < s {
                return Ok(false);
            }
        }
        if let Some(u) = until {
            if let Some((_, u_end_excl, _)) = parse_temporal_bounds(u) {
                if entry_start >= u_end_excl {
                    return Ok(false);
                }
            } else if date_str.as_str() > u {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let Some(s) = since {
        if date_str.as_str() < s {
            return Ok(false);
        }
    }
    if let Some(u) = until {
        if date_str.as_str() > u {
            return Ok(false);
        }
    }
    Ok(true)
}

fn entry_temporal_in_range(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    since: Option<&str>,
    until: Option<&str>,
) -> Result<bool, FesError> {
    let since_s = match since {
        Some(s) => match parse_temporal_bounds(s) {
            Some((start, _, _)) => start,
            None => return Ok(false),
        },
        None => i64::MIN,
    };
    let until_excl_s = match until {
        Some(u) => match parse_temporal_bounds(u) {
            Some((_, end_excl, _)) => end_excl,
            None => return Ok(false),
        },
        None => i64::MAX,
    };
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT 1 FROM idx_temporal WHERE kb = ?1 AND id = ?2 AND start_s < ?3 AND end_excl_s > ?4 LIMIT 1",
        )
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    match stmt.query_row(params![kb, id, until_excl_s, since_s], |_| Ok(true)) {
        Ok(_) => Ok(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        Err(e) => Err(FesError::new(ErrorCode::IndexError, e.to_string())),
    }
}

pub(crate) fn load_scalar_sort_map(
    index: &SqliteIndex,
    searched_kbs: &[String],
    field: &str,
) -> Result<ScalarSortMap, FesError> {
    let conn = index.connection();
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    let mut out = BTreeMap::new();
    let (sql, single_kb) = if searched_kbs.len() == 1 {
        (
            "SELECT kb, id, val_text, val_num FROM idx_field_scalar WHERE kb = ?1 AND field = ?2",
            Some(searched_kbs[0].as_str()),
        )
    } else {
        (
            "SELECT kb, id, val_text, val_num FROM idx_field_scalar WHERE field = ?1",
            None,
        )
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let mapper = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<f64>>(3)?,
        ))
    };
    let rows = if let Some(kb_only) = single_kb {
        stmt.query_map(params![kb_only, field], mapper)
    } else {
        stmt.query_map(params![field], mapper)
    }
    .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;

    for row in rows {
        let (kb, id, val_text, val_num) =
            row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if single_kb.is_some() || searched_set.contains(kb.as_str()) {
            out.insert((kb, id), (val_text, val_num));
        }
    }
    Ok(out)
}

pub(crate) fn load_custom_facet_map(
    index: &SqliteIndex,
    searched_kbs: &[String],
    field: &str,
) -> Result<CustomFacetMap, FesError> {
    if let Some(proto_map) = load_protocol_facet_map(index, searched_kbs, field)? {
        return Ok(proto_map);
    }
    let conn = index.connection();
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    let mut map: CustomFacetMap = BTreeMap::new();
    if searched_kbs.len() == 1 {
        let kb_only = &searched_kbs[0];
        collect_facet_rows(
            conn,
            "SELECT kb, id, val_text FROM idx_field_scalar WHERE kb = ?1 AND field = ?2",
            params![kb_only, field],
            &searched_set,
            &mut map,
        )?;
        collect_facet_rows(
            conn,
            "SELECT kb, id, item_text FROM idx_field_list WHERE kb = ?1 AND field = ?2",
            params![kb_only, field],
            &searched_set,
            &mut map,
        )?;
    } else {
        collect_facet_rows(
            conn,
            "SELECT kb, id, val_text FROM idx_field_scalar WHERE field = ?1",
            params![field],
            &searched_set,
            &mut map,
        )?;
        collect_facet_rows(
            conn,
            "SELECT kb, id, item_text FROM idx_field_list WHERE field = ?1",
            params![field],
            &searched_set,
            &mut map,
        )?;
    }
    Ok(map)
}

fn collect_facet_rows<P: rusqlite::Params>(
    conn: &rusqlite::Connection,
    sql: &str,
    p: P,
    searched_set: &BTreeSet<&str>,
    map: &mut CustomFacetMap,
) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    for row in stmt
        .query_map(p, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
    {
        let (kb, id, val) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if searched_set.contains(kb.as_str()) {
            map.entry((kb, id)).or_default().push(val);
        }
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
    if let Some(vals) =
        facet_lookup.and_then(|m| m.get(&(cand.kb.clone(), cand.id.clone())).cloned())
    {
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
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    let needle = qtext.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let like_pat = format!("%{needle}%");
    let conn = index.connection();
    let single_kb = (searched_kbs.len() == 1).then(|| searched_kbs[0].as_str());

    let tag_set = query_matching_tags(conn, single_kb, &like_pat, &searched_set)?;
    let id_vec = query_matching_ids(conn, single_kb, &like_pat, &searched_set)?;
    Ok((tag_set.into_iter().take(8).collect(), id_vec))
}

fn query_matching_tags(
    conn: &rusqlite::Connection,
    single_kb: Option<&str>,
    like_pat: &str,
    searched_set: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, FesError> {
    let mut tag_set = BTreeSet::new();
    if let Some(kb_only) = single_kb {
        let mut s_tags = conn
            .prepare("SELECT DISTINCT item_text FROM idx_field_list WHERE kb = ?1 AND field = 'tags' AND LOWER(item_text) LIKE ?2 LIMIT 8")
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        for row in s_tags
            .query_map(params![kb_only, like_pat], |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        {
            tag_set.insert(row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?);
        }
    } else {
        let mut s_tags = conn
            .prepare("SELECT DISTINCT kb, item_text FROM idx_field_list WHERE field = 'tags' AND LOWER(item_text) LIKE ?1")
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        for row in s_tags
            .query_map(params![like_pat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        {
            let (kb, tag) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            if searched_set.contains(kb.as_str()) {
                tag_set.insert(tag);
            }
        }
    }
    Ok(tag_set)
}

fn query_matching_ids(
    conn: &rusqlite::Connection,
    single_kb: Option<&str>,
    like_pat: &str,
    searched_set: &BTreeSet<&str>,
) -> Result<Vec<String>, FesError> {
    let mut id_vec = Vec::new();
    if let Some(kb_only) = single_kb {
        let mut s_ids = conn
            .prepare(
                "SELECT id FROM idx_entry WHERE kb = ?1 AND LOWER(id) LIKE ?2 ORDER BY id LIMIT 8",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        for row in s_ids
            .query_map(params![kb_only, like_pat], |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        {
            let id = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            id_vec.push(format!("{kb_only}:{id}"));
        }
    } else {
        let mut s_ids = conn
            .prepare("SELECT kb, id FROM idx_entry WHERE LOWER(id) LIKE ?1 ORDER BY kb, id LIMIT 8")
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        for row in s_ids
            .query_map(params![like_pat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        {
            let (kb, id) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            if searched_set.contains(kb.as_str()) {
                id_vec.push(format!("{kb}:{id}"));
            }
        }
    }
    Ok(id_vec)
}
