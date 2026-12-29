//! Relative Markdown links (`[text](../other.md)`) are graph edges like `[[wikilinks]]`: they show
//! up in `neighbors` both ways, resolve by path even when the target sets its own `id:`, and a
//! link to a file that does not exist is a `broken_link`.

use fes2_engine::Engine;
use fes2_model::{InitRequest, InitTemplate, LintRequest, NeighborsRequest, Outcome, Request};
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;
/// `(relation, id, resolved)` for each edge.
type Edges = Vec<(String, String, bool)>;

fn write(root: &Path, rel: &str, text: &str) -> TestResult {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

fn note(id: &str, body: &str) -> String {
    format!("---\nid: {id}\ntitle: {id}\ntype: note\n---\n{body}\n")
}

fn seeded() -> Result<(TempDir, Engine), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let eng = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("docs".into()),
        template: InitTemplate::Notes,
    }))?;
    write(
        &kb,
        "notes/a.md",
        &note(
            "a",
            concat!(
                "See [b](../ops/b.md), [c](c.md#part) and [the named one](../ops/named-file.md).\n",
                "Also [the readme](../README.md), [gone](missing.md) and `[code](code.md)`.\n",
                "\n```\n[fenced](fenced.md)\n```\n",
            ),
        ),
    )?;
    write(&kb, "ops/b.md", &note("b", "Target B."))?;
    write(&kb, "notes/c.md", &note("c", "## Part\nTarget C."))?;
    write(&kb, "ops/named-file.md", &note("bee", "Has its own id."))?;
    write(&kb, "README.md", "# Docs\n")?;
    Ok((tmp, eng))
}

fn neighbors(eng: &Engine, id: &str, direction: &str) -> Result<Edges, Box<dyn std::error::Error>> {
    let Outcome::Neighbors(out) = eng.execute(Request::Neighbors(NeighborsRequest {
        id: id.into(),
        direction: Some(direction.into()),
        ..NeighborsRequest::default()
    }))?
    else {
        return Err("expected neighbors".into());
    };
    let mut edges: Vec<_> = out
        .edges
        .into_iter()
        .map(|e| (e.relation, e.id, e.resolved))
        .collect();
    edges.sort();
    Ok(edges)
}

#[test]
fn relative_links_are_outgoing_edges_resolved_by_path() -> TestResult {
    let (_tmp, eng) = seeded()?;
    let out = neighbors(&eng, "a", "out")?;
    let resolved: Vec<_> = out
        .iter()
        .filter(|(rel, _, ok)| rel == "markdown_link" && *ok)
        .map(|(_, id, _)| id.as_str())
        .collect();
    assert_eq!(resolved, vec!["b", "bee", "c"], "edges: {out:?}");
    assert!(
        !out.iter()
            .any(|(_, id, _)| id.contains("code") || id.contains("fenced")),
        "links in code were indexed: {out:?}"
    );
    Ok(())
}

#[test]
fn the_target_sees_the_link_as_incoming() -> TestResult {
    let (_tmp, eng) = seeded()?;
    for target in ["b", "bee", "c"] {
        let incoming = neighbors(&eng, target, "in")?;
        assert!(
            incoming.iter().any(|(_, id, _)| id == "a"),
            "{target} should list a as incoming: {incoming:?}"
        );
    }
    Ok(())
}

#[test]
fn a_link_to_a_missing_file_is_broken_and_a_link_to_a_non_entry_file_is_not() -> TestResult {
    let (_tmp, eng) = seeded()?;
    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint".into());
    };
    let broken: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "broken_link")
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(broken.len(), 1, "broken: {broken:?}");
    assert!(broken[0].contains("missing.md"), "{broken:?}");
    Ok(())
}

fn plain_kb() -> Result<(TempDir, std::path::PathBuf, Engine), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let eng = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("docs".into()),
        template: InitTemplate::Notes,
    }))?;
    Ok((tmp, kb, eng))
}

#[test]
fn a_link_goes_to_the_file_at_its_path_not_an_entry_whose_id_matches_the_name() -> TestResult {
    let (_tmp, kb, eng) = plain_kb()?;
    write(&kb, "a.md", &note("a", "[x](foo.md)"))?;
    write(&kb, "foo.md", &note("foo-top", "The file the link names."))?;
    write(
        &kb,
        "archive/foo.md",
        &note("foo", "Shares the name, not the path."),
    )?;
    let out = neighbors(&eng, "a", "out")?;
    assert_eq!(out, vec![("markdown_link".into(), "foo-top".into(), true)]);
    assert!(neighbors(&eng, "foo-top", "in")?
        .iter()
        .any(|(_, id, _)| id == "a"));
    assert!(
        !neighbors(&eng, "foo", "in")?
            .iter()
            .any(|(_, id, _)| id == "a"),
        "the entry with the same name is not linked"
    );
    Ok(())
}

#[test]
fn a_link_to_a_missing_path_stays_unresolved_even_if_the_name_exists_elsewhere() -> TestResult {
    let (_tmp, kb, eng) = plain_kb()?;
    write(
        &kb,
        "a.md",
        &note("a", "[gone](sub/missing.md) [Case](B.md)"),
    )?;
    write(
        &kb,
        "other/missing.md",
        &note("missing", "Same name, other folder."),
    )?;
    write(&kb, "b.md", &note("b", "Lower-case file."))?;
    let out = neighbors(&eng, "a", "out")?;
    assert!(out.iter().all(|(_, _, resolved)| !resolved), "{out:?}");
    assert!(
        out.iter().any(|(_, id, _)| id == "sub/missing.md"),
        "{out:?}"
    );
    Ok(())
}

#[test]
fn links_out_of_the_kb_are_not_edges_and_are_not_checked() -> TestResult {
    let (tmp, kb, eng) = plain_kb()?;
    write(tmp.path(), "outside.md", "# Outside\n")?;
    write(
        &kb,
        "a.md",
        &note("a", "[up](../outside.md) [enc](..%2Fnowhere.md)"),
    )?;
    write(
        &kb,
        "outside.md",
        &note("outside", "Same name, inside the KB."),
    )?;
    assert_eq!(neighbors(&eng, "a", "out")?, Vec::new());
    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint".into());
    };
    assert!(
        !lint.findings.iter().any(|f| f.rule == "broken_link"),
        "{:?}",
        lint.findings
    );
    Ok(())
}

#[test]
fn a_folder_named_like_a_file_is_not_a_link_target() -> TestResult {
    let (_tmp, kb, eng) = plain_kb()?;
    write(&kb, "a.md", &note("a", "[dir](x.md)"))?;
    std::fs::create_dir_all(kb.join("x.md"))?;
    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint".into());
    };
    assert_eq!(
        lint.findings
            .iter()
            .filter(|f| f.rule == "broken_link")
            .count(),
        1,
        "{:?}",
        lint.findings
    );
    Ok(())
}

#[test]
fn graph_walks_follow_markdown_links_by_path() -> TestResult {
    use fes2_model::QueryRequest;
    let (_tmp, kb, eng) = plain_kb()?;
    write(&kb, "a.md", &note("a", "[b](b.md)"))?;
    write(&kb, "b.md", &note("b", "[c](deep/c.md)"))?;
    write(&kb, "deep/c.md", &note("c", "End."))?;
    let ids = |where_clause: &str| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let Outcome::Query(q) = eng.execute(Request::Query(QueryRequest {
            where_clauses: vec![fes2_model::WhereClause::parse_expr(where_clause)?],
            ..QueryRequest::default()
        }))?
        else {
            return Err("expected query".into());
        };
        let mut ids: Vec<String> = q.hits.into_iter().map(|h| h.id).collect();
        ids.sort();
        Ok(ids)
    };
    assert_eq!(
        ids("graph.reachable(markdown_link)=docs:a")?,
        vec!["b", "c"]
    );
    assert_eq!(
        ids("graph.upstream_of(markdown_link)=docs:c")?,
        vec!["a", "b"]
    );
    Ok(())
}
