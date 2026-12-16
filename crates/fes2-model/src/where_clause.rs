use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Deserializer, Serialize};

const WHERE_EXPRS_HINT: &str = "expected TARGET=VAL, >=, <=, !=, >, <, TARGET IN a,b, TARGET WITHIN lat,lon,radius, or TARGET OVERLAPS range";

/// Comparison or protocol operator in a structured [`WhereClause`] (ADR-0007 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhereOperator {
    #[serde(alias = "=")]
    Eq,
    #[serde(alias = "!=")]
    Ne,
    #[serde(alias = "<")]
    Lt,
    #[serde(alias = "<=")]
    Lte,
    #[serde(alias = ">")]
    Gt,
    #[serde(alias = ">=")]
    Gte,
    In,
    Within,
    Overlaps,
}

/// Structured query filter predicate over frontmatter or projected protocol tables (ADR-0007 §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WhereClause {
    pub target: String,
    pub op: WhereOperator,
    pub value: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WhereClauseWire {
    Obj {
        target: String,
        op: WhereOperator,
        value: String,
    },
    Pair(String, String),
    Expr(String),
}

impl<'de> Deserialize<'de> for WhereClause {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match WhereClauseWire::deserialize(deserializer)? {
            WhereClauseWire::Obj { target, op, value } => {
                Self::from_validated_parts(&target, op, &value).map_err(serde::de::Error::custom)
            }
            WhereClauseWire::Pair(k, v) => {
                Self::from_legacy_pair(&k, &v).map_err(serde::de::Error::custom)
            }
            WhereClauseWire::Expr(expr) => {
                Self::parse_expr(&expr).map_err(serde::de::Error::custom)
            }
        }
    }
}

impl WhereClause {
    /// Constructs a [`WhereClause`] directly from parts without re-parsing text syntax.
    pub fn new(target: impl Into<String>, op: WhereOperator, value: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            op,
            value: value.into(),
        }
    }

    fn from_validated_parts(target: &str, op: WhereOperator, value: &str) -> Result<Self, FesError> {
        let t = target.trim();
        let v = value.trim();
        if t.is_empty() || !is_valid_target_name(t) || v.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid where clause target '{target}' or empty value; {WHERE_EXPRS_HINT}"),
            ));
        }
        Ok(normalize_sugar(Self {
            target: t.to_owned(),
            op,
            value: v.to_owned(),
        }))
    }

    /// Parses a string expression such as `quantifiable.value>=1000`, `temporal.overlaps=2025`,
    /// or `locatable WITHIN 35.6,139.7,10km`.
    pub fn parse_expr(raw: &str) -> Result<Self, FesError> {
        let trimmed = raw.trim();
        let invalid = |why: &str| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid where clause '{raw}' ({why}); {WHERE_EXPRS_HINT}"),
            )
        };
        let Some((idx, op_len, op)) = find_expr_operator(trimmed)? else {
            return Err(invalid("missing operator"));
        };
        let field = trimmed[..idx].trim();
        let val = trimmed[idx + op_len..].trim();
        if !is_valid_target_name(field) || val.is_empty() {
            return Err(invalid("malformed target or empty value"));
        }
        if matches!(
            op,
            WhereOperator::Eq
                | WhereOperator::Ne
                | WhereOperator::Gt
                | WhereOperator::Gte
                | WhereOperator::Lt
                | WhereOperator::Lte
        ) && val.starts_with(['=', '>', '<', '!', '~'])
        {
            return Err(invalid("conflicting operator prefix in operand"));
        }
        if op == WhereOperator::In && val == "[]" {
            return Err(invalid("empty IN list"));
        }
        Ok(normalize_sugar(Self {
            target: field.to_owned(),
            op,
            value: val.to_owned(),
        }))
    }

    /// Parses a legacy `(field, op_val)` tuple (supporting `("date>", "2026-01-01")` and `("status", "!=done")`).
    pub fn from_legacy_pair(raw_k: &str, raw_v: &str) -> Result<Self, FesError> {
        let k = raw_k.trim();
        let v = raw_v.trim();
        let invalid = |why: &str| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid where clause ({why}): '{raw_k}' / '{raw_v}'; {WHERE_EXPRS_HINT}"),
            )
        };
        if k.is_empty() || v.is_empty() {
            return Err(invalid("empty field or value"));
        }
        if let Some(last) = k.chars().last().filter(|c| matches!(c, '>' | '<' | '!')) {
            let field = k[..k.len() - 1].trim();
            if !is_valid_target_name(field) {
                return Err(invalid("invalid field name"));
            }
            if v.starts_with(['=', '>', '<', '!', '~']) {
                return Err(invalid("conflicting operator"));
            }
            let op = match last {
                '>' => WhereOperator::Gte,
                '<' => WhereOperator::Lte,
                '!' => WhereOperator::Ne,
                _ => return Err(invalid("unsupported operator")),
            };
            return Ok(normalize_sugar(Self {
                target: field.to_owned(),
                op,
                value: v.to_owned(),
            }));
        }
        if !is_valid_target_name(k) {
            return Err(invalid("unsupported operator or field"));
        }
        let (op, operand) = parse_legacy_value_op(raw_k, v)?;
        Ok(normalize_sugar(Self {
            target: k.to_owned(),
            op,
            value: operand.to_owned(),
        }))
    }
}

fn find_expr_operator(raw: &str) -> Result<Option<(usize, usize, WhereOperator)>, FesError> {
    for i in 0..raw.len() {
        let Some(rest) = raw.get(i..) else {
            continue;
        };
        if rest.starts_with("==")
            || rest.starts_with("=~")
            || rest.starts_with("!~")
            || rest.starts_with('~')
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unsupported operator in where clause '{raw}'; {WHERE_EXPRS_HINT}"),
            ));
        }
        for (sym, op) in [
            (">=", WhereOperator::Gte),
            ("<=", WhereOperator::Lte),
            ("!=", WhereOperator::Ne),
            (">", WhereOperator::Gt),
            ("<", WhereOperator::Lt),
            ("=", WhereOperator::Eq),
        ] {
            if rest.starts_with(sym) {
                return Ok(Some((i, sym.len(), op)));
            }
        }
        for (kw, op) in [
            ("in", WhereOperator::In),
            ("within", WhereOperator::Within),
            ("overlaps", WhereOperator::Overlaps),
        ] {
            if let Some(len) = match_word_operator(rest, kw) {
                return Ok(Some((i, len, op)));
            }
        }
    }
    Ok(None)
}

fn match_word_operator(rest: &str, keyword: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_whitespace() {
        return None;
    }
    let mut after_lead_ws = 1usize;
    for (idx, ch) in chars {
        if !ch.is_ascii_whitespace() {
            after_lead_ws = idx;
            break;
        }
    }
    let tail = rest.get(after_lead_ws..)?;
    if tail.len() <= keyword.len() {
        return None;
    }
    let kw = tail.get(..keyword.len())?;
    if !kw.eq_ignore_ascii_case(keyword) {
        return None;
    }
    let after_kw = tail.get(keyword.len()..)?;
    let first_after = after_kw.chars().next()?;
    if !first_after.is_ascii_whitespace() {
        return None;
    }
    let base = after_lead_ws + keyword.len();
    for (offset, ch) in after_kw.char_indices() {
        if !ch.is_ascii_whitespace() {
            return Some(base + offset);
        }
    }
    None
}

fn parse_legacy_value_op<'a>(raw_k: &str, v: &'a str) -> Result<(WhereOperator, &'a str), FesError> {
    let invalid = |why: &str| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid where clause ({why}): '{raw_k}' / '{v}'; {WHERE_EXPRS_HINT}"),
        )
    };
    if v.starts_with("==") || v.starts_with('~') || v.starts_with("=~") || v.starts_with("!~") {
        return Err(invalid("unsupported operator"));
    }
    for (sym, op) in [
        (">=", WhereOperator::Gte),
        ("<=", WhereOperator::Lte),
        ("!=", WhereOperator::Ne),
        (">", WhereOperator::Gt),
        ("<", WhereOperator::Lt),
        ("=", WhereOperator::Eq),
    ] {
        if let Some(rest) = v.strip_prefix(sym) {
            let trimmed = rest.trim();
            if trimmed.is_empty() || trimmed.starts_with(['=', '>', '<', '!', '~']) {
                return Err(invalid("missing or malformed operand"));
            }
            return Ok((op, trimmed));
        }
    }
    for (kw, op) in [
        ("in", WhereOperator::In),
        ("within", WhereOperator::Within),
        ("overlaps", WhereOperator::Overlaps),
    ] {
        if let Some(rest) = strip_keyword_prefix(v, kw) {
            if rest.is_empty() {
                return Err(invalid("missing operand"));
            }
            return Ok((op, rest));
        }
    }
    Ok((WhereOperator::Eq, v))
}

fn strip_keyword_prefix<'a>(v: &'a str, kw: &str) -> Option<&'a str> {
    let n = kw.len();
    if v.len() <= n {
        return None;
    }
    let head = v.get(..n)?;
    if !head.eq_ignore_ascii_case(kw) {
        return None;
    }
    let sep = v.get(n..n + 1)?;
    if sep == ":" || sep == " " || sep == "\t" {
        Some(v[n + 1..].trim())
    } else {
        None
    }
}

fn normalize_sugar(mut clause: WhereClause) -> WhereClause {
    if clause.op == WhereOperator::Eq {
        if clause.target == "temporal.overlaps" {
            clause.target = "temporal".to_owned();
            clause.op = WhereOperator::Overlaps;
        } else if clause.target.starts_with("temporal.") && clause.target.ends_with(".overlaps") {
            let trimmed = clause.target.trim_end_matches(".overlaps").to_owned();
            clause.target = trimmed;
            clause.op = WhereOperator::Overlaps;
        } else if clause.target == "locatable.within" {
            clause.target = "locatable".to_owned();
            clause.op = WhereOperator::Within;
        } else if clause.target.starts_with("locatable.") && clause.target.ends_with(".within") {
            let trimmed = clause.target.trim_end_matches(".within").to_owned();
            clause.target = trimmed;
            clause.op = WhereOperator::Within;
        }
    }
    clause
}

fn is_valid_target_name(target: &str) -> bool {
    !target.is_empty()
        && target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::{WhereClause, WhereOperator};
    use crate::error::ErrorCode;

    #[test]
    fn serde_object_supports_symbolic_aliases_snake_case_and_sugar() {
        let cases = [
            (r#"{"target":"status","op":"=","value":"done"}"#, "status", WhereOperator::Eq, "done"),
            (r#"{"target":"status","op":"!=","value":"old"}"#, "status", WhereOperator::Ne, "old"),
            (r#"{"target":"n","op":"<","value":"5"}"#, "n", WhereOperator::Lt, "5"),
            (r#"{"target":"n","op":"<=","value":"5"}"#, "n", WhereOperator::Lte, "5"),
            (r#"{"target":"n","op":">","value":"5"}"#, "n", WhereOperator::Gt, "5"),
            (r#"{"target":"n","op":">=","value":"5"}"#, "n", WhereOperator::Gte, "5"),
            (r#"{"target":"n","op":"eq","value":"5"}"#, "n", WhereOperator::Eq, "5"),
            (r#"{"target":"n","op":"ne","value":"5"}"#, "n", WhereOperator::Ne, "5"),
            (r#"{"target":"n","op":"lt","value":"5"}"#, "n", WhereOperator::Lt, "5"),
            (r#"{"target":"n","op":"lte","value":"5"}"#, "n", WhereOperator::Lte, "5"),
            (r#"{"target":"n","op":"gt","value":"5"}"#, "n", WhereOperator::Gt, "5"),
            (r#"{"target":"n","op":"gte","value":"5"}"#, "n", WhereOperator::Gte, "5"),
            (r#"{"target":"tags","op":"in","value":"a,b"}"#, "tags", WhereOperator::In, "a,b"),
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
        ];
        for (raw, target, op, value) in cases {
            let parsed: WhereClause = serde_json::from_str(raw).expect(raw);
            assert_eq!(parsed, WhereClause::new(target, op, value), "raw={raw}");
            let roundtrip: WhereClause =
                serde_json::from_value(serde_json::to_value(&parsed).unwrap()).unwrap();
            assert_eq!(roundtrip, parsed);
        }

        let ser = serde_json::to_value(WhereClause::new("n", WhereOperator::Gte, "10")).unwrap();
        assert_eq!(ser["op"], "gte");

        for bad in [
            r#"{"target":"","op":"eq","value":"x"}"#,
            r#"{"target":"bad target","op":"eq","value":"x"}"#,
            r#"{"target":"status","op":"eq","value":"  "}"#,
        ] {
            assert!(serde_json::from_str::<WhereClause>(bad).is_err(), "bad={bad}");
        }
    }

    #[test]
    fn parse_expr_supports_word_ops_sugar_and_serde_string() {
        let cases = [
            ("status=done", "status", WhereOperator::Eq, "done"),
            ("status!=archived", "status", WhereOperator::Ne, "archived"),
            ("quantifiable.value>=1000", "quantifiable.value", WhereOperator::Gte, "1000"),
            ("quantifiable.value<=250.5", "quantifiable.value", WhereOperator::Lte, "250.5"),
            ("count>0", "count", WhereOperator::Gt, "0"),
            ("count<99", "count", WhereOperator::Lt, "99"),
            ("tags IN a, b", "tags", WhereOperator::In, "a, b"),
            ("status in [open,done]", "status", WhereOperator::In, "[open,done]"),
            ("locatable WITHIN 35.6,139.7,10km", "locatable", WhereOperator::Within, "35.6,139.7,10km"),
            ("locatable within 35.6,139.7,10km", "locatable", WhereOperator::Within, "35.6,139.7,10km"),
            ("temporal OVERLAPS 2025", "temporal", WhereOperator::Overlaps, "2025"),
            ("temporal overlaps 2025-01..2025-06", "temporal", WhereOperator::Overlaps, "2025-01..2025-06"),
            ("temporal.overlaps=2025", "temporal", WhereOperator::Overlaps, "2025"),
            ("temporal.award.overlaps=2024..2025", "temporal.award", WhereOperator::Overlaps, "2024..2025"),
            ("locatable.within=40.7,-74.0,5km", "locatable", WhereOperator::Within, "40.7,-74.0,5km"),
            ("locatable.hq.within=40.7,-74.0,5km", "locatable.hq", WhereOperator::Within, "40.7,-74.0,5km"),
            ("domain=finance", "domain", WhereOperator::Eq, "finance"),
            ("within_budget=true", "within_budget", WhereOperator::Eq, "true"),
        ];
        for (raw, target, op, value) in cases {
            let parsed = WhereClause::parse_expr(raw).unwrap();
            assert_eq!(parsed, WhereClause::new(target, op, value), "raw={raw}");
            let json_str = serde_json::to_string(raw).unwrap();
            let from_serde: WhereClause = serde_json::from_str(&json_str).unwrap();
            assert_eq!(from_serde, parsed);
        }
    }

    #[test]
    fn legacy_pairs_parse_and_deserialize() {
        let cases = [
            ("status", "done", "status", WhereOperator::Eq, "done"),
            ("date>", "2026-01-01", "date", WhereOperator::Gte, "2026-01-01"),
            ("date<", "2026-12-31", "date", WhereOperator::Lte, "2026-12-31"),
            ("status!", "archived", "status", WhereOperator::Ne, "archived"),
            ("status", "!=done", "status", WhereOperator::Ne, "done"),
            ("count", ">=10", "count", WhereOperator::Gte, "10"),
            ("count", "<=20", "count", WhereOperator::Lte, "20"),
            ("count", ">5", "count", WhereOperator::Gt, "5"),
            ("count", "<9", "count", WhereOperator::Lt, "9"),
            ("status", "=done", "status", WhereOperator::Eq, "done"),
            ("tags", "in:a,b", "tags", WhereOperator::In, "a,b"),
            ("tags", "IN a, b", "tags", WhereOperator::In, "a, b"),
            ("locatable", "within:40.7,-74.0,5km", "locatable", WhereOperator::Within, "40.7,-74.0,5km"),
            ("temporal", "overlaps:2025", "temporal", WhereOperator::Overlaps, "2025"),
            ("temporal.overlaps", "2025", "temporal", WhereOperator::Overlaps, "2025"),
            ("locatable.within", "40.7,-74.0,5km", "locatable", WhereOperator::Within, "40.7,-74.0,5km"),
        ];
        for (k, v, target, op, value) in cases {
            let parsed = WhereClause::from_legacy_pair(k, v).unwrap();
            assert_eq!(parsed, WhereClause::new(target, op, value), "({k}, {v})");
            let wire = serde_json::json!([k, v]);
            let from_serde: WhereClause = serde_json::from_value(wire).unwrap();
            assert_eq!(from_serde, parsed);
        }
    }

    #[test]
    fn rejects_invalid_operators_empty_in_and_malformed_clauses() {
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
            let err = WhereClause::parse_expr(bad).unwrap_err();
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
            let err = WhereClause::from_legacy_pair(k, v).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument, "({k}, {v})");
        }
    }
}
