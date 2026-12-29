//! Records that give sub-keys of a mapping field, such as `provenance.agent_confidence`.
//!
//! Such a record has one of two shapes. Every reader and writer goes through this module, so that
//! both give the same value everywhere:
//! - `{"source_key": "provenance", "agent_confidence": 0.9}`, which `fes` and Pyrite write. One
//!   record can hold several sub-keys.
//! - `{"source_key": "provenance.agent_confidence", "subkey": "agent_confidence", "value": 0.9}`,
//!   which `fes migrate` wrote before. It is still written for a sub-key whose name has a meaning
//!   of its own in a record.
//!
//! See ADR-0055 3.2.

use crate::meta::MetaRecord;
use serde_json::Value;
use std::collections::BTreeMap;

/// `data` keys that are never a sub-key's value: the field's name, and Pyrite's note of the lines
/// a move took out of the file.
const NEVER_A_VALUE: &[&str] = &["source_key", "restore"];

/// Sub-keys that [`mapping_record_data`] writes in the dotted shape: a value beside `source_key`
/// under one of these names would read as something else about the record, such as a queue claim or
/// a reference to an artifact.
const READ_AS_SOMETHING_ELSE: &[&str] = &[
    "item_id",
    "source_hash",
    "layer_hash",
    "durable_claim",
    "transition",
];

/// The values a record gives for sub-keys of a mapping.
#[derive(Debug, Clone, Copy)]
pub struct MappingRecord<'a> {
    pub field: &'a str,
    /// The only sub-key it can give, when `source_key` is a dotted path.
    pub dotted_subkey: Option<&'a str>,
    data: &'a BTreeMap<String, Value>,
}

impl<'a> MappingRecord<'a> {
    /// Reads `rec` as a record about a mapping. Returns `None` without a `source_key`, because the
    /// record is then a verdict, and without a `value_hash`, because it is then only history.
    ///
    /// A record about a list item also has both, so the caller checks what `field` is.
    pub fn parse(rec: &'a MetaRecord) -> Option<Self> {
        rec.value_hash.as_ref()?;
        let key = rec.data.get("source_key").and_then(Value::as_str)?;
        let (field, dotted_subkey) = match key.split_once('.') {
            Some((field, sub)) => (field, Some(sub)),
            None => (key, None),
        };
        Some(Self {
            field,
            dotted_subkey,
            data: &rec.data,
        })
    }

    /// The value it gives for the sub-key at `path`, an explicit null included.
    pub fn value(&self, path: &[String]) -> Option<&'a Value> {
        let joined = path.join(".");
        let held = |key: &str| {
            (!NEVER_A_VALUE.contains(&key))
                .then(|| self.data.get(key))
                .flatten()
        };
        match self.dotted_subkey {
            Some(sub) if sub == joined => self.data.get("value").or_else(|| held(path.last()?)),
            Some(_) => None,
            None => held(&joined),
        }
    }

    /// The dotted path of each sub-key it holds, declared or not.
    pub fn subkeys(&self) -> Vec<&'a str> {
        match self.dotted_subkey {
            Some(sub) => vec![sub],
            None => self
                .data
                .keys()
                .map(String::as_str)
                .filter(|k| !NEVER_A_VALUE.contains(k))
                .collect(),
        }
    }
}

/// Builds the `data` of a record that gives `value` for the sub-key `subkey` of `field`.
pub fn mapping_record_data(field: &str, subkey: &str, value: Value) -> BTreeMap<String, Value> {
    let text = |s: &str| Value::String(s.to_owned());
    // Readers skip a record whose `source_key` is exactly `v1_snapshot`.
    if field == "v1_snapshot"
        || NEVER_A_VALUE.contains(&subkey)
        || READ_AS_SOMETHING_ELSE.contains(&subkey)
    {
        return BTreeMap::from([
            ("source_key".to_owned(), text(&format!("{field}.{subkey}"))),
            ("subkey".to_owned(), text(subkey)),
            ("value".to_owned(), value),
        ]);
    }
    BTreeMap::from([
        ("source_key".to_owned(), text(field)),
        (subkey.to_owned(), value),
    ])
}
