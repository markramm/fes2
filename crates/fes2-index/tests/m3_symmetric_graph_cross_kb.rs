use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn query_ids(
    idx: &SqliteIndex,
    scope: &ReadScope,
    exprs: &[&str],
) -> Result<Vec<String>, fes2_model::FesError> {
    let clauses = exprs
        .iter()
        .map(|s| WhereClause::parse_expr(s))
        .collect::<Result<Vec<_>, _>>()?;
    let out: QueryOutcome = QueryPlanner::default().execute_query(
        idx,
        "lib",
        scope,
        &QueryRequest {
            where_clauses: clauses,
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

#[test]
fn cross_kb_same_relation_name_respects_each_kb_topology() -> TestResult {
    let tmp = TempDir::new()?;
    let a_dir = tmp.path().join("kb_a");
    let b_dir = tmp.path().join("kb_b");
    std::fs::create_dir_all(&a_dir)?;
    std::fs::create_dir_all(&b_dir)?;

    let a_y = r#"version: 2
name: kb_a
relations:
  link_rel: { inverse: link_rel }
types:
  item:
    fields:
      link_rel: { type: ref_list, target_types: [item], inverse: link_rel }
"#;
    let b_y = r#"version: 2
name: kb_b
relations:
  link_rel: { inverse: linked_from, topology: dag }
types:
  item:
    fields:
      link_rel: { type: ref_list, target_types: [item], inverse: linked_from }
"#;
    std::fs::write(a_dir.join("kb.yaml"), a_y)?;
    std::fs::write(b_dir.join("kb.yaml"), b_y)?;
    std::fs::write(
        a_dir.join("a1.md"),
        "---\nid: a1\ntitle: A1\ntype: item\nlink_rel: [a2]\n---\n\nA1.\n",
    )?;
    std::fs::write(
        a_dir.join("a2.md"),
        "---\nid: a2\ntitle: A2\ntype: item\n---\n\nA2.\n",
    )?;
    std::fs::write(
        b_dir.join("b1.md"),
        "---\nid: b1\ntitle: B1\ntype: item\nlink_rel: [b2]\n---\n\nB1.\n",
    )?;
    std::fs::write(
        b_dir.join("b2.md"),
        "---\nid: b2\ntitle: B2\ntype: item\n---\n\nB2.\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "kb_a",
        root_dir: &a_dir,
        schema: &KbSchema::parse_yaml(a_y)?,
        schema_raw: a_y,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "kb_b",
        root_dir: &b_dir,
        schema: &KbSchema::parse_yaml(b_y)?,
        schema_raw: b_y,
    })?;

    let scope = ReadScope::from_kbs(["kb_a", "kb_b"]);
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(link_rel)=kb_a:a2"])?,
        ["a1"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(link_rel)=kb_b:b2"])?,
        Vec::<String>::new()
    );
    Ok(())
}

const KB_SYM_YAML: &str = r#"version: 2
name: kb_sym
relations:
  rel: { inverse: rel }
  f1: { inverse: f1_inv }
  f2: { inverse: f2_inv }
types:
  item:
    fields:
      rel: { type: ref_list, target_types: [item, "kb_dag:item", "kb_plain:item"], inverse: rel }
  bridge:
    protocols:
      connective: { from: f1, to: f2, relation: rel }
    fields:
      f1: { type: ref, target_types: ["kb_dag:item"], inverse: f1_inv }
      f2: { type: ref, target_types: ["kb_dag:item"], inverse: f2_inv }
"#;

const KB_DAG_YAML: &str = r#"version: 2
name: kb_dag
relations:
  rel: { inverse: rel_from, topology: dag }
  f1: { inverse: f1_inv }
  f2: { inverse: f2_inv }
types:
  item:
    fields:
      rel: { type: ref_list, target_types: [item, "kb_sym:item"], inverse: rel_from }
  bridge:
    protocols:
      connective: { from: f1, to: f2, relation: rel }
    fields:
      f1: { type: ref, target_types: ["kb_sym:item"], inverse: f1_inv }
      f2: { type: ref, target_types: ["kb_sym:item"], inverse: f2_inv }
"#;

const KB_PLAIN_YAML: &str = r#"version: 2
name: kb_plain
relations:
  f1: { inverse: f1_inv }
  f2: { inverse: f2_inv }
types:
  item:
    fields:
      plain_to: { type: ref_list, target_types: [item] }
  bridge:
    protocols:
      connective: { from: f1, to: f2, relation: rel }
    fields:
      f1: { type: ref, target_types: [item, "kb_sym:item"], inverse: f1_inv }
      f2: { type: ref, target_types: [item, "kb_sym:item"], inverse: f2_inv }
"#;

fn setup_cross_kb_precedence_fixture() -> TestResult<(TempDir, SqliteIndex)> {
    let tmp = TempDir::new()?;
    let schemas = [
        ("kb_sym", KB_SYM_YAML),
        ("kb_dag", KB_DAG_YAML),
        ("kb_plain", KB_PLAIN_YAML),
    ];
    let entries: &[(&str, &str, &str)] = &[
        (
            "kb_sym",
            "s1.md",
            "---\nid: s1\ntitle: S1\ntype: item\n---\n",
        ),
        (
            "kb_sym",
            "s2.md",
            "---\nid: s2\ntitle: S2\ntype: item\n---\n",
        ),
        (
            "kb_sym",
            "b_sym.md",
            "---\nid: b_sym\ntitle: BS\ntype: bridge\nf1: \"kb_dag:d1\"\nf2: \"kb_dag:d2\"\n---\n",
        ),
        (
            "kb_dag",
            "d1.md",
            "---\nid: d1\ntitle: D1\ntype: item\n---\n",
        ),
        (
            "kb_dag",
            "d2.md",
            "---\nid: d2\ntitle: D2\ntype: item\n---\n",
        ),
        (
            "kb_dag",
            "b_dag.md",
            "---\nid: b_dag\ntitle: BD\ntype: bridge\nf1: \"kb_sym:s1\"\nf2: \"kb_sym:s2\"\n---\n",
        ),
        (
            "kb_plain",
            "p1.md",
            "---\nid: p1\ntitle: P1\ntype: item\n---\n",
        ),
        (
            "kb_plain",
            "p2.md",
            "---\nid: p2\ntitle: P2\ntype: item\n---\n",
        ),
        (
            "kb_plain",
            "b_plain.md",
            "---\nid: b_plain\ntitle: BP\ntype: bridge\nf1: p1\nf2: p2\n---\n",
        ),
        (
            "kb_plain",
            "b_to_sym.md",
            "---\nid: b_to_sym\ntitle: BTS\ntype: bridge\nf1: p1\nf2: \"kb_sym:s1\"\n---\n",
        ),
    ];
    let mut idx = SqliteIndex::open_in_memory()?;
    for (kb, yaml) in schemas {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("kb.yaml"), yaml)?;
        for (_, file, body) in entries.iter().filter(|(k, _, _)| *k == kb) {
            std::fs::write(dir.join(file), body)?;
        }
        idx.sync_kb(&KbDiskSource {
            kb_name: kb,
            root_dir: &dir,
            schema: &KbSchema::parse_yaml(yaml)?,
            schema_raw: yaml,
        })?;
    }
    Ok((tmp, idx))
}

#[test]
fn cross_kb_non_leakage_and_via_src_dst_precedence() -> TestResult {
    let (_tmp, idx) = setup_cross_kb_precedence_fixture()?;
    let scope = ReadScope::from_kbs(["kb_sym", "kb_dag", "kb_plain"]);
    // kb_plain undeclared `rel` connective between plain nodes does NOT leak symmetry from kb_sym.
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(rel)=kb_plain:p2"])?,
        Vec::<String>::new()
    );
    // via_kb=kb_sym overrides src_kb=kb_dag -> symmetric (`d2 -> d1`).
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(rel)=kb_dag:d2"])?,
        ["d1"]
    );
    // via_kb=kb_dag overrides src_kb=kb_sym -> directed (`s2` cannot reach `s1` via b_dag).
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(rel)=kb_sym:s2"])?,
        Vec::<String>::new()
    );
    // dst_kb=kb_sym fallback when neither via_kb nor src_kb (`kb_plain`) declares `rel` -> symmetric (`s1 -> p1 -> p2`).
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(rel)=kb_sym:s1"])?,
        ["p1", "p2", "s2"]
    );
    Ok(())
}
