//! Canonical JSON (RFC 8785, the JSON Canonicalization Scheme) and the `sha256:` hashes taken
//! over it: of a field value, of one list item, and of an entry's whole content.
//!
//! Implements:
//! - RFC 8785 §3.2.2.2 string escaping
//! - RFC 8785 §3.2.2.3 ES6 `Number::toString` number formatting (rejecting `NaN`/`Infinity`)
//! - RFC 8785 §3.2.3 UTF-16 code-unit object key sorting
//! - YAML 1.2 core schema -> JCS JSON mapping (dates stay strings; non-finite floats rejected)
//! - Hashes of `sources[]` and `claims[]` items that leave out the sub-keys a KB may keep in
//!   `.kb/meta/`, so moving or editing those sub-keys never changes the hash. See ADR-0055 §3.2.

use crate::error::{ErrorCode, FesError};
use crate::meta::decl::closed_split_keys_for_field;
use crate::sha256::sha256_bytes_hex;
use serde_json::{Map, Number, Value};

/// Serializes a `serde_json::Value` to RFC 8785 (JCS) canonical JSON text.
pub fn jcs_serialize(value: &Value) -> Result<String, FesError> {
    let mut out = String::new();
    write_jcs_value(value, &mut out)?;
    Ok(out)
}

/// Computes `sha256:<lowercase-hex>` over the RFC 8785 (JCS) canonical JSON encoding of `value`.
pub fn jcs_sha256_value_hash(value: &Value) -> Result<String, FesError> {
    let canonical = jcs_serialize(value)?;
    Ok(format!("sha256:{}", sha256_bytes_hex(canonical.as_bytes())))
}

/// Canonical alias for [`jcs_sha256_value_hash`]: computes `sha256:<lowercase-hex>`
/// over the RFC 8785 (JCS) canonical JSON encoding of `value`.
pub fn canonical_json_sha256(value: &Value) -> Result<String, FesError> {
    jcs_sha256_value_hash(value)
}

/// Strips the closed split-list keys for `parent_field` (`sources` or `claims`) from `item`
/// when `item` is a JSON object. Editing `kb.yaml`'s `meta_fields` never changes the hash.
pub fn strip_closed_split_keys(parent_field: &str, item: &Value) -> Value {
    let closed = closed_split_keys_for_field(parent_field);
    if closed.is_empty() {
        return item.clone();
    }
    let Value::Object(map) = item else {
        return item.clone();
    };
    let mut filtered = Map::with_capacity(map.len());
    for (k, v) in map {
        let lower = k.trim().to_ascii_lowercase();
        if !closed.contains(&lower.as_str()) {
            filtered.insert(k.clone(), v.clone());
        }
    }
    Value::Object(filtered)
}

/// Strips closed split-list keys (if any) for `parent_field`, then computes RFC 8785 JCS `sha256:`.
pub fn compute_item_value_hash(parent_field: &str, item: &Value) -> Result<String, FesError> {
    let cleaned = strip_closed_split_keys(parent_field, item);
    jcs_sha256_value_hash(&cleaned)
}

/// Computes the `sha256:` `value_hash` for a whole frontmatter field value (ADR-0055 §3.2).
/// When `field` has a closed split-list (`sources` or `claims`) and `value` is a JSON array,
/// closed split-list keys are stripped from every item before RFC 8785 JCS hashing so moving
/// or editing split check keys never changes the field's content hash.
pub fn compute_field_value_hash(field: &str, value: &Value) -> Result<String, FesError> {
    if !closed_split_keys_for_field(field).is_empty() {
        if let Value::Array(items) = value {
            let cleaned: Vec<Value> = items
                .iter()
                .map(|item| strip_closed_split_keys(field, item))
                .collect();
            return jcs_sha256_value_hash(&Value::Array(cleaned));
        }
    }
    jcs_sha256_value_hash(value)
}

/// Computes the `sha256:` entry-content hash (ADR-0055 §3.2) over `{"body", "fields"}`
/// (body trimmed with contract whitespace + never-meta keys less workflow/operational keys,
/// with closed split-list keys stripped from `sources[]` and `claims[]`).
pub fn compute_entry_content_hash(raw_entry: &str) -> Result<String, FesError> {
    let content = crate::yaml12::compute_entry_content_value(raw_entry).map_err(FesError::from)?;
    jcs_sha256_value_hash(&content)
}

/// Computes the same entry-content hash from already-parsed frontmatter and body.
pub fn compute_entry_content_hash_from_parts(
    frontmatter: &std::collections::BTreeMap<String, Value>,
    body: &str,
) -> Result<String, FesError> {
    let mut kept = serde_json::Map::new();
    for (key, value) in frontmatter {
        if !crate::meta::decl::NEVER_META_FIELDS.contains(&key.as_str())
            || crate::meta::decl::CONTENT_HASH_EXCLUDED_NEVER_META.contains(&key.as_str())
        {
            continue;
        }
        let cleaned = if !closed_split_keys_for_field(key).is_empty() {
            match value {
                Value::Array(items) => Value::Array(
                    items
                        .iter()
                        .map(|item| strip_closed_split_keys(key, item))
                        .collect(),
                ),
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Object(_) => value.clone(),
            }
        } else {
            value.clone()
        };
        kept.insert(key.clone(), cleaned);
    }
    let trimmed_body = crate::yaml12::trim_contract_body(body);
    let mut root = serde_json::Map::new();
    root.insert("body".to_owned(), Value::String(trimmed_body.to_owned()));
    root.insert("fields".to_owned(), Value::Object(kept));
    jcs_sha256_value_hash(&Value::Object(root))
}

/// Parses a YAML 1.2 document into `serde_json::Value` under the strict rules for RFC 8785 hashing:
/// dates/timestamps remain strings; non-finite floats (`NaN`, `Infinity`, `-Infinity`) are rejected.
pub fn parse_yaml_to_jcs_json(raw: &str) -> Result<Value, FesError> {
    crate::yaml12::parse_yaml12_for_jcs(raw).map_err(FesError::from)
}

fn write_jcs_value(value: &Value, out: &mut String) -> Result<(), FesError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => write_jcs_number(n, out)?,
        Value::String(s) => write_jcs_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs_value(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs_string(k, out);
                out.push(':');
                write_jcs_value(v, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// Formats a JSON string per RFC 8785 §3.2.2.2.
fn write_jcs_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let code = c as u32;
                let hex = b"0123456789abcdef";
                out.push_str("\\u00");
                out.push(hex[((code >> 4) & 0x0f) as usize] as char);
                out.push(hex[(code & 0x0f) as usize] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Formats a JSON number per RFC 8785 §3.2.2.3 (ECMAScript `Number::toString`).
fn write_jcs_number(n: &Number, out: &mut String) -> Result<(), FesError> {
    if let Some(i) = n.as_i64() {
        out.push_str(&i.to_string());
        return Ok(());
    }
    if let Some(u) = n.as_u64() {
        out.push_str(&u.to_string());
        return Ok(());
    }
    let Some(f) = n.as_f64() else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "JSON number cannot be represented as IEEE 754 float for RFC 8785",
        ));
    };
    write_jcs_f64(f, out)
}

/// Formats an IEEE 754 `f64` per ECMA-262 §7.1.12.1 / RFC 8785 §3.2.2.3.
pub fn write_jcs_f64(f: f64, out: &mut String) -> Result<(), FesError> {
    if !f.is_finite() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "non-finite float (NaN/Infinity) is forbidden by RFC 8785",
        ));
    }
    if f == 0.0 {
        out.push('0');
        return Ok(());
    }
    if f.is_sign_negative() {
        out.push('-');
    }
    let abs_sci = format!("{:e}", f.abs());
    let Some((mantissa, exp_str)) = abs_sci.split_once('e') else {
        out.push_str(&abs_sci);
        return Ok(());
    };
    let exp: i32 = exp_str.parse().unwrap_or(0);
    let mut digits = String::with_capacity(mantissa.len());
    for ch in mantissa.chars() {
        if ch != '.' {
            digits.push(ch);
        }
    }
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let k = digits.len() as i32;
    let n = exp + 1;

    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..(n - k) {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..(-n) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let e_val = n - 1;
        out.push('e');
        if e_val >= 0 {
            out.push('+');
            out.push_str(&e_val.to_string());
        } else {
            out.push('-');
            out.push_str(&e_val.unsigned_abs().to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        compute_item_value_hash, jcs_serialize, jcs_sha256_value_hash, parse_yaml_to_jcs_json,
        write_jcs_f64,
    };
    use serde_json::json;

    fn fmt_f64(v: f64) -> String {
        let mut s = String::new();
        write_jcs_f64(v, &mut s).unwrap();
        s
    }

    #[test]
    fn rfc8785_number_vectors_match_es6() {
        assert_eq!(fmt_f64(0.0), "0");
        assert_eq!(fmt_f64(-0.0), "0");
        assert_eq!(fmt_f64(1.0), "1");
        assert_eq!(fmt_f64(118.50), "118.5");
        assert_eq!(fmt_f64(1e20), "100000000000000000000");
        assert_eq!(fmt_f64(1e21), "1e+21");
        assert_eq!(fmt_f64(1e-6), "0.000001");
        assert_eq!(fmt_f64(1e-7), "1e-7");
        let n: f64 = "333333333.33333329".parse().unwrap();
        assert_eq!(fmt_f64(n), "333333333.3333333");
        assert_eq!(fmt_f64(1e30), "1e+30");
        assert_eq!(fmt_f64(4.50), "4.5");
        assert_eq!(fmt_f64(2e-3), "0.002");
        assert_eq!(fmt_f64(1e-27), "1e-27");
        assert!(write_jcs_f64(f64::NAN, &mut String::new()).is_err());
        assert!(write_jcs_f64(f64::INFINITY, &mut String::new()).is_err());
        assert!(write_jcs_f64(f64::NEG_INFINITY, &mut String::new()).is_err());
    }

    #[test]
    fn rfc8785_utf16_key_sorting_and_string_escaping() {
        // RFC 8785 §3.2.3: U+1F600 (UTF-16 surrogate 0xD83D 0xDE00) sorts BEFORE U+FB33 (0xFB33),
        // even though in UTF-8 U+1F600 (F0 9F 98 80) sorts AFTER U+FB33 (EF AC B3).
        let val = json!({
            "\u{fb33}": "after",
            "\u{1f600}": "before",
            "b": "slash/kept",
            "a": "line\n\t\"\\\u{0001}"
        });
        let s = jcs_serialize(&val).unwrap();
        assert_eq!(
            s,
            "{\"a\":\"line\\n\\t\\\"\\\\\\u0001\",\"b\":\"slash/kept\",\"\u{1f600}\":\"before\",\"\u{fb33}\":\"after\"}"
        );
    }

    #[test]
    fn yaml_non_finite_rejected_and_dates_stay_strings() {
        assert!(parse_yaml_to_jcs_json("x: .inf\n").is_err());
        assert!(parse_yaml_to_jcs_json("x: .nan\n").is_err());

        let json_val =
            parse_yaml_to_jcs_json("date: 2026-04-12\nurl: https://example.com\n").unwrap();
        assert_eq!(json_val["date"], json!("2026-04-12"));
        let h = jcs_sha256_value_hash(&json_val).unwrap();
        assert!(h.starts_with("sha256:") && h.len() == 71);
    }

    #[test]
    fn closed_split_keys_excluded_from_sources_and_claims_hashes() {
        let s1 = json!({
            "url": "https://example.gov/doc",
            "title": "Filing",
            "verified": true,
            "archive_url": "https://web.archive.org/1",
            "confidence": "high"
        });
        let s2 = json!({
            "title": "Filing",
            "url": "https://example.gov/doc"
        });
        assert_eq!(
            compute_item_value_hash("sources", &s1).unwrap(),
            compute_item_value_hash("sources", &s2).unwrap()
        );

        let c1 = json!({
            "id": "c1",
            "assertion": "Revenue rose 12%",
            "outcome": "verified",
            "checked": true,
            "read": "fetched",
            "found_by": "auditor",
            "verified_by": "editor"
        });
        let c2 = json!({
            "id": "c1",
            "assertion": "Revenue rose 12%"
        });
        assert_eq!(
            compute_item_value_hash("claims", &c1).unwrap(),
            compute_item_value_hash("claims", &c2).unwrap()
        );
    }
}
