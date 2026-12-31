//! Adds short cards to an orient brief from mounted read-only KBs that declare the `footgun` or
//! `decision_matrix` type.
//!
//! Cards are ranked by keyword overlap with the focal entry, or with the library when there is
//! none. Together they never exceed 350 words.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::read::run_scoped_query;
use fes2_index::{SemanticQueryContext, SqliteIndex};
use fes2_model::{
    Capability, EntryHit, ErrorCode, FesError, OrientSectionSpec, QueryRequest, ReadScope,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const HARD_MAX_PACK_CARD_WORDS: usize = 350;
const DEFAULT_PACK_CARD_WORDS: usize = 320;
const DEFAULT_MAX_PACK_CARDS: usize = 5;
const MAX_SNIPPET_WORDS: usize = 36;

pub(crate) struct PackCardQuery<'a> {
    pub exclude_kb: Option<&'a str>,
    pub keywords: BTreeSet<String>,
    pub max_items: usize,
    pub cap_words: usize,
    pub require_keyword_match: bool,
}

pub(crate) struct PackCardFocal<'a> {
    pub kb: Option<&'a str>,
    pub title: Option<&'a str>,
    pub fields: &'a BTreeMap<String, Value>,
}

pub(crate) fn collect_pack_cards_for_section(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    focal: &PackCardFocal<'_>,
    sec: &OrientSectionSpec,
) -> Result<Vec<EntryHit>, FesError> {
    let mut keywords = extract_focal_keywords(focal.kb, focal.title, focal.fields);
    if keywords.is_empty() {
        keywords = extract_library_keywords(scoped);
    }
    let query = PackCardQuery {
        exclude_kb: focal.kb,
        keywords,
        max_items: sec.max.unwrap_or(DEFAULT_MAX_PACK_CARDS),
        cap_words: sec
            .cap_words
            .unwrap_or(DEFAULT_PACK_CARD_WORDS)
            .min(HARD_MAX_PACK_CARD_WORDS),
        require_keyword_match: false,
    };
    collect_pack_cards(scoped, index, scope, &query)
}

pub(crate) fn collect_library_pack_cards(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
) -> Result<BTreeMap<String, Vec<EntryHit>>, FesError> {
    let mut sections = BTreeMap::new();
    let query = PackCardQuery {
        exclude_kb: None,
        keywords: extract_library_keywords(scoped),
        max_items: DEFAULT_MAX_PACK_CARDS,
        cap_words: DEFAULT_PACK_CARD_WORDS,
        require_keyword_match: false,
    };
    let cards = collect_pack_cards(scoped, index, scope, &query)?;
    if !cards.is_empty() {
        sections.insert("pack_cards".to_owned(), cards);
    }
    Ok(sections)
}

pub(crate) fn maybe_append_focal_pack_cards(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    focal: (&str, &str, &BTreeMap<String, Value>),
    remaining_words: Option<usize>,
    sections: &mut BTreeMap<String, Vec<EntryHit>>,
) -> Result<(), FesError> {
    if sections.contains_key("pack_cards") {
        return Ok(());
    }
    let cap_words = remaining_words
        .map_or(DEFAULT_PACK_CARD_WORDS, |rem| {
            rem.min(DEFAULT_PACK_CARD_WORDS)
        })
        .min(HARD_MAX_PACK_CARD_WORDS);
    if cap_words < 20 {
        return Ok(());
    }
    let (focal_kb, focal_title, focal_fields) = focal;
    let query = PackCardQuery {
        exclude_kb: Some(focal_kb),
        keywords: extract_focal_keywords(Some(focal_kb), Some(focal_title), focal_fields),
        max_items: DEFAULT_MAX_PACK_CARDS,
        cap_words,
        require_keyword_match: true,
    };
    let cards = collect_pack_cards(scoped, index, scope, &query)?;
    if !cards.is_empty() {
        sections.insert("pack_cards".to_owned(), cards);
    }
    Ok(())
}

fn collect_pack_cards(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    scope: &ReadScope,
    params: &PackCardQuery<'_>,
) -> Result<Vec<EntryHit>, FesError> {
    let pack_handles: Vec<&KbHandle> = scoped
        .authorized_handles(Capability::Read)
        .into_iter()
        .filter(|h| h.is_read_only() && scope.contains(h.name()))
        .filter(|h| params.exclude_kb.is_none_or(|ex| h.name() != ex))
        .filter(|h| {
            h.schema().types.contains_key("footgun")
                || h.schema().types.contains_key("decision_matrix")
        })
        .collect();
    if pack_handles.is_empty() || params.max_items == 0 || params.cap_words == 0 {
        return Ok(Vec::new());
    }

    let pack_names: Vec<String> = pack_handles.iter().map(|h| h.name().to_owned()).collect();
    let pack_scope = ReadScope::from_kbs(pack_names.clone());
    let req = QueryRequest {
        kbs: pack_names,
        entry_types: vec!["footgun".to_owned(), "decision_matrix".to_owned()],
        include_fields: true,
        limit: 200,
        ..QueryRequest::default()
    };
    let semantic_ctx = SemanticQueryContext::default();
    let outcome = match run_scoped_query(scoped, index, &pack_scope, &req, &semantic_ctx) {
        Ok(outcome) => outcome,
        Err(err) if err.code == ErrorCode::IndexError => return Err(err),
        // The cards are an extra: orient answers without those of a pack that refuses the query.
        Err(_) => return Ok(Vec::new()),
    };
    if outcome.hits.is_empty() {
        return Ok(Vec::new());
    }

    let mut scored: Vec<(usize, usize, usize, EntryHit)> = outcome
        .hits
        .into_iter()
        .map(|hit| {
            let (entry_ov, kb_ov) = keyword_overlap_scores(&hit, &params.keywords);
            let priority = card_base_priority(&hit);
            (entry_ov, kb_ov, priority, hit)
        })
        .collect();

    let any_entry_ov = scored.iter().any(|(eov, _, _, _)| *eov > 0);
    let any_kb_ov = scored.iter().any(|(_, kov, _, _)| *kov > 0);
    if any_entry_ov {
        scored.retain(|(eov, _, _, _)| *eov > 0);
    } else if any_kb_ov {
        scored.retain(|(_, kov, _, _)| *kov > 0);
    } else if params.require_keyword_match {
        return Ok(Vec::new());
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.entry_ref.cmp(&b.3.entry_ref))
    });

    let handle_map: BTreeMap<&str, &KbHandle> =
        pack_handles.into_iter().map(|h| (h.name(), h)).collect();
    Ok(select_budgeted_cards(
        scored,
        &handle_map,
        params.max_items,
        params.cap_words,
    ))
}

fn select_budgeted_cards(
    scored: Vec<(usize, usize, usize, EntryHit)>,
    handle_map: &BTreeMap<&str, &KbHandle>,
    max_items: usize,
    cap_words: usize,
) -> Vec<EntryHit> {
    let mut out = Vec::new();
    let mut used_words = 0usize;
    for (_, _, _, mut hit) in scored {
        if out.len() >= max_items {
            break;
        }
        let bullet = extract_compact_bullet(&hit, handle_map.get(hit.kb.as_str()).copied());
        let severity = hit
            .fields
            .get("severity")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        hit.fields.clear();
        if let Some(sev) = severity {
            hit.fields.insert("severity".to_owned(), Value::String(sev));
        }
        hit.snippet = bullet;

        let card_words = hit_card_words(&hit);
        if used_words + card_words > cap_words {
            if out.is_empty() {
                hit.snippet = hit
                    .snippet
                    .as_deref()
                    .map(|s| truncate_words(s, cap_words.saturating_sub(12).max(8)));
                out.push(hit);
            }
            break;
        }
        used_words += card_words;
        out.push(hit);
    }
    out
}

fn hit_card_words(hit: &EntryHit) -> usize {
    let title_w = hit.title.split_whitespace().count();
    let snip_w = hit
        .snippet
        .as_deref()
        .map_or(0, |s| s.split_whitespace().count());
    let overhead = 4; // entry_ref + type + severity badge
    title_w + snip_w + overhead
}

fn card_base_priority(hit: &EntryHit) -> usize {
    let type_score = if hit.entry_type == "footgun" { 4 } else { 2 };
    let sev_score = match hit.fields.get("severity").and_then(Value::as_str) {
        Some("critical") => 3,
        Some("high") => 2,
        Some("medium") => 1,
        _ => 0,
    };
    type_score + sev_score
}

fn keyword_overlap_scores(hit: &EntryHit, keywords: &BTreeSet<String>) -> (usize, usize) {
    if keywords.is_empty() {
        return (0, 0);
    }
    let mut hay_entry = BTreeSet::new();
    push_tokens(&hit.id, &mut hay_entry);
    push_tokens(&hit.title, &mut hay_entry);
    if let Some(tags) = hit.fields.get("tags").and_then(Value::as_array) {
        for tag in tags.iter().filter_map(Value::as_str) {
            push_tokens(tag, &mut hay_entry);
        }
    }
    let mut entry_score = 0usize;
    for kw in keywords {
        if hay_entry.contains(kw) {
            entry_score += 4;
        }
    }
    if let Some(summary) = hit.fields.get("summary").and_then(Value::as_str) {
        let mut hay_sec = BTreeSet::new();
        push_tokens(summary, &mut hay_sec);
        for kw in keywords {
            if !hay_entry.contains(kw) && hay_sec.contains(kw) {
                entry_score += 2;
            }
        }
    }
    let mut hay_kb = BTreeSet::new();
    push_tokens(&hit.kb, &mut hay_kb);
    let kb_score = keywords.iter().filter(|kw| hay_kb.contains(*kw)).count();
    (entry_score, kb_score)
}

fn extract_focal_keywords(
    focal_kb: Option<&str>,
    focal_title: Option<&str>,
    fields: &BTreeMap<String, Value>,
) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    if let Some(kb) = focal_kb {
        push_tokens(kb, &mut tokens);
    }
    if let Some(title) = focal_title {
        push_tokens(title, &mut tokens);
    }
    for key in ["id", "tags", "touches", "summary", "kind"] {
        if let Some(val) = fields.get(key) {
            push_json_tokens(val, &mut tokens);
        }
    }
    tokens
}

fn extract_library_keywords(scoped: &ScopedLibrary<'_>) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    for h in scoped.authorized_handles(Capability::Read) {
        if h.is_read_only() {
            continue;
        }
        push_tokens(h.name(), &mut tokens);
        if let Some(desc) = h.schema().description.as_deref() {
            push_tokens(desc, &mut tokens);
        }
    }
    tokens
}

fn push_json_tokens(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::String(s) => push_tokens(s, out),
        Value::Array(items) => {
            for item in items {
                push_json_tokens(item, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {}
    }
}

fn push_tokens(text: &str, out: &mut BTreeSet<String>) {
    for raw in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let tok = raw.to_ascii_lowercase();
        if tok.len() >= 3 && !is_stopword(&tok) {
            out.insert(tok);
        }
    }
}

fn is_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "that"
            | "this"
            | "into"
            | "over"
            | "when"
            | "not"
            | "all"
            | "use"
            | "using"
            | "add"
            | "fix"
            | "bug"
            | "item"
            | "note"
            | "backlog"
            | "footgun"
            | "decision"
            | "pattern"
            | "pack"
            | "craft"
    )
}

fn extract_compact_bullet(hit: &EntryHit, handle: Option<&KbHandle>) -> Option<String> {
    if let Some(summary) = hit
        .fields
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(truncate_words(summary, MAX_SNIPPET_WORDS));
    }
    if let Some(h) = handle {
        let full = h.root_dir().join(&hit.path);
        if let Ok(raw) = std::fs::read_to_string(full) {
            if let Some(line) = extract_action_line_from_markdown(&raw) {
                return Some(truncate_words(&line, MAX_SNIPPET_WORDS));
            }
        }
    }
    hit.snippet
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_words(s, MAX_SNIPPET_WORDS))
}

fn extract_action_line_from_markdown(raw: &str) -> Option<String> {
    let body = strip_frontmatter(raw);
    let lines: Vec<&str> = body.lines().collect();
    for heading in [
        "Idiomatic Fix",
        "Rule",
        "Decision",
        "Recommendation",
        "Wrong Agent Habit",
        "Failure Symptom",
    ] {
        for (idx, line) in lines.iter().enumerate() {
            if h2_heading_matches(line, heading) {
                if let Some(prose) = first_prose_line_in_section(&lines[idx + 1..]) {
                    return Some(prose);
                }
            }
        }
    }
    first_prose_line(body)
}

fn h2_heading_matches(line: &str, word: &str) -> bool {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("## ") {
        if rest.starts_with('#') {
            return false;
        }
        return rest.trim().starts_with(word);
    }
    false
}

fn strip_frontmatter(raw: &str) -> &str {
    let trimmed = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"));
    let Some(rest) = trimmed else {
        return raw;
    };
    rest.find("\n---").map_or(raw, |idx| &rest[idx + 4..])
}

fn first_prose_line_in_section(lines: &[&str]) -> Option<String> {
    for line in lines {
        let t = line.trim();
        if t.starts_with("## ") && !t.starts_with("###") {
            break;
        }
        if let Some(cleaned) = clean_prose_line(t) {
            return Some(cleaned);
        }
    }
    None
}

fn first_prose_line(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(cleaned) = clean_prose_line(line.trim()) {
            return Some(cleaned);
        }
    }
    None
}

fn clean_prose_line(t: &str) -> Option<String> {
    if t.is_empty()
        || t.starts_with('#')
        || t.starts_with("```")
        || t.starts_with("---")
        || t.starts_with('|')
    {
        return None;
    }
    let cleaned = t
        .trim_start_matches(['-', '*', ' '])
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')
        .trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn truncate_words(text: &str, max_words: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= max_words {
        return words.join(" ");
    }
    format!("{}...", words[..max_words].join(" "))
}

#[cfg(test)]
mod tests {
    use super::extract_action_line_from_markdown;

    #[test]
    fn pack_cards_match_whole_heading_lines_not_tails() {
        for heading in [
            "## Decision",
            "## Decision Rule",
            "## Rule",
            "## Rules",
            "## Recommendations",
        ] {
            let md = format!(
                "---\nid: t\ntitle: T\ntype: decision_matrix\n---\n\n# T\n\n{heading}\n\nPrefer boring Rust over clever macros.\n"
            );
            let got = extract_action_line_from_markdown(&md).unwrap();
            assert_eq!(
                got, "Prefer boring Rust over clever macros.",
                "heading '{heading}' returned '{got}'"
            );
        }
    }

    #[test]
    fn pack_cards_skip_table_rows_in_section() {
        let md = "\
---
id: t
title: T
type: decision_matrix
---

# T

## Decision Rule

| Option | Use When |
| --- | --- |
| A | Always |

Choose A when latency matters.
";
        let got = extract_action_line_from_markdown(md).unwrap();
        assert_eq!(got, "Choose A when latency matters.");
    }

    #[test]
    fn pack_cards_table_only_section_never_yields_table_row() {
        let md = "\
---
id: t
title: T
type: decision_matrix
---

# T

## Decision Rule

| Option | Use When |
| --- | --- |
| A | Always |

## Notes

Fallback note line.
";
        let got = extract_action_line_from_markdown(md).unwrap();
        assert_eq!(got, "Fallback note line.");
        assert!(!got.starts_with('|'));
    }
}
