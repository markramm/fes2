use fes2_model::{ErrorCode, KbSchema, RelationTopology, TreeParent, WhereClause, WhereOperator};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn parses_parenthesized_graph_targets_and_topology_schema() -> TestResult {
    let ok_targets = [
        (
            "graph.descendants_of(parent_org)=corp:holding-co",
            "graph.descendants_of(parent_org)",
            WhereOperator::Eq,
            "corp:holding-co",
        ),
        (
            "graph.reachable(owns,controls)=corp:a",
            "graph.reachable(owns,controls)",
            WhereOperator::Eq,
            "corp:a",
        ),
        (
            "graph.reachable(owns, controls)=corp:a",
            "graph.reachable(owns, controls)",
            WhereOperator::Eq,
            "corp:a",
        ),
        (
            "graph.cycles(depends_on)=true",
            "graph.cycles(depends_on)",
            WhereOperator::Eq,
            "true",
        ),
        (
            "graph.via.temporal.overlaps=2025",
            "graph.via.temporal.overlaps",
            WhereOperator::Eq,
            "2025",
        ),
    ];
    for (expr, target, op, val) in ok_targets {
        let parsed = WhereClause::parse_expr(expr)?;
        assert_eq!(parsed, WhereClause::new(target, op, val));
    }

    for bad in [
        "graph.reachable()=a",
        "graph.reachable(owns=a",
        "graph.reachable(owns)extra=a",
        "graph.reachable(owns,)=a",
        "graph.reachable(owns, )=a",
    ] {
        let err = WhereClause::parse_expr(bad)
            .err()
            .ok_or_else(|| format!("expected err for {bad}"))?;
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad={bad}");
    }

    let ok_yaml = concat!(
        "version: 2\nname: topo\nrelations:\n",
        "  parent_org: { inverse: child_orgs, topology: tree, parent: dst }\n",
        "  depends_on: { inverse: depended_on_by, topology: dag }\n",
        "  ally_of: { inverse: ally_of }\n",
    );
    let schema = KbSchema::parse_yaml(ok_yaml)?;
    assert_eq!(
        schema.relations["parent_org"].effective_topology("parent_org"),
        RelationTopology::Tree
    );
    assert_eq!(schema.relations["parent_org"].parent, Some(TreeParent::Dst));
    assert_eq!(
        schema.relations["depends_on"].effective_topology("depends_on"),
        RelationTopology::Dag
    );
    assert_eq!(
        schema.relations["ally_of"].effective_topology("ally_of"),
        RelationTopology::Symmetric
    );

    let missing_parent = "version: 2\nname: t\nrelations:\n  p: { inverse: c, topology: tree }\n";
    assert!(KbSchema::parse_yaml(missing_parent).is_err());

    let parent_on_dag =
        "version: 2\nname: t\nrelations:\n  p: { inverse: c, topology: dag, parent: dst }\n";
    assert!(KbSchema::parse_yaml(parent_on_dag).is_err());
    Ok(())
}
