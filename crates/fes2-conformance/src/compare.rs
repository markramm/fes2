//! Compare a tool's answers with the expected ones, and with each other.

use std::collections::{BTreeMap, BTreeSet};

use crate::adapter::AdapterError;
use crate::jcs::sha256_hex;
use crate::json::{Json, Object};
use crate::suite::{Expected, ExpectedRead, ExpectedReading};

/// One case and, when it failed, why.
#[derive(Debug, Clone)]
pub(crate) struct Graded {
    pub(crate) case: String,
    pub(crate) problem: Option<String>,
}

impl Graded {
    pub(crate) fn new(case: impl Into<String>, problem: Option<String>) -> Self {
        Self {
            case: case.into(),
            problem,
        }
    }

    pub(crate) fn failed(case: impl Into<String>, why: impl Into<String>) -> Self {
        Self::new(case, Some(why.into()))
    }
}

/// What came of asking for one entry.
#[derive(Debug)]
pub(crate) enum Reading {
    /// The tool could not even list the KB, so nobody asked.
    NotAsked,
    Failed(AdapterError),
    Answer(Object),
}

pub(crate) const READ_ASPECTS: [&str; 5] = ["id", "type", "frontmatter", "body", "links"];
/// The members of `meta`. All but `fields` are lists in which order does not count.
pub(crate) const META_KEYS: [&str; 8] = [
    "fields",
    "unknown",
    "current",
    "history",
    "stale",
    "orphaned",
    "duplicates",
    "both",
];

type Aspects = Vec<(&'static str, Option<String>)>;

/// Text for a list in a message.
pub(crate) fn listed<T: std::fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
    let items: Vec<_> = items.into_iter().map(|item| item.to_string()).collect();
    format!("[{}]", items.join(", "))
}

/// Join the parts that say something; `None` when no part does.
pub(crate) fn joined(parts: Vec<String>) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// `value` as text, with a missing one as `null`.
fn shown(value: Option<&Json>) -> String {
    value.unwrap_or(&Json::Null).to_string()
}

/// The verdict on every aspect of one entry.
pub(crate) fn compare_reading(expected: &Expected, reading: &Reading) -> Aspects {
    let failed = match reading {
        Reading::Answer(answer) => return compare_answer(expected, answer),
        Reading::NotAsked => "not read".to_owned(),
        Reading::Failed(error) => error.to_string(),
    };
    all_failed(expected, &failed)
}

fn all_failed(expected: &Expected, why: &str) -> Aspects {
    let aspects: &[&'static str] = match expected.reading {
        ExpectedReading::Refuse(_) => &["refuse"],
        ExpectedReading::Read(_) => &READ_ASPECTS,
    };
    let meta = expected.meta.is_some().then_some("meta");
    let aspects = aspects.iter().copied().chain(meta);
    aspects.map(|a| (a, Some(why.to_owned()))).collect()
}

fn compare_answer(expected: &Expected, answer: &Object) -> Aspects {
    let refusal = answer.get("refuse");
    let want = match &expected.reading {
        ExpectedReading::Refuse(reason) => {
            let read = || format!("the tool read the file; a refusal is expected ({reason})");
            return vec![("refuse", refusal.is_none().then(read))];
        }
        ExpectedReading::Read(want) => want,
    };
    if let Some(reason) = refusal {
        if want.may_refuse {
            return vec![("refuse", None)];
        }
        return all_failed(expected, &format!("the tool refused the file: {reason}"));
    }
    let same_text = |key: &str, want: &str| {
        let got = answer.get(key);
        let differs = got.and_then(Json::as_str) != Some(want);
        differs.then(|| format!("got {}, expected {want:?}", shown(got)))
    };
    let (got_links, want_links) = (links(answer.get("links")), links(Some(&want.links)));
    let links_differ = got_links != want_links;
    let mut aspects = vec![
        ("id", same_text("id", &want.id)),
        ("type", same_text("type", &want.entry_type)),
        ("frontmatter", compare_frontmatter(want, answer)),
        ("body", compare_body(want, answer)),
        (
            "links",
            links_differ
                .then(|| format!("got {}, expected {}", listed(got_links), listed(want_links))),
        ),
    ];
    if let Some(meta) = &expected.meta {
        aspects.push(("meta", compare_meta(meta, answer.get("meta"))));
    }
    aspects
}

fn compare_frontmatter(want: &ExpectedRead, answer: &Object) -> Option<String> {
    let got = answer.get("frontmatter");
    let Some(got) = got.and_then(Json::as_object) else {
        return Some(format!("got {}, expected a mapping", shown(got)));
    };
    let want = &want.frontmatter;
    let keys: BTreeSet<_> = got.keys().chain(want.keys()).collect();
    let mut differences = Vec::new();
    for key in keys {
        match (got.get(key), want.get(key)) {
            (None, _) => differences.push(format!("{key}: missing")),
            (Some(got), None) => differences.push(format!("{key}: not in the file ({got})")),
            (Some(got), Some(want)) if got != want => {
                differences.push(format!("{key}: got {got}, expected {want}"));
            }
            (Some(_), Some(_)) => {}
        }
    }
    joined(differences)
}

fn compare_body(want: &ExpectedRead, answer: &Object) -> Option<String> {
    let got = match body_sha256(answer) {
        Ok(hash) => hash,
        Err(other) => return Some(format!("got {other}, expected a string")),
    };
    (got != want.body_sha256).then(|| format!("body sha256 {got}, expected {}", want.body_sha256))
}

/// The hash of the body, which a tool may answer in place of the text; or what it answered that
/// is neither.
fn body_sha256(answer: &Object) -> Result<String, String> {
    match answer.get("body").unwrap_or(&Json::Null) {
        Json::Str(body) => Ok(sha256_hex(body.as_bytes())),
        Json::Null => answer
            .get("body_sha256")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "no body".to_owned()),
        other @ (Json::Bool(_)
        | Json::Int(_)
        | Json::Float(_)
        | Json::Array(_)
        | Json::Object(_)) => Err(other.to_string()),
    }
}

/// Links as a set, each with exactly the four members that are part of the reading.
fn links(links: Option<&Json>) -> BTreeSet<String> {
    let Some(items) = links.and_then(Json::as_array) else {
        return BTreeSet::from([shown(links)]);
    };
    let member = |link: &Object, key: &str| {
        let value = link.get(key).cloned().unwrap_or(Json::Null);
        (key.to_owned(), value)
    };
    let one = |link: &Json| match link.as_object() {
        None => link.to_string(),
        Some(link) => {
            let kept = ["via", "target", "kb", "relation"].map(|key| member(link, key));
            Json::Object(Object::from(kept)).to_string()
        }
    };
    items.iter().map(one).collect()
}

/// Compare a rebuilt `meta`. In `fields` a position is an identity, so it compares exactly; the
/// other members are lists of ids or paths in any order.
pub(crate) fn compare_meta(want: &Object, got: Option<&Json>) -> Option<String> {
    let Some(got) = got.and_then(Json::as_object) else {
        return Some(format!("got {}, expected a `meta` mapping", shown(got)));
    };
    let mut differences = Vec::new();
    for key in META_KEYS {
        let empty = if key == "fields" {
            Json::Object(Object::new())
        } else {
            Json::Array(Vec::new())
        };
        let (have, need) = (got.get(key), want.get(key).unwrap_or(&empty));
        let same = if key == "fields" {
            have == Some(need)
        } else {
            let sorted = |value: &Json| Some(in_any_order(value.as_array()?));
            have.and_then(sorted)
                .is_some_and(|have| Some(have) == sorted(need))
        };
        if !same {
            differences.push(format!("{key}: got {}, expected {need}", shown(have)));
        }
    }
    joined(differences)
}

/// A list as text that is equal for two lists with the same items, repeats counted.
pub(crate) fn in_any_order(items: &[Json]) -> Vec<String> {
    let mut items: Vec<_> = items.iter().map(Json::to_string).collect();
    items.sort();
    items
}

/// Every aspect of an answer as one text, for comparing two answers of the same tool.
pub(crate) fn aspects_of(answer: &Object) -> BTreeMap<&'static str, String> {
    if let Some(reason) = answer.get("refuse") {
        return BTreeMap::from([("refuse", reason.to_string())]);
    }
    // The answers must be equal, so a text and its hash are two answers.
    let body = match answer.get("body") {
        Some(Json::Str(body)) => format!("sha256 {}", sha256_hex(body.as_bytes())),
        other => shown(answer.get("body_sha256").or(other)),
    };
    BTreeMap::from([
        ("id", shown(answer.get("id"))),
        ("type", shown(answer.get("type"))),
        ("frontmatter", shown(answer.get("frontmatter"))),
        ("body", body),
        ("links", listed(links(answer.get("links")))),
    ])
}

/// The aspects in which two answers of the same tool differ, each with both texts.
pub(crate) fn changed_aspects(before: &Object, after: &Object) -> Vec<(&'static str, String)> {
    let (before, after) = (aspects_of(before), aspects_of(after));
    let names: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    let text = |of: &BTreeMap<_, String>, name| of.get(name).cloned().unwrap_or("nothing".into());
    names
        .into_iter()
        .filter(|name| before.get(name) != after.get(name))
        .map(|name| {
            (
                name,
                format!("{} became {}", text(&before, name), text(&after, name)),
            )
        })
        .collect()
}
