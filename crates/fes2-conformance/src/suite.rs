//! A `conformance/` directory: fixtures, expected answers, vectors, lists and known gaps.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::json::{Json, Object};
use crate::lists::MetaLists;

/// A suite on disk, named at run time. This crate carries no copy of one.
#[derive(Debug)]
pub struct Suite {
    root: PathBuf,
    fixtures: Vec<String>,
    lists: MetaLists,
}

impl Suite {
    /// Open the suite in `root`, the directory that holds `fixtures/`, `expected/`, `meta/` and
    /// `meta-lists.json`.
    ///
    /// # Errors
    /// [`Error::Suite`] when `fixtures/` or `meta-lists.json` is missing or malformed.
    pub fn load(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        let mut fixtures = Vec::new();
        let dir = root.join("fixtures");
        for entry in fs::read_dir(&dir).map_err(|e| at(&dir, e))? {
            let path = entry.map_err(|e| at(&dir, e))?.path();
            if path.is_dir() {
                fixtures.push(file_name(&path));
            }
        }
        fixtures.sort();
        let lists_file = root.join("meta-lists.json");
        let lists = MetaLists::read(&read_json(&lists_file)?).map_err(|e| at(&lists_file, e))?;
        Ok(Self {
            root,
            fixtures,
            lists,
        })
    }

    /// The names of the fixtures, sorted.
    #[must_use]
    pub fn fixtures(&self) -> &[String] {
        &self.fixtures
    }

    /// Where the suite keeps the known gaps of an adapter with this file name. The file need not
    /// exist.
    #[must_use]
    pub fn known_gaps_file(&self, adapter: &str) -> PathBuf {
        self.root.join("known-gaps").join(format!("{adapter}.txt"))
    }

    pub(crate) fn lists(&self) -> &MetaLists {
        &self.lists
    }

    pub(crate) fn vectors(&self, class: &str) -> PathBuf {
        self.root.join("meta").join(class)
    }

    /// The manifests of `name`.
    pub(crate) fn fixture(&self, name: &str) -> Result<Fixture, Error> {
        let expected = self.root.join("expected").join(name);
        let read_file = expected.join("read.json");
        let (entries, not_entries) =
            read_manifest(&read_json(&read_file)?).map_err(|e| at(&read_file, e))?;
        let declarations_file = expected.join("declarations.json");
        let (declarations, defaults_types) = declarations_manifest(&read_json(&declarations_file)?)
            .map_err(|e| at(&declarations_file, e))?;
        Ok(Fixture {
            name: name.to_owned(),
            files: self.root.join("fixtures").join(name),
            pin: expected.join("pin"),
            entries,
            not_entries,
            declarations,
            defaults_types,
        })
    }
}

/// One fixture KB and what a correct tool answers about it.
#[derive(Debug)]
pub(crate) struct Fixture {
    pub(crate) name: String,
    pub(crate) files: PathBuf,
    pub(crate) pin: PathBuf,
    pub(crate) entries: BTreeMap<String, Expected>,
    pub(crate) not_entries: Vec<String>,
    pub(crate) declarations: Vec<Declaration>,
    pub(crate) defaults_types: Vec<String>,
}

/// The expected answers for one entry file.
#[derive(Debug)]
pub(crate) struct Expected {
    pub(crate) reading: ExpectedReading,
    /// The declared meta, with `.kb/meta/` and without it. `None` when it is not graded.
    pub(crate) meta: Option<Object>,
    pub(crate) meta_deleted: Option<Object>,
}

#[derive(Debug)]
pub(crate) enum ExpectedReading {
    /// The tool must not read the file, for this reason.
    Refuse(String),
    /// The tool must read it as this.
    Read(Box<ExpectedRead>),
}

#[derive(Debug)]
pub(crate) struct ExpectedRead {
    pub(crate) id: String,
    pub(crate) entry_type: String,
    pub(crate) frontmatter: Object,
    pub(crate) body_sha256: String,
    pub(crate) links: Json,
    pub(crate) may_refuse: bool,
}

/// A `meta_fields` declaration in a fixture's `kb.yaml`.
#[derive(Debug)]
pub(crate) struct Declaration {
    pub(crate) scope: String,
    pub(crate) path: String,
    pub(crate) expected: Json,
}

impl Declaration {
    pub(crate) fn accepted(&self) -> bool {
        self.expected.as_str() == Some("accepted")
    }
}

type ReadManifest = (BTreeMap<String, Expected>, Vec<String>);

fn read_manifest(data: &Json) -> Result<ReadManifest, String> {
    let data = data.as_object().ok_or("not an object")?;
    let listed = data.get("entries").and_then(Json::as_array);
    let mut entries = BTreeMap::new();
    for entry in listed.ok_or("no `entries` list")? {
        let entry = entry.as_object().ok_or("an entry is not an object")?;
        let path = text(entry, "path")?;
        let expected = expected_answer(entry).map_err(|why| format!("{path}: {why}"))?;
        entries.insert(path, expected);
    }
    let not_entries = match data.get("not_entries") {
        None => Vec::new(),
        Some(paths) => paths
            .as_strings()
            .ok_or("`not_entries` is not a list of paths")?,
    };
    Ok((entries, not_entries))
}

fn expected_answer(entry: &Object) -> Result<Expected, String> {
    let object = |key: &str| match entry.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_object()
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("`{key}` is not an object")),
    };
    let reading = match entry.get("refuse") {
        Some(reason) => ExpectedReading::Refuse(reason.to_string()),
        None => ExpectedReading::Read(Box::new(ExpectedRead {
            id: text(entry, "id")?,
            entry_type: text(entry, "type")?,
            frontmatter: object("frontmatter")?.ok_or("no `frontmatter`")?,
            body_sha256: text(entry, "body_sha256")?,
            links: entry.get("links").cloned().ok_or("no `links`")?,
            may_refuse: entry.get("may_refuse").is_some_and(Json::is_truthy),
        })),
    };
    Ok(Expected {
        reading,
        meta: object("meta")?,
        meta_deleted: object("meta_deleted")?,
    })
}

fn declarations_manifest(data: &Json) -> Result<(Vec<Declaration>, Vec<String>), String> {
    let data = data.as_object().ok_or("not an object")?;
    let listed = data.get("declarations").and_then(Json::as_array);
    let mut declarations = Vec::new();
    for item in listed.ok_or("no `declarations` list")? {
        let item = item.as_object().ok_or("a declaration is not an object")?;
        declarations.push(Declaration {
            scope: text(item, "scope")?,
            path: text(item, "declaration")?,
            expected: item.get("expected").cloned().ok_or("no `expected`")?,
        });
    }
    let types = match data.get("defaults_types").filter(|types| types.is_truthy()) {
        None => Vec::new(),
        Some(types) => types
            .as_strings()
            .ok_or("`defaults_types` is not a list of types")?,
    };
    Ok((declarations, types))
}

fn text(object: &Object, key: &str) -> Result<String, String> {
    object
        .get(key)
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("no `{key}` string"))
}

fn at(path: &Path, why: impl std::fmt::Display) -> Error {
    Error::Suite(format!("{}: {why}", path.display()))
}

fn read_json(path: &Path) -> Result<Json, Error> {
    let text = fs::read_to_string(path).map_err(|e| at(path, e))?;
    Json::parse(&text).map_err(|e| at(path, e))
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
