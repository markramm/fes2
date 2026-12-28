//! Cosine search over stored passage vectors. The query's SQL filters run first, so the vectors of
//! entries that cannot match are never loaded.

use crate::query::sql::SqlFilterPlan;
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use crate::vector::chunker::dot_product_le_bytes;
use crate::vector::store::{verify_stored_vector_dimensions, SemanticEntryHit};
use fes2_model::{ErrorCode, FesError};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::HashMap;

/// Pre-filtered cosine vector scan returning `(ranked_hits, chunk_blobs_loaded)`.
/// When `sql_plan` is provided, SQLite filters `idx_entry` first (`CROSS JOIN idx_vec_chunk`)
/// so `vec_blob` payloads for non-matching entries are never loaded into Rust.
pub(crate) fn search_cosine_chunks_with_plan(
    index: &SqliteIndex,
    searched_kbs: &[String],
    sql_plan: Option<&SqlFilterPlan>,
    model_id: &str,
    query_vec: &[f32],
) -> Result<(Vec<SemanticEntryHit>, usize), FesError> {
    if searched_kbs.is_empty() || query_vec.is_empty() {
        return Ok((Vec::new(), 0));
    }
    verify_stored_vector_dimensions(index, searched_kbs, model_id, query_vec.len())?;
    let (sql, args) = build_cosine_scan_query(searched_kbs, sql_plan, model_id);

    let conn = index.connection();
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(sql_err)?;

    let mut blobs_loaded = 0usize;
    let mut best_by_entry: HashMap<i64, SemanticEntryHit> = HashMap::new();
    for row in rows {
        let (entry_rowid, c_start, c_end, blob, stored_dim, kb) = row.map_err(sql_err)?;
        blobs_loaded += 1;
        let Some(cos_sim) = dot_product_le_bytes(query_vec, &blob) else {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "vector blob length mismatch in KB '{kb}': stored dim={stored_dim} ({} bytes) != expected dim={} ({} bytes) for model '{model_id}'",
                    blob.len(),
                    query_vec.len(),
                    query_vec.len() * 4
                ),
            )
            .with_suggestion(
                "Rebuild cached embeddings with `fes sync --embed` to regenerate vectors for the active model.",
            ));
        };
        let char_start = usize::try_from(c_start).unwrap_or(0);
        let char_end = usize::try_from(c_end).unwrap_or(0);
        best_by_entry
            .entry(entry_rowid)
            .and_modify(|cur| {
                cur.chunk_count += 1;
                if cos_sim > cur.cos_sim {
                    cur.cos_sim = cos_sim;
                    cur.char_start = char_start;
                    cur.char_end = char_end;
                }
            })
            .or_insert(SemanticEntryHit {
                kb,
                entry_rowid,
                cos_sim,
                char_start,
                char_end,
                chunk_count: 1,
            });
    }

    let mut ranked: Vec<SemanticEntryHit> = best_by_entry.into_values().collect();
    ranked.sort_by(|a, b| {
        b.cos_sim
            .total_cmp(&a.cos_sim)
            .then_with(|| a.entry_rowid.cmp(&b.entry_rowid))
    });
    Ok((ranked, blobs_loaded))
}

fn build_cosine_scan_query(
    searched_kbs: &[String],
    sql_plan: Option<&SqlFilterPlan>,
    model_id: &str,
) -> (String, Vec<SqlValue>) {
    match sql_plan {
        Some(plan) => {
            let cte = plan.cte_prefix();
            let where_sql = plan.where_sql();
            let query_sql = format!(
                "{cte}
                 SELECT e.entry_rowid, v.char_start, v.char_end, v.vec_blob, v.dim, e.kb
                 FROM idx_entry e
                 CROSS JOIN idx_vec_chunk v
                   ON v.kb = e.kb AND v.id = e.id AND v.content_hash = e.content_hash
                 WHERE ({where_sql}) AND v.model_id = ?"
            );
            let mut bind = plan.combined_args();
            bind.push(SqlValue::Text(model_id.to_owned()));
            (query_sql, bind)
        }
        None => {
            let ph = vec!["?"; searched_kbs.len()].join(", ");
            let query_sql = format!(
                "SELECT e.entry_rowid, v.char_start, v.char_end, v.vec_blob, v.dim, e.kb
                 FROM idx_vec_chunk v
                 JOIN idx_entry e
                   ON e.kb = v.kb AND e.id = v.id AND e.content_hash = v.content_hash
                 WHERE v.model_id = ? AND e.kb IN ({ph})"
            );
            let mut bind = Vec::with_capacity(1 + searched_kbs.len());
            bind.push(SqlValue::Text(model_id.to_owned()));
            for kb in searched_kbs {
                bind.push(SqlValue::Text(kb.clone()));
            }
            (query_sql, bind)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::search_cosine_chunks_with_plan;
    use crate::query::protocol::partition_where_clauses;
    use crate::query::sql::SqlFilterPlan;
    use crate::query::where_clause::compile_where_clauses;
    use crate::schema::sql::SqliteIndex;
    use crate::sync::KbDiskSource;
    use crate::vector::embed::{Embedder, HashEmbedder};
    use crate::vector::store::sync_kb_embeddings;
    use fes2_model::{
        render_init_kb_yaml, InitTemplate, KbSchema, QueryRequest, ReadScope, WhereClause,
        WhereOperator,
    };
    use fes2_patch::{create_entry_markdown, NewEntrySpec};
    use serde_json::json;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn prefiltered_vector_scan_loads_only_sql_plan_matching_blobs(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("vecs", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
        let schema = KbSchema::parse_yaml(&kb_yaml)?;

        for i in 0..40usize {
            let is_match = i < 3;
            let etype = if is_match { "claim" } else { "note" };
            let status = if is_match { "open" } else { "archived" };
            let mut fields = BTreeMap::new();
            fields.insert("status".to_owned(), json!(status));
            let id = format!("doc-{i:02}");
            std::fs::write(
                root.join(format!("{id}.md")),
                create_entry_markdown(&NewEntrySpec {
                    id: &id,
                    title: &format!("Catalyst Study {i}"),
                    entry_type: etype,
                    summary: None,
                    tags: &[],
                    fields: &fields,
                    body: &format!("Cobalt nickel catalyst kinetics experiment {i}."),
                }),
            )?;
        }

        let mut idx = SqliteIndex::open_in_memory()?;
        idx.sync_kb(&KbDiskSource {
            kb_name: "vecs",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        })?;
        let emb = HashEmbedder::default();
        let sync_stats = sync_kb_embeddings(&mut idx, &["vecs".to_owned()], &emb)?;
        assert_eq!(sync_stats.entries_embedded, 40);

        let scope = ReadScope::from_kbs(["vecs"]);
        let searched = vec!["vecs".to_owned()];
        let q_vec = emb.embed_query("cobalt catalyst kinetics")?;

        let (_, unfiltered_blobs) =
            search_cosine_chunks_with_plan(&idx, &searched, None, emb.model_id(), &q_vec)?;
        assert_eq!(unfiltered_blobs, 40);

        let req = QueryRequest {
            entry_types: vec!["claim".to_owned()],
            where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "open")],
            ..QueryRequest::default()
        };
        let (plain, proto) = partition_where_clauses(&req.where_clauses, &idx, &scope, None)?;
        let compiled = compile_where_clauses(&plain)?;
        let plan = SqlFilterPlan::build_at_now(&scope, &searched, &req, &compiled, &proto, 0)?;

        let (hits, filtered_blobs) =
            search_cosine_chunks_with_plan(&idx, &searched, Some(&plan), emb.model_id(), &q_vec)?;
        assert_eq!(filtered_blobs, 3);
        assert_eq!(hits.len(), 3);

        let empty_req = QueryRequest {
            where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "nonexistent")],
            ..QueryRequest::default()
        };
        let (plain0, proto0) =
            partition_where_clauses(&empty_req.where_clauses, &idx, &scope, None)?;
        let compiled0 = compile_where_clauses(&plain0)?;
        let plan0 =
            SqlFilterPlan::build_at_now(&scope, &searched, &empty_req, &compiled0, &proto0, 0)?;
        let (hits0, blobs0) =
            search_cosine_chunks_with_plan(&idx, &searched, Some(&plan0), emb.model_id(), &q_vec)?;
        assert_eq!(blobs0, 0);
        assert!(hits0.is_empty());
        Ok(())
    }
}
