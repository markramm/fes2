use fes2_engine::Engine;
use fes2_model::{LintRequest, Outcome};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn topology_lint_enforces_tree_dag_network_and_ignores_wikilink_cycles() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("topo-kb");
    std::fs::create_dir_all(&kb_dir)?;

    let kb_yaml = r#"version: 2
name: topo-kb
relations:
  parent_org: { inverse: child_orgs, topology: tree, parent: dst }
  prereq: { inverse: unlocks, topology: dag }
  partner: { inverse: partner_back, topology: network }
types:
  item:
    fields:
      parent_org: { type: ref_list, target_types: [item], inverse: child_orgs }
      prereq: { type: ref_list, target_types: [item], inverse: unlocks }
      partner: { type: ref_list, target_types: [item], inverse: partner_back }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;

    let files = [
        // tree multi-parent violation on t-child + network cycle on partner (allowed)
        ("t-p1.md", "---\nid: t-p1\ntitle: P1\ntype: item\npartner: [t-p2]\n---\n\nBody [[t-p2]].\n"),
        ("t-p2.md", "---\nid: t-p2\ntitle: P2\ntype: item\npartner: [t-p1]\n---\n\nBody [[t-p1]].\n"),
        ("t-child.md", "---\nid: t-child\ntitle: Child\ntype: item\nparent_org: [t-p1, t-p2]\n---\n\nTwo parents.\n"),
        // tree cycle (t-c1 <-> t-c2)
        ("t-c1.md", "---\nid: t-c1\ntitle: C1\ntype: item\nparent_org: [t-c2]\n---\n\nBody.\n"),
        ("t-c2.md", "---\nid: t-c2\ntitle: C2\ntype: item\nparent_org: [t-c1]\n---\n\nBody.\n"),
        // dag diamond (valid! multi-parent allowed on dag, zero error)
        ("d-root.md", "---\nid: d-root\ntitle: D Root\ntype: item\n---\n\nRoot.\n"),
        ("d-left.md", "---\nid: d-left\ntitle: D Left\ntype: item\nprereq: [d-root]\n---\n\nLeft.\n"),
        ("d-right.md", "---\nid: d-right\ntitle: D Right\ntype: item\nprereq: [d-root]\n---\n\nRight.\n"),
        ("d-join.md", "---\nid: d-join\ntitle: D Join\ntype: item\nprereq: [d-left, d-right]\n---\n\nDiamond.\n"),
        // dag cycle (d-cyc1 -> d-cyc2 -> d-cyc1) + untyped wikilink cycle on d-join <-> d-root
        ("d-cyc1.md", "---\nid: d-cyc1\ntitle: DC1\ntype: item\nprereq: [d-cyc2]\n---\n\nC1.\n"),
        ("d-cyc2.md", "---\nid: d-cyc2\ntitle: DC2\ntype: item\nprereq: [d-cyc1]\n---\n\nC2.\n"),
    ];
    for (name, body) in files {
        std::fs::write(kb_dir.join(name), body)?;
    }

    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint) = engine.execute(fes2_model::Request::Lint(LintRequest {
        rules: vec!["relation_topology".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint outcome".into());
    };

    assert_eq!(lint.error_count, 5, "findings: {:?}", lint.findings);
    let flagged_ids: Vec<&str> = lint
        .findings
        .iter()
        .filter_map(|f| f.id.as_deref())
        .collect();
    assert!(flagged_ids.contains(&"t-child"));
    assert!(flagged_ids.contains(&"t-c1") && flagged_ids.contains(&"t-c2"));
    assert!(flagged_ids.contains(&"d-cyc1") && flagged_ids.contains(&"d-cyc2"));
    assert!(!flagged_ids.contains(&"d-join"));
    assert!(!flagged_ids.contains(&"t-p1") && !flagged_ids.contains(&"t-p2"));
    Ok(())
}

#[test]
fn tree_parent_src_enforces_single_parent_and_allows_fanout() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("src-tree-kb");
    std::fs::create_dir_all(&kb_dir)?;

    let kb_yaml = r#"version: 2
name: src-tree-kb
relations:
  subsidiary: { inverse: parent_entity, topology: tree, parent: src }
types:
  org:
    fields:
      subsidiary: { type: ref_list, target_types: [org], inverse: parent_entity }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;

    let files = [
        // Valid fan-out: p1 -> [c1, c2] (each child has 1 parent)
        // Multi-parent violation: p1 -> [shared] and p2 -> [shared] (shared has 2 parents)
        (
            "p1.md",
            "---\nid: p1\ntitle: P1\ntype: org\nsubsidiary: [c1, c2, shared]\n---\n\nP1.\n",
        ),
        (
            "p2.md",
            "---\nid: p2\ntitle: P2\ntype: org\nsubsidiary: [shared]\n---\n\nP2.\n",
        ),
        ("c1.md", "---\nid: c1\ntitle: C1\ntype: org\n---\n\nC1.\n"),
        ("c2.md", "---\nid: c2\ntitle: C2\ntype: org\n---\n\nC2.\n"),
        (
            "shared.md",
            "---\nid: shared\ntitle: Shared\ntype: org\n---\n\nShared.\n",
        ),
    ];
    for (name, body) in files {
        std::fs::write(kb_dir.join(name), body)?;
    }

    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint) = engine.execute(fes2_model::Request::Lint(LintRequest {
        rules: vec!["relation_topology".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint outcome".into());
    };

    assert_eq!(lint.error_count, 1, "findings: {:?}", lint.findings);
    let f = &lint.findings[0];
    assert_eq!(f.id.as_deref(), Some("shared"));
    assert_eq!(f.rule, "relation_topology");
    assert!(f.message.contains("parent: src"));
    assert!(f.message.contains("allows at most 1 parent, found 2"));
    Ok(())
}

#[test]
fn self_loop_cycles_flagged_in_dag_and_tree_lint() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("self-loop-kb");
    std::fs::create_dir_all(&kb_dir)?;

    let kb_yaml = r#"version: 2
name: self-loop-kb
relations:
  dep: { inverse: dep_by, topology: dag }
  parent_org: { inverse: child_orgs, topology: tree, parent: dst }
types:
  node:
    fields:
      dep: { type: ref_list, target_types: [node], inverse: dep_by }
      parent_org: { type: ref, target_types: [node], inverse: child_orgs }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;
    std::fs::write(
        kb_dir.join("dag-self.md"),
        "---\nid: dag-self\ntitle: Dag Self\ntype: node\ndep: [dag-self]\n---\n\nSelf.\n",
    )?;
    std::fs::write(
        kb_dir.join("tree-self.md"),
        "---\nid: tree-self\ntitle: Tree Self\ntype: node\nparent_org: tree-self\n---\n\nSelf.\n",
    )?;

    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint) = engine.execute(fes2_model::Request::Lint(LintRequest {
        rules: vec!["relation_topology".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint outcome".into());
    };

    assert_eq!(lint.error_count, 2, "findings: {:?}", lint.findings);
    let dag_f = lint
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("dag-self"))
        .ok_or("missing dag-self finding")?;
    assert!(dag_f.message.contains("dag relation 'dep' contains cycle"));
    let tree_f = lint
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("tree-self"))
        .ok_or("missing tree-self finding")?;
    assert!(tree_f
        .message
        .contains("tree relation 'parent_org' contains cycle"));
    Ok(())
}
