//! The vectors under `meta/` that can be checked without the tool: is each one well-formed, and
//! is its answer the one the format gives?

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::compare::{listed, Graded, META_KEYS};
use crate::jcs::{jcs, sha256_hex};
use crate::json::{Json, Object};
use crate::ledger::{ledger_name, read_ledger_name, same_ledger, LedgerName};

/// The vector files of one class that are JSON objects, by name.
type Vectors = BTreeMap<String, Object>;

/// Read a folder of vectors. Anything in it that is not a JSON object in a `.json` file fails as
/// a case of its own; hidden files are an editor's or the OS's, and are skipped.
fn read_vectors(dir: &Path, class: &str, graded: &mut Vec<Graded>) -> Vectors {
    let mut vectors = Vectors::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return vectors;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = crate::suite::file_name(&path);
        if name.starts_with('.') {
            continue;
        }
        let Some(stem) = name.strip_suffix(".json").filter(|_| path.is_file()) else {
            let why = "not a vector: a vector is a `<name>.json` file";
            graded.push(Graded::failed(format!("{class}/{name}"), why));
            continue;
        };
        let read = fs::read_to_string(&path).map_err(|e| e.to_string());
        match read.and_then(|text| Json::parse(&text).map_err(|e| e.to_string())) {
            Ok(Json::Object(vector)) => {
                vectors.insert(stem.to_owned(), vector);
            }
            Ok(other) => graded.push(Graded::failed(
                format!("{class}/{stem}"),
                format!("not a vector: {}, not an object", other.kind()),
            )),
            Err(why) => graded.push(Graded::failed(
                format!("{class}/{stem}"),
                format!("not a vector: not a JSON document ({why})"),
            )),
        }
    }
    vectors
}

fn has_keys(object: &Object, keys: &[&str]) -> bool {
    object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key))
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Json::as_str)
}

// --- hash/ ---------------------------------------------------------------------------------------

/// `hash/<vector>`: `jcs` is the canonical form of `json`, `value_hash` is its SHA-256, and the
/// vectors it names have the same hash or another one.
pub(crate) fn check_hash(dir: &Path) -> Vec<Graded> {
    let mut graded = Vec::new();
    let mut vectors = Vectors::new();
    for (name, vector) in read_vectors(dir, "hash", &mut graded) {
        match hash_shape_problem(&vector) {
            None => {
                vectors.insert(name, vector);
            }
            Some(why) => {
                let why = format!("not a vector: {why}");
                graded.push(Graded::failed(format!("hash/{name}"), why));
            }
        }
    }
    for (name, vector) in &vectors {
        let problem = hash_problem(vector).or_else(|| related_problem(vector, &vectors));
        graded.push(Graded::new(format!("hash/{name}"), problem));
    }
    graded
}

fn hash_shape_problem(vector: &Object) -> Option<String> {
    let allowed = [
        "description",
        "input",
        "expected",
        "same_hash_as",
        "differs_from",
    ];
    if let Some(key) = vector.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Some(format!("unknown key {key:?}"));
    }
    if text(vector, "description").is_none() {
        return Some("no `description` string".to_owned());
    }
    let input = vector.get("input").and_then(Json::as_object);
    if !input.is_some_and(is_hash_input) {
        return Some(
            "`input` needs exactly one of `yaml` or `entry`, a string; and optionally `item_of`, \
             a string, and `declared`, a list of strings"
                .to_owned(),
        );
    }
    let Some(expected) = vector.get("expected").and_then(Json::as_object) else {
        return Some("no `expected` object".to_owned());
    };
    let refuses = has_keys(expected, &["refuse"]) && text(expected, "refuse").is_some();
    let answers = has_keys(expected, &["json", "jcs", "value_hash"])
        && text(expected, "jcs").is_some()
        && text(expected, "value_hash").is_some();
    if !refuses && !answers {
        return Some(
            "`expected` must be {json, jcs, value_hash}, the last two strings, or {refuse}, a \
             reason class"
                .to_owned(),
        );
    }
    ["same_hash_as", "differs_from"]
        .into_iter()
        .find(|key| vector.contains_key(*key) && text(vector, key).is_none())
        .map(|key| format!("`{key}` must name a vector"))
}

fn is_hash_input(input: &Object) -> bool {
    let known = ["yaml", "entry", "item_of", "declared"];
    let one_source = input.contains_key("yaml") != input.contains_key("entry");
    let is_text = |key| !input.contains_key(key) || text(input, key).is_some();
    let declared = input.get("declared");
    input.keys().all(|key| known.contains(&key.as_str()))
        && one_source
        && ["yaml", "entry", "item_of"].into_iter().all(is_text)
        && declared.is_none_or(|declared| declared.as_strings().is_some())
}

fn value_hash(vector: &Object) -> Option<&str> {
    text(vector.get("expected")?.as_object()?, "value_hash")
}

fn hash_problem(vector: &Object) -> Option<String> {
    let expected = vector.get("expected").and_then(Json::as_object)?;
    let (json, want_jcs) = (expected.get("json")?, text(expected, "jcs")?);
    let got = match jcs(json) {
        Ok(got) => got,
        Err(why) => return Some(format!("expected.json has no canonical form: {why}")),
    };
    if got != want_jcs {
        return Some(format!(
            "JCS of expected.json is {got:?}, the vector says {want_jcs:?}"
        ));
    }
    let got = format!("sha256:{}", sha256_hex(got.as_bytes()));
    let want = text(expected, "value_hash")?;
    (got != want).then(|| format!("value_hash is {want}, the JCS bytes hash to {got}"))
}

fn related_problem(vector: &Object, vectors: &Vectors) -> Option<String> {
    for (relation, equal) in [("same_hash_as", true), ("differs_from", false)] {
        let Some(name) = text(vector, relation) else {
            continue;
        };
        let Some(other) = vectors.get(name) else {
            return Some(format!("{relation} names {name:?}, which is not a vector"));
        };
        if (value_hash(other) == value_hash(vector)) != equal {
            let how = if equal { "differs from" } else { "equals" };
            return Some(format!("value_hash {how} {name}'s"));
        }
    }
    None
}

// --- filename/, parse/, rebuild/, convert/, inline/ ----------------------------------------------

/// Vectors with exactly `description`, `input` and `expected`; any other file fails.
fn read_plain_vectors(
    dir: &Path,
    class: &str,
    graded: &mut Vec<Graded>,
) -> BTreeMap<String, (Object, Object)> {
    let mut vectors = BTreeMap::new();
    for (name, vector) in read_vectors(dir, class, graded) {
        let object = |key: &str| vector.get(key).and_then(Json::as_object).cloned();
        let shaped = has_keys(&vector, &["description", "input", "expected"])
            && text(&vector, "description").is_some();
        match (shaped, object("input"), object("expected")) {
            (true, Some(input), Some(expected)) => {
                vectors.insert(name, (input, expected));
            }
            _ => {
                let why = "not a vector: needs exactly description, input, expected";
                graded.push(Graded::failed(format!("{class}/{name}"), why));
            }
        }
    }
    vectors
}

/// `filename/<vector>`: the answer is the one this crate's own reading of the naming rule gives.
pub(crate) fn check_filename(dir: &Path) -> Vec<Graded> {
    let mut graded = Vec::new();
    for (name, (input, expected)) in read_plain_vectors(dir, "filename", &mut graded) {
        let problem = filename_problem(&input, &expected);
        graded.push(Graded::new(format!("filename/{name}"), problem));
    }
    graded
}

fn filename_problem(input: &Object, expected: &Object) -> Option<String> {
    let only = |object: &Object| {
        let (key, value) = object.first_key_value()?;
        (object.len() == 1).then(|| (key.clone(), value.clone()))
    };
    let (asked, answer) = match (only(input), only(expected)) {
        (Some((key, value)), Some(answer)) => (question(&key, &value), answer),
        _ => (None, (String::new(), Json::Null)),
    };
    let Some(got) = asked.filter(|got| got.kinds.contains(&answer.0.as_str())) else {
        return Some(
            "not a vector: input/expected is none of id/name, name/{id|hashed|refuse}, \
             ids/same_ledger"
                .to_owned(),
        );
    };
    let (key, value) = answer;
    let same = got.key == key && got.value == value;
    (!same).then(|| {
        format!(
            "the rule gives {}: {}, the vector says {key}: {value}",
            got.key, got.value
        )
    })
}

struct FilenameAnswer {
    /// The answers a vector may give to this question.
    kinds: &'static [&'static str],
    key: &'static str,
    value: Json,
}

fn question(key: &str, value: &Json) -> Option<FilenameAnswer> {
    match key {
        "id" => Some(FilenameAnswer {
            kinds: &["name"],
            key: "name",
            value: ledger_name(value.as_str()?).into(),
        }),
        "name" => {
            let (key, value) = match read_ledger_name(value.as_str()?) {
                LedgerName::Direct(id) => ("id", id.into()),
                LedgerName::Hashed => ("hashed", true.into()),
                LedgerName::Refused => ("refuse", "not_a_ledger_name".into()),
            };
            Some(FilenameAnswer {
                kinds: &["id", "hashed", "refuse"],
                key,
                value,
            })
        }
        "ids" => {
            let ids = value.as_strings()?;
            let [a, b] = ids.as_slice() else { return None };
            Some(FilenameAnswer {
                kinds: &["same_ledger"],
                key: "same_ledger",
                value: same_ledger(a, b).into(),
            })
        }
        _ => None,
    }
}

const ENTRY_INPUT: &[&str] = &["entry", "declared", "ledger"];

/// `parse/`, `rebuild/`, `convert/` and `inline/`: only the shape. Reading them needs a YAML or a
/// ledger reader, which each tool's own tests have.
pub(crate) fn check_shapes(dir: &Path, class: &str) -> Vec<Graded> {
    let (input_keys, expected_keys): (&[&str], &[&str]) = match class {
        "parse" => (&["text"], &["records", "skipped"]),
        "convert" => (ENTRY_INPUT, &["file", "records", "skipped", "kept"]),
        "inline" => (
            ENTRY_INPUT,
            &[
                "file",
                "frontmatter",
                "inlined",
                "both",
                "stale",
                "orphaned",
            ],
        ),
        _ => (ENTRY_INPUT, &META_KEYS),
    };
    let mut graded = Vec::new();
    for (name, (input, expected)) in read_plain_vectors(dir, class, &mut graded) {
        let shaped = has_keys(&input, input_keys) && has_keys(&expected, expected_keys);
        let problem = (!shaped).then(|| {
            let (input, expected) = (listed(input_keys), listed(expected_keys));
            format!("not a vector: input needs {input}, expected {expected}")
        });
        graded.push(Graded::new(format!("{class}/{name}"), problem));
    }
    graded
}

/// The `rebuild/` vectors whose values can be graded: those in the right shape.
pub(crate) fn rebuild_vectors(dir: &Path) -> BTreeMap<String, (Object, Object)> {
    let mut vectors = read_plain_vectors(dir, "rebuild", &mut Vec::new());
    vectors.retain(|_, (input, expected)| {
        has_keys(input, ENTRY_INPUT) && has_keys(expected, &META_KEYS)
    });
    vectors
}
