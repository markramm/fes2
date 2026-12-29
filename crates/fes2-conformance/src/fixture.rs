//! Grade a tool on one fixture: its reads, its declarations, and the same reads with `.kb/meta/`
//! deleted.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use crate::adapter::{Adapter, AdapterError, KbCopy};
use crate::compare::{
    changed_aspects, compare_meta, compare_reading, in_any_order, joined, listed, Graded, Reading,
};
use crate::error::Error;
use crate::json::{Json, Object};
use crate::lists::{Defaults, MetaLists};
use crate::suite::Fixture;
use crate::workspace::{commit_all, copy_fixture, empty_copy};

pub(crate) type Readings = BTreeMap<String, Reading>;

/// One pass over a fixture: what the tool lists, and its reading of every entry it should list.
struct Pass {
    listing: Result<Object, AdapterError>,
    readings: Readings,
}

/// Every L0 case of `fixture`.
pub(crate) fn grade(
    fixture: &Fixture,
    lists: &MetaLists,
    adapter: &dyn Adapter,
    scratch: &Path,
) -> Result<Vec<Graded>, Error> {
    let defaults = if fixture.defaults_types.is_empty() {
        None
    } else {
        let defaults = lists.defaults();
        Some(defaults.map_err(|why| Error::Suite(format!("meta-lists.json: {why}")))?)
    };
    let given_kb = copy(fixture, scratch, "given")?;
    let given = read_pass(fixture, adapter, &given_kb);
    let declarations = adapter.declarations(&given_kb);
    let deleted_kb = copy(fixture, scratch, "meta-deleted")?;
    let deleted = read_pass(fixture, adapter, &deleted_kb);

    let mut graded = vec![check_manifest(fixture, lists), check_list(fixture, &given)];
    for (path, expected) in &fixture.entries {
        let reading = given.readings.get(path).unwrap_or(&Reading::NotAsked);
        for (aspect, problem) in compare_reading(expected, reading) {
            let case = format!("{}/{path}:{aspect}", fixture.name);
            graded.push(Graded::new(case, problem));
        }
    }
    graded.push(check_meta_deleted(fixture, &given, &deleted));
    graded.extend(check_deleted_meta(fixture, &deleted));
    graded.extend(check_declarations(fixture, defaults.as_ref(), declarations));
    Ok(graded)
}

fn copy(fixture: &Fixture, scratch: &Path, pass: &str) -> Result<KbCopy, Error> {
    let setup = |why: String| Error::Setup(format!("{} ({pass}): {why}", fixture.name));
    let prepare = || -> io::Result<KbCopy> {
        let kb = empty_copy(scratch.join(&fixture.name).join(pass), fixture.name.clone())?;
        copy_fixture(&fixture.files, &kb.dir)?;
        let meta = kb.dir.join(".kb").join("meta");
        if pass == "meta-deleted" && meta.is_dir() {
            fs::remove_dir_all(meta)?;
        }
        Ok(kb)
    };
    let kb = prepare().map_err(|e| setup(e.to_string()))?;
    commit_all(&kb.dir).map_err(setup)?;
    Ok(kb)
}

fn read_pass(fixture: &Fixture, adapter: &dyn Adapter, kb: &KbCopy) -> Pass {
    let listing = adapter.list(kb);
    let readings = if listing.is_ok() {
        read_entries(adapter, kb, fixture.entries.keys())
    } else {
        Readings::new()
    };
    Pass { listing, readings }
}

/// The tool's reading of each path.
pub(crate) fn read_entries<'a>(
    adapter: &dyn Adapter,
    kb: &KbCopy,
    paths: impl Iterator<Item = &'a String>,
) -> Readings {
    paths
        .map(|path| {
            let reading = match adapter.read(kb, path) {
                Ok(answer) => Reading::Answer(answer),
                Err(error) => Reading::Failed(error),
            };
            (path.clone(), reading)
        })
        .collect()
}

/// The suite itself: it may not expect an answer the format refuses, or name a file it lacks.
fn check_manifest(fixture: &Fixture, lists: &MetaLists) -> Graded {
    let mut wrong = Vec::new();
    for declared in fixture.declarations.iter().filter(|d| d.accepted()) {
        if let Some(reason) = lists.refusal(&declared.path) {
            let (scope, path) = (&declared.scope, &declared.path);
            wrong.push(format!(
                "{scope}: {path} is marked accepted, the format refuses it ({reason})"
            ));
        }
    }
    for path in &fixture.not_entries {
        if fixture.entries.contains_key(path) {
            wrong.push(format!("{path} is both an entry and not an entry"));
        } else if !fixture.files.join(path).is_file() {
            wrong.push(format!("not_entries names {path}, which the fixture lacks"));
        }
    }
    Graded::new(format!("{}/manifest", fixture.name), joined(wrong))
}

fn check_list(fixture: &Fixture, given: &Pass) -> Graded {
    let case = format!("{}/list", fixture.name);
    let listing = match &given.listing {
        Ok(listing) => listing,
        Err(error) => return Graded::failed(case, error.to_string()),
    };
    let Some(paths) = listing.get("paths").and_then(Json::as_strings) else {
        return Graded::failed(case, "the answer has no `paths` list of strings");
    };
    let got: BTreeSet<_> = paths.iter().collect();
    let want: BTreeSet<_> = fixture.entries.keys().collect();
    let missing: Vec<_> = want.difference(&got).collect();
    let (named, other): (Vec<&String>, Vec<&String>) = got
        .difference(&want)
        .copied()
        .partition(|path| fixture.not_entries.contains(path));
    let mut wrong = Vec::new();
    if !missing.is_empty() {
        wrong.push(format!("not listed: {}", listed(missing)));
    }
    if !named.is_empty() {
        let named = listed(named);
        wrong.push(format!(
            "lists files the suite says are not entries: {named}"
        ));
    }
    if !other.is_empty() {
        wrong.push(format!("not entries: {}", listed(other)));
    }
    Graded::new(case, joined(wrong))
}

/// Deleting `.kb/meta/` may change no content answer. The two answers are compared with each
/// other, not with the expected one, so that a known gap in an aspect cannot hide a difference.
fn check_meta_deleted(fixture: &Fixture, given: &Pass, deleted: &Pass) -> Graded {
    let mut differ = Vec::new();
    if sorted_paths(&given.listing) != sorted_paths(&deleted.listing) {
        differ.push("list".to_owned());
    }
    if let Err(error) = &deleted.listing {
        differ.push(format!("list: {error}"));
    }
    let nothing = Object::new();
    for path in fixture.entries.keys() {
        let before = given.readings.get(path).unwrap_or(&Reading::NotAsked);
        let after = deleted.readings.get(path).unwrap_or(&Reading::NotAsked);
        let (before, after) = match (before, after) {
            (Reading::Failed(before), Reading::Failed(after)) if before == after => continue,
            (_, Reading::Failed(error)) | (Reading::Failed(error), _) => {
                differ.push(format!("{path}: {error}"));
                continue;
            }
            (Reading::Answer(before), Reading::Answer(after)) => (before, after),
            (Reading::Answer(before), Reading::NotAsked) => (before, &nothing),
            (Reading::NotAsked, Reading::Answer(after)) => (&nothing, after),
            (Reading::NotAsked, Reading::NotAsked) => continue,
        };
        for (aspect, change) in changed_aspects(before, after) {
            differ.push(format!("{path}:{aspect}: {change}"));
        }
    }
    let problem = joined(differ).map(|why| format!("answers differ without .kb/meta/: {why}"));
    Graded::new(format!("{}/meta-deleted", fixture.name), problem)
}

fn sorted_paths(listing: &Result<Object, AdapterError>) -> Vec<String> {
    match listing.as_ref().ok().and_then(|answer| answer.get("paths")) {
        None | Some(Json::Null) => Vec::new(),
        Some(Json::Array(paths)) => in_any_order(paths),
        Some(other) => vec![other.to_string()],
    }
}

/// The one answer that may differ without `.kb/meta/`: the declared meta itself, which must then
/// read as unknown and never as false.
fn check_deleted_meta(fixture: &Fixture, deleted: &Pass) -> Vec<Graded> {
    let mut graded = Vec::new();
    for (path, expected) in &fixture.entries {
        let Some(want) = &expected.meta_deleted else {
            continue;
        };
        let problem = match deleted.readings.get(path) {
            Some(Reading::Answer(answer)) => compare_meta(want, answer.get("meta")),
            Some(Reading::Failed(error)) => Some(error.to_string()),
            Some(Reading::NotAsked) | None => Some("not read".to_owned()),
        };
        let case = format!("{}/meta-deleted/{path}:meta", fixture.name);
        graded.push(Graded::new(case, problem));
    }
    graded
}

fn check_declarations(
    fixture: &Fixture,
    defaults: Option<&Defaults>,
    answer: Result<Object, AdapterError>,
) -> Vec<Graded> {
    let name = &fixture.name;
    let case = format!("{name}/declarations");
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => return vec![Graded::failed(case, error.to_string())],
    };
    let Some(reported) = answer.get("declarations").and_then(Json::as_array) else {
        return vec![Graded::failed(
            case,
            "the answer has no `declarations` list",
        )];
    };
    let reported: BTreeMap<_, _> = reported.iter().filter_map(reported_declaration).collect();
    let key =
        |scope: &str, path: &str| (Json::from(scope).to_string(), Json::from(path).to_string());
    let want: Vec<_> = fixture
        .declarations
        .iter()
        .map(|d| (key(&d.scope, &d.path), d))
        .collect();
    let pair = |(scope, path): &(String, String)| format!("{scope} {path}");
    let missing: Vec<_> = want
        .iter()
        .filter(|(key, _)| !reported.contains_key(key))
        .map(|(key, _)| pair(key))
        .collect();
    let extra: Vec<_> = reported
        .keys()
        .filter(|key| !want.iter().any(|(want, _)| want == *key))
        .map(pair)
        .collect();
    let mut wrong = Vec::new();
    if !missing.is_empty() {
        wrong.push(format!("the tool does not report {}", listed(missing)));
    }
    if !extra.is_empty() {
        wrong.push(format!("the suite does not list {}", listed(extra)));
    }
    let mut graded = vec![Graded::new(case, joined(wrong))];
    if let Some(defaults) = defaults {
        for entry_type in &fixture.defaults_types {
            let problem = defaults_problem(defaults, entry_type, answer.get("defaults"));
            graded.push(Graded::new(
                format!("{name}/defaults:{entry_type}"),
                problem,
            ));
        }
    }
    for (key, declared) in &want {
        let case = format!("{name}/declarations:{}:{}", declared.scope, declared.path);
        let problem = match reported.get(key) {
            None => Some("not reported by the tool".to_owned()),
            Some(got) => {
                let right = if declared.accepted() {
                    got.as_str() == Some("accepted")
                } else {
                    got.as_object().is_some_and(|o| o.contains_key("refused"))
                };
                let expected = &declared.expected;
                (!right).then(|| format!("the tool answered {got}, expected {expected}"))
            }
        };
        graded.push(Graded::new(case, problem));
    }
    graded
}

/// `(scope, declaration)` as the tool wrote them, and its answer.
fn reported_declaration(item: &Json) -> Option<((String, String), &Json)> {
    let item = item.as_object()?;
    let part = |key: &str| item.get(key).unwrap_or(&Json::Null);
    let key = (part("scope").to_string(), part("declaration").to_string());
    Some((key, part("answer")))
}

fn defaults_problem(defaults: &Defaults, entry_type: &str, got: Option<&Json>) -> Option<String> {
    let got = got
        .and_then(Json::as_object)
        .and_then(|types| types.get(entry_type))
        .and_then(Json::as_strings);
    let Some(mut got) = got else {
        return Some("the answer has no `defaults` list for this type".to_owned());
    };
    got.sort();
    let want = defaults.expand(entry_type);
    if got == want {
        return None;
    }
    let missing: Vec<_> = want.iter().filter(|name| !got.contains(name)).collect();
    let extra: Vec<_> = got.iter().filter(|name| !want.contains(name)).collect();
    // The fields a tool writes itself are the ones it most often drops, so name them apart.
    let mut lost = defaults.writer_names.clone();
    lost.retain(|name| missing.contains(&name));
    let note = if lost.is_empty() {
        String::new()
    } else {
        format!("; writer names missing: {}", listed(lost))
    };
    Some(format!(
        "`defaults` expands to {}, expected {} (missing {}, extra {}{note})",
        listed(&got),
        listed(&want),
        listed(missing),
        listed(extra)
    ))
}
