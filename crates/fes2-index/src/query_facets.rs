use crate::query_protocol::ProtocolWherePlan;
use crate::query_protocol_agg::{
    load_protocol_facet_map, parse_protocol_sort, sort_by_protocol, ProtocolSortTarget,
};
use crate::query_where::{entry_where_matches, CompiledWhere};
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FacetBucket, FesError, QueryRequest};
use rusqlite::params;
use std::cmp::Ordering;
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
        return Ok(false);
    };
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SortSpec {
    ScoreDesc,
    ScoreAsc,
    DateDesc,
    DateAsc,
    ImportanceDesc,
    ImportanceAsc,
    TitleAsc,
    TitleDesc,
    IdAsc,
    IdDesc,
    Protocol {
        target: ProtocolSortTarget,
        desc: bool,
    },
}

pub(crate) fn parse_sort_spec(raw: Option<&str>) -> Result<SortSpec, FesError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(SortSpec::ScoreDesc);
    };
    if let Some(proto) = parse_protocol_sort(s) {
        return proto.map(|(target, desc)| SortSpec::Protocol { target, desc });
    }
    match s.to_ascii_lowercase().as_str() {
        "score" | "score:desc" | "-score" | "desc:score" => Ok(SortSpec::ScoreDesc),
        "score:asc" | "asc:score" => Ok(SortSpec::ScoreAsc),
        "date" | "date:desc" | "-date" | "desc:date" => Ok(SortSpec::DateDesc),
        "date:asc" | "asc:date" => Ok(SortSpec::DateAsc),
        "importance" | "importance:desc" | "-importance" | "desc:importance" => {
            Ok(SortSpec::ImportanceDesc)
        }
        "importance:asc" | "asc:importance" => Ok(SortSpec::ImportanceAsc),
        "title" | "title:asc" | "asc:title" => Ok(SortSpec::TitleAsc),
        "title:desc" | "-title" | "desc:title" => Ok(SortSpec::TitleDesc),
        "id" | "id:asc" | "asc:id" => Ok(SortSpec::IdAsc),
        "id:desc" | "-id" | "desc:id" => Ok(SortSpec::IdDesc),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "unsupported sort '{s}'; expected score, date[:asc|:desc], importance[:asc|:desc], title[:asc|:desc], or id[:asc|:desc] (also -field, asc:field, desc:field)"
            ),
        )),
    }
}

pub(crate) fn sort_filtered_candidates(
    index: &SqliteIndex,
    searched: &[String],
    plan: &ProtocolWherePlan,
    spec: SortSpec,
    filtered: &mut [(CandidateRow, Option<fes2_model::EpistemicState>)],
) -> Result<(), FesError> {
    match spec {
        SortSpec::ScoreDesc => Ok(()),
        SortSpec::ScoreAsc => {
            filtered.sort_by(|(a, _), (b, _)| {
                cmp_opt_ord(a.score.map(OrdF64), b.score.map(OrdF64), false)
                    .then_with(|| a.kb.cmp(&b.kb))
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(())
        }
        SortSpec::DateDesc | SortSpec::DateAsc => {
            let map = load_scalar_sort_map(index, searched, "date")?;
            let desc = matches!(spec, SortSpec::DateDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let da = map
                    .get(&(a.kb.clone(), a.id.clone()))
                    .map(|(t, _)| t.as_str());
                let db = map
                    .get(&(b.kb.clone(), b.id.clone()))
                    .map(|(t, _)| t.as_str());
                cmp_opt_ord(da, db, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::ImportanceDesc | SortSpec::ImportanceAsc => {
            let map = load_scalar_sort_map(index, searched, "importance")?;
            let desc = matches!(spec, SortSpec::ImportanceDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let na = map.get(&(a.kb.clone(), a.id.clone())).and_then(|(t, n)| {
                    n.or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()))
                        .map(OrdF64)
                });
                let nb = map.get(&(b.kb.clone(), b.id.clone())).and_then(|(t, n)| {
                    n.or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()))
                        .map(OrdF64)
                });
                cmp_opt_ord(na, nb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::TitleAsc | SortSpec::TitleDesc => {
            let desc = matches!(spec, SortSpec::TitleDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let ord = a
                    .title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
                    .then_with(|| a.title.cmp(&b.title));
                let directed = if desc { ord.reverse() } else { ord };
                directed.then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::IdAsc | SortSpec::IdDesc => {
            let desc = matches!(spec, SortSpec::IdDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let ord = a.id.cmp(&b.id);
                let directed = if desc { ord.reverse() } else { ord };
                directed.then_with(|| a.kb.cmp(&b.kb))
            });
            Ok(())
        }
        SortSpec::Protocol { target, desc } => {
            sort_by_protocol(index, searched, plan, &target, desc, filtered)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OrdF64(pub(crate) f64);

impl PartialEq for OrdF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

pub(crate) fn cmp_opt_ord<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            if desc {
                y.cmp(&x)
            } else {
                x.cmp(&y)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub(crate) fn cmp_tie_break(a: &CandidateRow, b: &CandidateRow) -> Ordering {
    cmp_opt_ord(a.score.map(OrdF64), b.score.map(OrdF64), true)
        .then_with(|| a.kb.cmp(&b.kb))
        .then_with(|| a.id.cmp(&b.id))
}
