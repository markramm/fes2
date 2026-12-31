//! The id of an entry, from its frontmatter fields and its path. Every command must use this one
//! rule: an entry's id names its ledger file, so two rules would look for two ledgers.

use crate::id::EntryId;
use serde_json::Value;
use std::collections::BTreeMap;

impl EntryId {
    /// The text of the `id:` that a file carries. A number or a boolean counts as its text:
    /// `id: 2024` is the id `2024` (ADR-0055 §4.1). `None` when `id:` is absent, empty, null, a
    /// list or a mapping.
    pub fn explicit_in(fields: &BTreeMap<String, Value>) -> Option<String> {
        let text = match fields.get("id")? {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null | Value::Array(_) | Value::Object(_) => return None,
        };
        (!text.is_empty()).then_some(text)
    }

    /// The id of the entry at `rel_path`: its `id:`, else the id its path gives. The text is not
    /// checked; `parse_lenient` does that.
    pub fn of_entry(fields: &BTreeMap<String, Value>, rel_path: &str) -> String {
        Self::explicit_in(fields).unwrap_or_else(|| Self::from_rel_path(rel_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_id_is_the_text_of_a_scalar_or_else_the_path() {
        let cases = [
            (json!("n-1"), "n-1"),
            (json!(" n-1 "), "n-1"),
            (json!(2024), "2024"),
            (json!(1.5), "1.5"),
            (json!(true), "true"),
            (json!(""), "sub/file"),
            (json!(null), "sub/file"),
            (json!(["a"]), "sub/file"),
            (json!({"a": 1}), "sub/file"),
        ];
        for (value, id) in cases {
            let fields = BTreeMap::from([("id".to_owned(), value.clone())]);
            assert_eq!(EntryId::of_entry(&fields, "sub/file.md"), id, "{value}");
        }
        assert_eq!(EntryId::of_entry(&BTreeMap::new(), "a.md"), "a");
    }
}
