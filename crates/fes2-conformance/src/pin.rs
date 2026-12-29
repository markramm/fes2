//! Grade `pin`, the one write of L0+: the tool puts the id it reads into each file that has none
//! and changes no other byte.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;

use crate::adapter::{Adapter, KbCopy};
use crate::compare::{changed_aspects, compare_meta, in_any_order, listed, Graded, Reading};
use crate::fixture::{read_entries, Readings};
use crate::json::{Json, Object};
use crate::suite::{Expected, Fixture};
use crate::workspace::{all_bytes, commit_all, copy_files, empty_copy};

type Files = BTreeMap<String, Vec<u8>>;

/// What the suite expects of `pin` on one fixture.
struct Plan<'a> {
    /// The entries that need an id, and the id the format gives each.
    targets: BTreeMap<&'a str, &'a str>,
    /// The whole file expected for each target.
    goldens: Files,
    /// Extra files added to the copy that the tool must refuse: what they hold and the answer.
    refusals: BTreeMap<String, (String, Json)>,
    /// Every path to read before and after.
    paths: BTreeSet<String>,
}

/// Everything a tool says about a KB.
struct Snapshot {
    listed: BTreeSet<String>,
    readings: Readings,
    declarations: Vec<String>,
    /// By type, as sets. `None` when the answer has no `defaults`.
    defaults: Option<BTreeMap<String, BTreeSet<String>>>,
}

/// The `<fixture>/pin/` cases.
pub(crate) fn grade(fixture: &Fixture, adapter: &dyn Adapter, scratch: &Path) -> Vec<Graded> {
    let prefix = format!("{}/pin", fixture.name);
    let prepared = plan(fixture).and_then(|plan| {
        let (kb, before) = prepare(fixture, &plan, scratch)?;
        Ok((plan, kb, before))
    });
    let (plan, kb, before) = match prepared {
        Ok(prepared) => prepared,
        Err(why) => return vec![Graded::failed(format!("{prefix}/manifest"), why)],
    };
    let run = || -> Result<_, String> {
        let old = snapshot(adapter, &kb, &plan.paths)?;
        let refused = adapter.pin(&kb).map_err(|e| e.to_string())?;
        let after = all_bytes(&kb.dir).map_err(|e| e.to_string())?;
        let new = snapshot(adapter, &kb, &plan.paths)?;
        Ok((old, refused, after, new))
    };
    let (old, refused, after, new) = match run() {
        Ok(answers) => answers,
        Err(why) => return vec![Graded::failed(format!("{prefix}/adapter"), why)],
    };

    let wrong = wrong_files(&plan, &before, &after, &old, &refused);
    let problem = (!wrong.is_empty()).then(|| format!("wrong file set: {}", listed(wrong)));
    let mut graded = vec![Graded::new(format!("{prefix}/files"), problem)];
    for (path, (_, want)) in &plan.refusals {
        let got = refused.get(path);
        let shown = got.unwrap_or(&Json::Null);
        let problem = (got != Some(want)).then(|| format!("got {shown}, expected {want}"));
        graded.push(Graded::new(format!("{prefix}/{path}:refuse"), problem));
    }
    let nothing = Vec::new();
    for (path, id) in &plan.targets {
        // The tool's own answers are graded only where it gave them.
        let (Some(Reading::Answer(read)), Some(Reading::Answer(_))) =
            (old.readings.get(*path), new.readings.get(*path))
        else {
            continue;
        };
        let bytes = after.get(*path).unwrap_or(&nothing);
        let original = before.get(*path).unwrap_or(&nothing);
        let problem = line_problem(original, bytes, read.get("id"));
        graded.push(Graded::new(format!("{prefix}/{path}:line"), problem));
        let right = plan.goldens.get(*path) == Some(bytes);
        let problem = (!right).then(|| format!("expected the pin for {id:?}"));
        graded.push(Graded::new(format!("{prefix}/{path}:value"), problem));
    }
    let differ = changed_answers(&plan, &old, &new);
    let problem = (!differ.is_empty()).then(|| format!("pin changed reads: {}", listed(differ)));
    graded.push(Graded::new(format!("{prefix}/reads"), problem));
    graded
}

fn plan(fixture: &Fixture) -> Result<Plan<'_>, String> {
    let mut targets = BTreeMap::new();
    for (path, expected) in &fixture.entries {
        if let Expected::Read(read) = expected {
            if !read.frontmatter.contains_key("id") {
                targets.insert(path.as_str(), read.id.as_str());
            }
        }
    }
    let mut goldens = Files::new();
    if fixture.pin.is_dir() {
        goldens = all_bytes(&fixture.pin).map_err(|e| e.to_string())?;
        goldens.retain(|path, _| path.ends_with(".md"));
    }
    let refusals = read_refusals(&fixture.pin.join("refusals.json"))?;
    let golden_paths: BTreeSet<_> = goldens.keys().map(String::as_str).collect();
    let target_paths: BTreeSet<_> = targets.keys().copied().collect();
    let odd: Vec<_> = golden_paths.symmetric_difference(&target_paths).collect();
    if !odd.is_empty() {
        return Err(format!(
            "pin goldens differ from id-less entries: {}",
            listed(odd)
        ));
    }
    let paths = fixture.entries.keys().chain(refusals.keys());
    Ok(Plan {
        paths: paths.cloned().collect(),
        targets,
        goldens,
        refusals,
    })
}

fn read_refusals(file: &Path) -> Result<BTreeMap<String, (String, Json)>, String> {
    if !file.exists() {
        return Ok(BTreeMap::new());
    }
    let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let data = Json::parse(&text).map_err(|e| format!("refusals.json: {e}"))?;
    let cases = data.as_object().ok_or("refusals.json: not an object")?;
    let mut refusals = BTreeMap::new();
    for (path, case) in cases {
        let case = case.as_object();
        let input = case.and_then(|case| case.get("input")?.as_str());
        let expected = case.and_then(|case| case.get("expected"));
        let (Some(input), Some(expected)) = (input, expected) else {
            return Err(format!(
                "refusals.json: {path} needs `input` and `expected`"
            ));
        };
        if path.contains(['/', '\\']) || !path.ends_with(".md") {
            return Err(format!("refusals.json: {path} is not a Markdown file name"));
        }
        refusals.insert(path.clone(), (input.to_owned(), expected.clone()));
    }
    Ok(refusals)
}

/// Make the copy, and check that each golden adds the one line it should.
fn prepare(fixture: &Fixture, plan: &Plan, scratch: &Path) -> Result<(KbCopy, Files), String> {
    let text = |e: std::io::Error| e.to_string();
    let scratch = scratch.join(&fixture.name).join("pin");
    let kb = empty_copy(scratch, fixture.name.clone()).map_err(text)?;
    copy_files(&fixture.files, &kb.dir).map_err(text)?;
    for (path, (input, _)) in &plan.refusals {
        // `create_new`: a refusal may not replace a file of the fixture.
        let mut file = fs::File::create_new(kb.dir.join(path)).map_err(text)?;
        file.write_all(input.as_bytes()).map_err(text)?;
    }
    commit_all(&kb.dir)?;
    let before = all_bytes(&kb.dir).map_err(text)?;
    for (path, id) in &plan.targets {
        let original = before
            .get(*path)
            .ok_or_else(|| format!("{path}: the fixture has no such file"))?;
        let pinned = with_id(original, id).ok_or_else(|| format!("{path}: no frontmatter"))?;
        if plan.goldens.get(*path) != Some(&pinned) {
            return Err(format!(
                "{path}: the golden must add only the last line for {id:?}"
            ));
        }
    }
    Ok((kb, before))
}

fn snapshot(
    adapter: &dyn Adapter,
    kb: &KbCopy,
    paths: &BTreeSet<String>,
) -> Result<Snapshot, String> {
    let listing = adapter.list(kb).map_err(|e| e.to_string())?;
    let readings = read_entries(adapter, kb, paths.iter());
    let listed = listing.get("paths").and_then(Json::as_strings);
    let listed = listed.ok_or("`list` must answer a list of paths")?;
    let answer = adapter.declarations(kb).map_err(|e| e.to_string())?;
    let declarations = answer.get("declarations").and_then(Json::as_array);
    let declarations = declarations.ok_or("`declarations` must answer a list of declarations")?;
    let defaults = match answer.get("defaults") {
        None => None,
        Some(defaults) => {
            let mut by_type = BTreeMap::new();
            for (name, fields) in defaults.as_object().ok_or("`defaults` must be an object")? {
                let fields = fields.as_strings();
                let fields = fields.ok_or("each of `defaults` must be a list of strings")?;
                by_type.insert(name.clone(), fields.into_iter().collect());
            }
            Some(by_type)
        }
    };
    Ok(Snapshot {
        listed: listed.into_iter().collect(),
        readings,
        declarations: in_any_order(declarations),
        defaults,
    })
}

/// Files written that should not be, or the reverse. This looks at the folder, not at the tool's
/// account of what it did: a refusal, an id already there and a non-entry all mean no write.
fn wrong_files(
    plan: &Plan,
    before: &Files,
    after: &Files,
    old: &Snapshot,
    refused: &Object,
) -> BTreeSet<String> {
    let all: BTreeSet<_> = before.keys().chain(after.keys()).cloned().collect();
    let mut wrong = BTreeSet::new();
    for path in all {
        let changed = before.get(&path) != after.get(&path);
        let came_or_went = before.contains_key(&path) != after.contains_key(&path);
        if came_or_went || changed != plan.targets.contains_key(path.as_str()) {
            wrong.insert(path);
        }
    }
    // An entry the tool does not list, and a listed file that is neither an entry nor refused.
    let refusable = |path: &String| plan.refusals.contains_key(path);
    wrong.extend(
        plan.paths
            .difference(&old.listed)
            .filter(|p| !refusable(p))
            .cloned(),
    );
    wrong.extend(old.listed.difference(&plan.paths).cloned());
    wrong.extend(refused.keys().filter(|p| !refusable(p)).cloned());
    wrong
}

/// Every answer that changed. Only the new `id` may, even where the old answer was a known gap.
fn changed_answers(plan: &Plan, old: &Snapshot, new: &Snapshot) -> Vec<String> {
    let mut differ = Vec::new();
    if old.listed != new.listed {
        let paths = old.listed.symmetric_difference(&new.listed);
        differ.push(format!("list: {}", listed(paths)));
    }
    if old.declarations != new.declarations {
        differ.push("declarations".to_owned());
    }
    if old.defaults != new.defaults {
        differ.push("defaults".to_owned());
    }
    for path in &plan.paths {
        let (before, after) = match (old.readings.get(path), new.readings.get(path)) {
            (Some(Reading::Answer(before)), Some(Reading::Answer(after))) => (before, after),
            (Some(Reading::Failed(error)), _) | (_, Some(Reading::Failed(error))) => {
                differ.push(format!("{path}: {error}"));
                continue;
            }
            _ => continue,
        };
        let mut wanted = before.clone();
        if plan.targets.contains_key(path.as_str()) {
            match before.get("frontmatter").and_then(Json::as_object) {
                Some(fields) if !fields.contains_key("id") => {
                    let mut fields = fields.clone();
                    let id = before.get("id").cloned().unwrap_or(Json::Null);
                    fields.insert("id".to_owned(), id);
                    wanted.insert("frontmatter".to_owned(), fields.into());
                }
                _ => differ.push(format!("{path}:frontmatter before pin")),
            }
        }
        let changed = changed_aspects(&wanted, after);
        differ.extend(
            changed
                .into_iter()
                .map(|(aspect, _)| format!("{path}:{aspect}")),
        );
        let same_meta = match (before.get("meta"), after.get("meta")) {
            (None, None) => true,
            (before, after) => before
                .and_then(Json::as_object)
                .is_some_and(|before| compare_meta(before, after).is_none()),
        };
        if !same_meta {
            differ.push(format!("{path}:meta"));
        }
    }
    differ
}

/// `original` with `id` as the last line of its frontmatter, in that block's line ending.
fn with_id(original: &[u8], id: &str) -> Option<Vec<u8>> {
    let close = original.windows(4).position(|bytes| bytes == b"\n---")?;
    let (head, tail) = original.split_at(close + 1);
    let ending = if head.ends_with(b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let line = format!("id: {}{ending}", yaml_scalar(id));
    Some([head, line.as_bytes(), tail].concat())
}

/// The spelling `pin` must use: plain when no YAML reader could take it for anything but text.
fn yaml_scalar(id: &str) -> String {
    let words = ["y", "n", "yes", "no", "on", "off", "true", "false", "null"];
    let plain = id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !words.contains(&id.to_ascii_lowercase().as_str());
    if plain {
        id.to_owned()
    } else {
        format!("'{}'", id.replace('\'', "''"))
    }
}

fn is_line_break(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn line_problem(original: &[u8], bytes: &[u8], id: Option<&Json>) -> Option<String> {
    let id = id
        .and_then(Json::as_str)
        .filter(|id| !id.is_empty() && !id.contains(is_line_break));
    let Some(id) = id else {
        return Some("the read before pin gave no id of one line".to_owned());
    };
    if with_id(original, id).as_deref() == Some(bytes) {
        return None;
    }
    if has_numbered_id(bytes, id) {
        return Some("collision: pin must not add a numeric suffix".to_owned());
    }
    Some(format!(
        "expected only one last id line with the reader's value {id:?}"
    ))
}

fn has_numbered_id(bytes: &[u8], id: &str) -> bool {
    String::from_utf8_lossy(bytes).lines().any(|line| {
        line.strip_prefix("id: ")
            .and_then(|value| value.trim_matches('\'').strip_prefix(id)?.strip_prefix('-'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}
