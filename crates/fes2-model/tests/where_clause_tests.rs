use fes2_model::{ErrorCode, WhereClause, WhereOperator};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn serde_object_supports_symbolic_aliases_and_snake_case() -> TestResult {
    let cases = [
        (
            r#"{"target":"status","op":"=","value":"done"}"#,
            "status",
            WhereOperator::Eq,
            "done",
        ),
        (
            r#"{"target":"status","op":"!=","value":"old"}"#,
            "status",
            WhereOperator::Ne,
            "old",
        ),
        (
            r#"{"target":"n","op":"<","value":"5"}"#,
            "n",
            WhereOperator::Lt,
            "5",
        ),
        (
            r#"{"target":"n","op":"<=","value":"5"}"#,
            "n",
            WhereOperator::Lte,
            "5",
        ),
        (
            r#"{"target":"n","op":">","value":"5"}"#,
            "n",
            WhereOperator::Gt,
            "5",
        ),
        (
            r#"{"target":"n","op":">=","value":"5"}"#,
            "n",
            WhereOperator::Gte,
            "5",
        ),
        (
            r#"{"target":"n","op":"eq","value":"5"}"#,
            "n",
            WhereOperator::Eq,
            "5",
        ),
        (
            r#"{"target":"n","op":"ne","value":"5"}"#,
            "n",
            WhereOperator::Ne,
            "5",
        ),
        (
            r#"{"target":"n","op":"lt","value":"5"}"#,
            "n",
            WhereOperator::Lt,
            "5",
        ),
        (
            r#"{"target":"n","op":"lte","value":"5"}"#,
            "n",
            WhereOperator::Lte,
            "5",
        ),
        (
            r#"{"target":"n","op":"gt","value":"5"}"#,
            "n",
            WhereOperator::Gt,
            "5",
        ),
        (
            r#"{"target":"n","op":"gte","value":"5"}"#,
            "n",
            WhereOperator::Gte,
            "5",
        ),
        (
            r#"{"target":"tags","op":"in","value":"a,b"}"#,
            "tags",
            WhereOperator::In,
            "a,b",
        ),
    ];
    assert_serde_cases(&cases)
}

#[test]
fn serde_object_supports_protocol_sugar_and_rejects_bad_targets() -> TestResult {
    let cases = [
        (
            r#"{"target":"locatable","op":"within","value":"35.6,139.7,10km"}"#,
            "locatable",
            WhereOperator::Within,
            "35.6,139.7,10km",
        ),
        (
            r#"{"target":"temporal","op":"overlaps","value":"2025"}"#,
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            r#"{"target":"temporal.overlaps","op":"=","value":"2025-01..2025-06"}"#,
            "temporal",
            WhereOperator::Overlaps,
            "2025-01..2025-06",
        ),
        (
            r#"{"target":"locatable.hq.within","op":"eq","value":"40.7,-74.0,5km"}"#,
            "locatable.hq",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
        (
            r#"{"target":"temporal.overlaps","op":"overlaps","value":"2025-01..2025-06"}"#,
            "temporal",
            WhereOperator::Overlaps,
            "2025-01..2025-06",
        ),
        (
            r#"{"target":"temporal.award.overlaps","op":"overlaps","value":"2024..2025"}"#,
            "temporal.award",
            WhereOperator::Overlaps,
            "2024..2025",
        ),
        (
            r#"{"target":"locatable.within","op":"within","value":"35.6,139.7,10km"}"#,
            "locatable",
            WhereOperator::Within,
            "35.6,139.7,10km",
        ),
        (
            r#"{"target":"locatable.hq.within","op":"within","value":"40.7,-74.0,5km"}"#,
            "locatable.hq",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
    ];
    assert_serde_cases(&cases)?;

    let ser = serde_json::to_value(WhereClause::new("n", WhereOperator::Gte, "10"))?;
    assert_eq!(ser["op"], "gte");

    for bad in [
        r#"{"target":"","op":"eq","value":"x"}"#,
        r#"{"target":"bad target","op":"eq","value":"x"}"#,
        r#"{"target":"status","op":"eq","value":"  "}"#,
    ] {
        assert!(
            serde_json::from_str::<WhereClause>(bad).is_err(),
            "bad={bad}"
        );
    }
    Ok(())
}

fn assert_serde_cases(cases: &[(&str, &str, WhereOperator, &str)]) -> TestResult {
    for &(raw, target, op, value) in cases {
        let parsed: WhereClause = serde_json::from_str(raw)?;
        assert_eq!(parsed, WhereClause::new(target, op, value), "raw={raw}");
        let roundtrip: WhereClause = serde_json::from_value(serde_json::to_value(&parsed)?)?;
        assert_eq!(roundtrip, parsed);
    }
    Ok(())
}

#[test]
fn parse_expr_supports_word_ops_sugar_and_serde_string() -> TestResult {
    let cases = [
        ("status=done", "status", WhereOperator::Eq, "done"),
        ("status!=archived", "status", WhereOperator::Ne, "archived"),
        (
            "quantifiable.value>=1000",
            "quantifiable.value",
            WhereOperator::Gte,
            "1000",
        ),
        (
            "quantifiable.value<=250.5",
            "quantifiable.value",
            WhereOperator::Lte,
            "250.5",
        ),
        ("count>0", "count", WhereOperator::Gt, "0"),
        ("count<99", "count", WhereOperator::Lt, "99"),
        ("tags IN a, b", "tags", WhereOperator::In, "a, b"),
        (
            "status in [open,done]",
            "status",
            WhereOperator::In,
            "[open,done]",
        ),
        (
            "locatable WITHIN 35.6,139.7,10km",
            "locatable",
            WhereOperator::Within,
            "35.6,139.7,10km",
        ),
        (
            "locatable within 35.6,139.7,10km",
            "locatable",
            WhereOperator::Within,
            "35.6,139.7,10km",
        ),
        (
            "temporal OVERLAPS 2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "temporal overlaps 2025-01..2025-06",
            "temporal",
            WhereOperator::Overlaps,
            "2025-01..2025-06",
        ),
        (
            "temporal.overlaps=2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "temporal.award.overlaps=2024..2025",
            "temporal.award",
            WhereOperator::Overlaps,
            "2024..2025",
        ),
        (
            "locatable.within=40.7,-74.0,5km",
            "locatable",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
        (
            "locatable.hq.within=40.7,-74.0,5km",
            "locatable.hq",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
        ("domain=finance", "domain", WhereOperator::Eq, "finance"),
        (
            "within_budget=true",
            "within_budget",
            WhereOperator::Eq,
            "true",
        ),
    ];
    for (raw, target, op, value) in cases {
        let parsed = WhereClause::parse_expr(raw)?;
        assert_eq!(parsed, WhereClause::new(target, op, value), "raw={raw}");
        let json_str = serde_json::to_string(raw)?;
        let from_serde: WhereClause = serde_json::from_str(&json_str)?;
        assert_eq!(from_serde, parsed);
    }
    Ok(())
}

#[test]
fn protocol_sugar_normalizes_with_explicit_overlaps_and_within_operators() -> TestResult {
    let cases = [
        (
            "temporal.overlaps OVERLAPS 2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "temporal.overlaps overlaps 2025-01..2025-06",
            "temporal",
            WhereOperator::Overlaps,
            "2025-01..2025-06",
        ),
        (
            "temporal.award.overlaps OVERLAPS 2024..2025",
            "temporal.award",
            WhereOperator::Overlaps,
            "2024..2025",
        ),
        (
            "locatable.within WITHIN 35.6,139.7,10km",
            "locatable",
            WhereOperator::Within,
            "35.6,139.7,10km",
        ),
        (
            "locatable.hq.within within 40.7,-74.0,5km",
            "locatable.hq",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
    ];
    for (raw, target, op, value) in cases {
        let parsed = WhereClause::parse_expr(raw)?;
        assert_eq!(parsed, WhereClause::new(target, op, value), "raw={raw}");
        let json_str = serde_json::to_string(raw)?;
        let from_serde: WhereClause = serde_json::from_str(&json_str)?;
        assert_eq!(from_serde, parsed);
    }
    Ok(())
}

#[test]
fn legacy_pairs_parse_and_deserialize() -> TestResult {
    let cases = [
        ("status", "done", "status", WhereOperator::Eq, "done"),
        (
            "date>",
            "2026-01-01",
            "date",
            WhereOperator::Gte,
            "2026-01-01",
        ),
        (
            "date<",
            "2026-12-31",
            "date",
            WhereOperator::Lte,
            "2026-12-31",
        ),
        (
            "status!",
            "archived",
            "status",
            WhereOperator::Ne,
            "archived",
        ),
        ("status", "!=done", "status", WhereOperator::Ne, "done"),
        ("count", ">=10", "count", WhereOperator::Gte, "10"),
        ("count", "<=20", "count", WhereOperator::Lte, "20"),
        ("count", ">5", "count", WhereOperator::Gt, "5"),
        ("count", "<9", "count", WhereOperator::Lt, "9"),
        ("status", "=done", "status", WhereOperator::Eq, "done"),
        ("tags", "in:a,b", "tags", WhereOperator::In, "a,b"),
        ("tags", "IN a, b", "tags", WhereOperator::In, "a, b"),
        (
            "locatable",
            "within:40.7,-74.0,5km",
            "locatable",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
        (
            "temporal",
            "overlaps:2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "temporal.overlaps",
            "2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "locatable.within",
            "40.7,-74.0,5km",
            "locatable",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
        (
            "temporal.overlaps",
            "overlaps:2025",
            "temporal",
            WhereOperator::Overlaps,
            "2025",
        ),
        (
            "locatable.within",
            "within:40.7,-74.0,5km",
            "locatable",
            WhereOperator::Within,
            "40.7,-74.0,5km",
        ),
    ];
    for (k, v, target, op, value) in cases {
        let parsed = WhereClause::from_legacy_pair(k, v)?;
        assert_eq!(parsed, WhereClause::new(target, op, value), "({k}, {v})");
        let wire = serde_json::json!([k, v]);
        let from_serde: WhereClause = serde_json::from_value(wire)?;
        assert_eq!(from_serde, parsed);
    }
    Ok(())
}

#[test]
fn rejects_invalid_operators_empty_in_and_malformed_clauses() -> TestResult {
    for bad in [
        "status==done",
        "title~foo",
        "title=~foo",
        "title!~foo",
        "tags IN []",
        "status=",
        "=done",
        "missing_operator",
        "count>=!1",
        "bad target=1",
    ] {
        let err = WhereClause::parse_expr(bad)
            .err()
            .ok_or_else(|| format!("expected err for {bad}"))?;
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad={bad}");
    }
    for (k, v) in [
        ("status", "==done"),
        ("title", "~foo"),
        ("date>", "=2026-01-01"),
        ("", "val"),
        ("key", "  "),
        ("bad field", "val"),
        ("tags", "in:"),
    ] {
        let err = WhereClause::from_legacy_pair(k, v)
            .err()
            .ok_or_else(|| format!("expected err for ({k}, {v})"))?;
        assert_eq!(err.code, ErrorCode::InvalidArgument, "({k}, {v})");
    }
    Ok(())
}
