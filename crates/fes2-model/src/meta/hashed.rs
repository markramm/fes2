//! The hashes a record about a field or a list item may hold.
//!
//! Pyrite and `fes migrate` hash a plain timestamp in UTC. Parsed frontmatter keeps the time as
//! written, and a record may hold the hash of that instead. Each is a hash of what the file says
//! now, so either one lets the record's values attach. See ADR-0055 §3.2.

use crate::jcs::{compute_field_value_hash, compute_item_value_hash};
use crate::yaml12::scalar::parse_plain_iso8601_datetime;
use serde_json::Value;

/// Gives the value of a field, or of a dotted path, as `fes meta verify` hashes it: read from the
/// file's text, with each plain timestamp in UTC.
pub type HashedValue<'a> = &'a dyn Fn(&str) -> Option<Value>;

/// The hashes of `field`, first the one over the value `from_text`, then the one over `parsed`.
pub fn field_value_hashes(field: &str, parsed: &Value, from_text: Option<&Value>) -> Vec<String> {
    let mut hashes: Vec<String> = [from_text, Some(parsed)]
        .into_iter()
        .flatten()
        .filter_map(|v| compute_field_value_hash(field, v).ok())
        .collect();
    hashes.dedup();
    hashes
}

/// The hashes of each item of the list `field`, in the order [`field_value_hashes`] gives them.
pub fn item_value_hashes(
    field: &str,
    items: &[Value],
    from_text: Option<&Value>,
) -> Vec<Vec<String>> {
    let from_text = from_text.and_then(Value::as_array);
    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let mut hashes: Vec<String> = [from_text.and_then(|arr| arr.get(idx)), Some(item)]
                .into_iter()
                .flatten()
                .filter_map(|v| compute_item_value_hash(field, v).ok())
                .collect();
            hashes.dedup();
            hashes
        })
        .collect()
}

/// The hash of `item` with each string that is a timestamp with an offset in UTC. Two items that
/// differ only in how a time is written, or in quotes around it, have the same one.
///
/// No reader takes a value by this hash: a quoted time is another value than a plain one.
pub fn item_hash_with_times_in_utc(field: &str, item: &Value) -> Option<String> {
    let mut item = item.clone();
    times_to_utc(&mut item);
    compute_item_value_hash(field, &item).ok()
}

fn times_to_utc(value: &mut Value) {
    match value {
        Value::String(text) if text.is_ascii() => {
            if let Ok(Some(utc)) = parse_plain_iso8601_datetime(text) {
                *text = utc;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(times_to_utc),
        Value::Object(map) => map.values_mut().for_each(times_to_utc),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
