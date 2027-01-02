//! An entry's frontmatter in the two forms a record's hash may be taken over, changed together.

use fes2_model::{
    field_value_hashes, item_value_hashes, rebuild_meta_fields_with_text, remove_nested_key,
    FesError, MetaFieldDecl, MetaRecord, PatchOp, RebuiltMetaFields,
};
use fes2_patch::{apply_patch_ops, resolve_strict_jcs_field_value, ParsedEntry};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Fields = BTreeMap<String, Value>;

/// The parsed fields of an entry, and beside them the lists and mappings as `fes meta verify`
/// hashes them, with each plain timestamp in UTC.
#[derive(Clone)]
pub(crate) struct FileFields {
    parsed: Fields,
    hashed: Fields,
}

impl FileFields {
    /// `names` are the fields whose hashes are asked for. Another field has only the hash of its
    /// parsed value.
    pub(crate) fn new<'a>(entry: ParsedEntry, names: impl IntoIterator<Item = &'a str>) -> Self {
        let names: BTreeSet<&str> = names.into_iter().collect();
        let hashed = names
            .into_iter()
            .filter_map(|name| {
                let value = resolve_strict_jcs_field_value(&entry, name).ok()??;
                Some((name.to_owned(), value))
            })
            .collect();
        Self {
            parsed: entry.fields,
            hashed,
        }
    }

    /// [`FileFields::new`] for the fields that `declared` splits.
    pub(crate) fn for_declared(entry: ParsedEntry, declared: &[MetaFieldDecl]) -> Self {
        let names = declared.iter().filter_map(|decl| match decl {
            MetaFieldDecl::Whole(_) => None,
            MetaFieldDecl::ListItemSubKey { field, .. } | MetaFieldDecl::SubKey { field, .. } => {
                Some(field.as_str())
            }
        });
        Self::new(entry, names)
    }

    pub(crate) fn parsed(&self) -> &Fields {
        &self.parsed
    }

    pub(crate) fn get(&self, field: &str) -> Option<&Value> {
        self.parsed.get(field)
    }

    pub(crate) fn rebuild(
        &self,
        records: &[MetaRecord],
        declared: &[MetaFieldDecl],
    ) -> RebuiltMetaFields {
        let hashed = |field: &str| self.hashed.get(field).cloned();
        rebuild_meta_fields_with_text(&self.parsed, records, declared, Some(&hashed))
    }

    /// The hashes a record of the mapping `field` may hold, the one to write first. Empty when the
    /// field is not a mapping.
    pub(crate) fn mapping_hashes(&self, field: &str) -> Vec<String> {
        self.get(field)
            .filter(|v| v.is_object())
            .map(|v| field_value_hashes(field, v, self.hashed.get(field)))
            .unwrap_or_default()
    }

    /// The hashes a record of each item of the list `field` may hold, the one to write first.
    pub(crate) fn item_hashes(&self, field: &str) -> Vec<Vec<String>> {
        self.get(field)
            .and_then(Value::as_array)
            .map(|items| item_value_hashes(field, items, self.hashed.get(field)))
            .unwrap_or_default()
    }

    /// `true` when each timestamp that is plain here is plain in `after` too.
    fn times_kept_in(&self, after: &Self) -> bool {
        let times = |file: &Self| {
            let mut times = Vec::new();
            for (field, hashed) in &file.hashed {
                if let Some(mut value) = file.get(field).cloned() {
                    mark_plain_times(&mut value, hashed, "", &mut times);
                }
            }
            times
        };
        times(self) == times(after)
    }

    pub(crate) fn insert(&mut self, field: &str, value: &Value) {
        for fields in [&mut self.parsed, &mut self.hashed] {
            fields.insert(field.to_owned(), value.clone());
        }
    }

    pub(crate) fn remove(&mut self, field: &str) {
        for fields in [&mut self.parsed, &mut self.hashed] {
            fields.remove(field);
        }
    }

    /// Removes the key at `path` from the mapping `field`, or from its item `item`.
    pub(crate) fn remove_subkey(&mut self, field: &str, item: Option<usize>, path: &[String]) {
        for fields in [&mut self.parsed, &mut self.hashed] {
            let value = match item {
                None => fields.get_mut(field),
                Some(idx) => fields.get_mut(field).and_then(|v| v.get_mut(idx)),
            };
            if let Some(value) = value {
                remove_nested_key(value, path);
            }
        }
    }
}

/// Sets `fields` in `content`, the text that `file` was read from, and reads the result with `read`.
///
/// A patch writes a timestamp in quotes, and a quoted one is another value with another hash. So
/// each one that was plain is patched in as a mark, and the mark then replaced by the plain time.
pub(crate) fn set_fields_keeping_times(
    content: &str,
    file: &FileFields,
    fields: Vec<(String, Value)>,
    read: &dyn Fn(&str) -> Result<FileFields, FesError>,
) -> Result<(String, FileFields), FesError> {
    let mut mark = "fes2-plain-time".to_owned();
    while content.contains(&mark) || fields.iter().any(|(_, v)| v.to_string().contains(&mark)) {
        mark.push('x');
    }
    let set = |fields: Vec<(String, Value)>| {
        let ops: Vec<PatchOp> = fields
            .into_iter()
            .map(|(field, value)| PatchOp::Set { field, value })
            .collect();
        apply_patch_ops(content, &ops).map(|patched| patched.content)
    };
    let mut times = Vec::new();
    let mut marked = fields.clone();
    for (field, value) in &mut marked {
        if let Some(hashed) = file.hashed.get(field) {
            mark_plain_times(value, hashed, &mark, &mut times);
        }
    }
    if !times.is_empty() {
        let mut text = set(marked)?;
        for (idx, time) in times.iter().enumerate() {
            text = text.replace(&format!("{mark}-{idx}-"), time);
        }
        if let Ok(after) = read(&text) {
            if fields.iter().all(|(f, v)| after.get(f) == Some(v)) && file.times_kept_in(&after) {
                return Ok((text, after));
            }
        }
    }
    let text = set(fields)?;
    let after = read(&text)?;
    Ok((text, after))
}

/// Puts a mark in place of each string in `value` that `hashed` gives in another form, which only a
/// plain timestamp has, and adds the string to `times`.
fn mark_plain_times(value: &mut Value, hashed: &Value, mark: &str, times: &mut Vec<String>) {
    match (value, hashed) {
        (Value::String(time), Value::String(utc)) if time != utc => {
            let marked = format!("{mark}-{}-", times.len());
            times.push(std::mem::replace(time, marked));
        }
        (Value::Array(items), Value::Array(hashed)) => {
            for (item, hashed) in items.iter_mut().zip(hashed) {
                mark_plain_times(item, hashed, mark, times);
            }
        }
        (Value::Object(map), Value::Object(hashed)) => {
            for (key, value) in map {
                if let Some(hashed) = hashed.get(key) {
                    mark_plain_times(value, hashed, mark, times);
                }
            }
        }
        _ => {}
    }
}
