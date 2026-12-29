//! `meta-lists.json`: which fields may be declared meta, and what `defaults` expands to.

use std::collections::{BTreeMap, BTreeSet};

use crate::json::{Json, Object};

/// The lists of one suite, and the check of a declaration against them.
#[derive(Debug)]
pub(crate) struct MetaLists {
    never_meta: BTreeSet<String>,
    split_lists: BTreeMap<String, BTreeSet<String>>,
    /// Kept as read: a mistake here matters only to a fixture that uses `defaults`.
    defaults: Option<Json>,
}

/// What `meta_fields: defaults` expands to.
#[derive(Debug)]
pub(crate) struct Defaults {
    every_type: Vec<String>,
    types: BTreeMap<String, Vec<String>>,
    pub(crate) writer_names: Vec<String>,
}

fn strings(value: Option<&Json>, name: &str) -> Result<Vec<String>, String> {
    value
        .and_then(Json::as_strings)
        .ok_or_else(|| format!("{name} must be a list of strings"))
}

fn object<'a>(value: Option<&'a Json>, name: &str) -> Result<&'a Object, String> {
    value
        .and_then(Json::as_object)
        .ok_or_else(|| format!("{name} must be an object"))
}

impl MetaLists {
    pub(crate) fn read(data: &Json) -> Result<Self, String> {
        let data = object(Some(data), "the document")?;
        let never_meta = strings(data.get("never_meta"), "never_meta")?;
        let mut split_lists = BTreeMap::new();
        for (field, keys) in object(data.get("split_lists"), "split_lists")? {
            let keys = strings(Some(keys), &format!("split_lists.{field}"))?;
            split_lists.insert(field.clone(), keys.into_iter().collect());
        }
        Ok(Self {
            never_meta: never_meta.into_iter().collect(),
            split_lists,
            defaults: data.get("defaults").cloned(),
        })
    }

    pub(crate) fn defaults(&self) -> Result<Defaults, String> {
        let data = object(self.defaults.as_ref(), "defaults")?;
        for key in ["every_type", "types", "writer_names", "sub_keys"] {
            if !data.contains_key(key) {
                return Err(format!("defaults.{key} is missing"));
            }
        }
        let every_type = strings(data.get("every_type"), "defaults.every_type")?;
        let writer_names = strings(data.get("writer_names"), "defaults.writer_names")?;
        let mut types = BTreeMap::new();
        for (name, keys) in object(data.get("types"), "defaults.types")? {
            let keys = strings(Some(keys), &format!("defaults.types.{name}"))?;
            types.insert(name.clone(), keys);
        }
        if !object(data.get("sub_keys"), "defaults.sub_keys")?.is_empty() {
            return Err("defaults.sub_keys must be empty".to_owned());
        }
        let known = |name| every_type.contains(name) || types.values().any(|t| t.contains(name));
        if !writer_names.iter().all(known) {
            return Err("defaults.writer_names name a field no default list has".to_owned());
        }
        Ok(Defaults {
            every_type,
            types,
            writer_names,
        })
    }

    /// Why the format refuses `declaration`, or `None` when it allows it.
    ///
    /// A leading `metadata.` names the field it spells. Field aliases live in `kb.yaml`, which
    /// this crate does not read.
    pub(crate) fn refusal(&self, declaration: &str) -> Option<&'static str> {
        let path = declaration.strip_prefix("metadata.").unwrap_or(declaration);
        let Some(segments) = path
            .split('.')
            .map(Segment::read)
            .collect::<Option<Vec<_>>>()
        else {
            return Some("unparsable");
        };
        if segments.iter().any(|s| s.brackets == Brackets::Index) {
            return Some("indexed_path");
        }
        let (first, rest) = segments.split_first()?;
        let each = first.brackets == Brackets::Each;
        let never = self.never_meta.contains(first.name);
        if first.name == "metadata" {
            return Some("not_a_declaration");
        }
        let Some((last, middle)) = rest.split_last() else {
            return match (never, each) {
                (true, _) => Some("never_meta"),
                (false, true) => Some("not_a_declaration"),
                (false, false) => None,
            };
        };
        let split = self.split_lists.get(first.name);
        if !each && split.is_some_and(|keys| !keys.is_empty()) {
            return Some("needs_brackets");
        }
        if each || middle.iter().any(|s| s.brackets == Brackets::Each) {
            let on_list = split.is_some_and(|keys| keys.contains(last.name));
            let one_key = middle.is_empty() && last.brackets == Brackets::None;
            return (!(each && one_key && on_list)).then_some("not_on_split_list");
        }
        if never {
            return Some("not_on_split_list");
        }
        (!middle.is_empty() || last.brackets == Brackets::Each).then_some("not_a_declaration")
    }
}

impl Defaults {
    /// The fields `defaults` takes for `entry_type`, sorted and without repeats.
    pub(crate) fn expand(&self, entry_type: &str) -> Vec<String> {
        let own = self.types.get(entry_type).into_iter().flatten();
        let all: BTreeSet<_> = self.every_type.iter().chain(own).cloned().collect();
        all.into_iter().collect()
    }
}

#[derive(PartialEq)]
enum Brackets {
    None,
    Each,
    Index,
}

struct Segment<'a> {
    name: &'a str,
    brackets: Brackets,
}

impl<'a> Segment<'a> {
    /// `name`, `name[]` or `name[0]`. A name is an identifier in any script.
    fn read(text: &'a str) -> Option<Self> {
        let (name, brackets) = match text.split_once('[') {
            None => (text, Brackets::None),
            Some((name, "]")) => (name, Brackets::Each),
            Some((name, index)) => {
                let digits = index.strip_suffix(']')?;
                if !digits.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                (name, Brackets::Index)
            }
        };
        let mut chars = name.chars();
        let starts_well = chars.next().is_some_and(|c| c == '_' || c.is_alphabetic());
        let goes_on_well = chars.all(|c| matches!(c, '_' | '-') || c.is_alphanumeric());
        (starts_well && goes_on_well).then_some(Self { name, brackets })
    }
}
