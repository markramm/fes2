use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FacetBucket, FesError, QueryRequest};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct CandidateRow {
    pub entry_rowid: i64,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub rel_path: String,
    pub content_hash: String,
    pub summary: Option<String>,
    pub score: Option<f64>,
    pub fts_expr: Option<String>,
}

pub(crate) type CustomFacetMap = BTreeMap<(String, String), Vec<String>>;

pub(crate) fn passes_structural_filters(
    index: &SqliteIndex,
    cand: &CandidateRow,
    req: &QueryRequest,
) -> Result<bool, FesError> {
    if let Some(t) = &req.entry_type {
        if &cand.entry_type != t {
            return Ok(false);
        }
    }
    if let Some(tag) = &req.tag {
        if !entry_field_matches(index, &cand.kb, &cand.id, "tags", tag)? {
            return Ok(false);
        }
    }
    for (field, expected) in &req.where_clauses {
        if !entry_field_matches(index, &cand.kb, &cand.id, field, expected)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn entry_field_matches(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    field: &str,
    expected: &str,
) -> Result<bool, FesError> {
    let conn = index.connection();
    let scalar_hit = conn
        .query_row(
            "SELECT 1 FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = ?3 AND val_text = ?4",
            params![kb, id, field, expected],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if scalar_hit {
        return Ok(true);
    }
    let list_hit = conn
        .query_row(
            "SELECT 1 FROM idx_field_list WHERE kb = ?1 AND id = ?2 AND field = ?3 AND item_text = ?4",
            params![kb, id, field, expected],
            |_| Ok(true),
        )
        .unwrap_or(false);
    Ok(list_hit)
}

pub(crate) fn load_custom_facet_map(
    index: &SqliteIndex,
    searched_kbs: &[String],
    field: &str,
) -> Result<CustomFacetMap, FesError> {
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
        let label = serde_json::to_value(ep_state)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        return vec![label];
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
