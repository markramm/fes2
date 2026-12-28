//! Parses YAML 1.2 (Core Schema) into JSON values, and builds the canonical form of an entry's
//! content that content hashes are taken over.
//!
//! Built on `yaml_rust2::parser::Parser`, so plain and quoted scalars stay distinct, `&anchor` /
//! `*alias` are expanded, and scalars resolve by the YAML 1.2 Core Schema (`012` -> `12`,
//! `0o7` -> `7`, `0x1F` -> `31`, `yes`/`no`/`on`/`off` -> strings). Strict parsing refuses the
//! five kinds of value with no canonical JSON form (`non_finite`, `integer_out_of_range`,
//! `datetime_without_offset`, `non_string_key`, `duplicate_key`). See ADR-0055 §3.2.

pub(crate) mod scalar;

use crate::error::{ErrorCode, FesError};
use crate::jcs::strip_closed_split_keys;
use crate::meta::decl::{CONTENT_HASH_EXCLUDED_NEVER_META, NEVER_META_FIELDS};
use crate::yaml12::scalar::resolve_scalar;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use yaml_rust2::parser::{Event, Parser};

/// Largest integer exactly representable in IEEE-754 double / JCS (`2^53 - 1`).
pub const MAX_SAFE_JCS_INT: i128 = 9_007_199_254_740_991;

const MAX_ALIAS_EXPANSIONS: usize = 10_000;
const MAX_NESTING_DEPTH: usize = 128;

/// Why a value has no canonical JCS representation and is refused. See ADR-0055 §3.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yaml12Refusal {
    NonFinite,
    IntegerOutOfRange,
    DatetimeWithoutOffset,
    NonStringKey,
    DuplicateKey,
}

impl Yaml12Refusal {
    /// Canonical snake_case reason class string used by the conformance suite.
    pub fn code(self) -> &'static str {
        match self {
            Self::NonFinite => "non_finite",
            Self::IntegerOutOfRange => "integer_out_of_range",
            Self::DatetimeWithoutOffset => "datetime_without_offset",
            Self::NonStringKey => "non_string_key",
            Self::DuplicateKey => "duplicate_key",
        }
    }
}

impl fmt::Display for Yaml12Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// Failure from YAML 1.2 parsing or strict JCS canonicalization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Yaml12Error {
    Refused(Yaml12Refusal),
    Syntax(String),
}

impl fmt::Display for Yaml12Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(r) => write!(f, "YAML value refused for canonical JSON: {}", r.code()),
            Self::Syntax(msg) => write!(f, "frontmatter YAML syntax error: {msg}"),
        }
    }
}

impl From<Yaml12Error> for FesError {
    fn from(err: Yaml12Error) -> Self {
        Self::new(ErrorCode::ValidationFailed, err.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseMode {
    Frontmatter,
    StrictJcs,
    /// Identical to `StrictJcs` except YAML floats keep their floating-point kind (e.g. `1.0`
    /// stays `1.0` rather than collapsing to integer `1`).
    StrictPreserveFloat,
}

impl ParseMode {
    pub(crate) fn is_strict(self) -> bool {
        matches!(self, Self::StrictJcs | Self::StrictPreserveFloat)
    }
}

/// Parses YAML frontmatter under YAML 1.2 Core Schema into a `BTreeMap<String, Value>`.
/// Preserves `1` vs `1.0` vs `true`, reads `012` as `12` and `yes`/`no`/`on`/`off` as strings.
pub fn parse_yaml12_frontmatter(fm_slice: &str) -> Result<BTreeMap<String, Value>, FesError> {
    if fm_slice.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let val = parse_yaml12_value(fm_slice).map_err(FesError::from)?;
    match val {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => Ok(map.into_iter().collect()),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                "frontmatter root must be a YAML mapping",
            ))
        }
    }
}

/// Parses an arbitrary YAML 1.2 document into a `serde_json::Value` (Core Schema).
/// Retries once with column-0 multiline flow/quoted continuations indented by two spaces
/// (YAML line-folding strips continuation indentation) to match lenient `libyaml` frontmatter.
pub(crate) fn parse_yaml12_value(raw: &str) -> Result<Value, Yaml12Error> {
    match parse_yaml12_doc(raw, ParseMode::Frontmatter) {
        Ok(v) => Ok(v),
        Err(Yaml12Error::Refused(r)) => Err(Yaml12Error::Refused(r)),
        Err(Yaml12Error::Syntax(primary_err)) => {
            if let Some(normalized) = indent_column0_continuations(raw) {
                parse_yaml12_doc(&normalized, ParseMode::Frontmatter)
                    .map_err(|_| Yaml12Error::Syntax(primary_err))
            } else {
                Err(Yaml12Error::Syntax(primary_err))
            }
        }
    }
}

fn indent_column0_continuations(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len() + 32);
    let mut changed = false;
    let mut flow_depth: usize = 0;
    let mut in_dq = false;
    let mut in_sq = false;

    for segment in raw.split_inclusive('\n') {
        let needs_indent = (flow_depth > 0 || in_dq || in_sq)
            && !segment.is_empty()
            && !segment.starts_with([' ', '\t', '\r', '\n']);
        if needs_indent {
            out.push_str("  ");
            changed = true;
        }
        out.push_str(segment);
        advance_yaml_flow_quote_state(segment, &mut flow_depth, &mut in_dq, &mut in_sq);
    }
    changed.then_some(out)
}

fn advance_yaml_flow_quote_state(
    line: &str,
    flow_depth: &mut usize,
    in_dq: &mut bool,
    in_sq: &mut bool,
) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut at_val_start = !*in_dq && !*in_sq && *flow_depth == 0;
    let mut seen_colon = false;
    while i < bytes.len() {
        let b = bytes[i];
        if *in_dq {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                *in_dq = false;
            }
            i += 1;
            continue;
        }
        if *in_sq {
            if b == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                *in_sq = false;
            }
            i += 1;
            continue;
        }
        if at_val_start {
            if b == b':' && matches!(bytes.get(i + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n')) {
                seen_colon = true;
                i += 1;
                while bytes.get(i).is_some_and(|c| *c == b' ' || *c == b'\t') {
                    i += 1;
                }
                at_val_start = false;
                if matches!(bytes.get(i), Some(b'"' | b'\'' | b'[' | b'{')) {
                    continue;
                }
                break;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => *in_dq = true,
            b'\'' => *in_sq = true,
            b'[' | b'{' => *flow_depth += 1,
            b']' | b'}' => *flow_depth = flow_depth.saturating_sub(1),
            b'#' if seen_colon || *flow_depth > 0 => break,
            _ => {}
        }
        i += 1;
    }
}

/// Parses a YAML 1.2 document, refusing values with no canonical JCS form. See ADR-0055 §3.2.
pub fn parse_yaml12_for_jcs(raw: &str) -> Result<Value, Yaml12Error> {
    parse_yaml12_doc(raw, ParseMode::StrictJcs)
}

/// Parses a YAML 1.2 document with the refusals of `parse_yaml12_for_jcs` while preserving YAML
/// float vs. integer number kinds for ledger `data.value` storage.
pub fn parse_yaml12_for_meta_value(raw: &str) -> Result<Value, Yaml12Error> {
    parse_yaml12_doc(raw, ParseMode::StrictPreserveFloat)
}

/// Returns `true` if `ch` is in the fixed set of whitespace trimmed from an entry body before
/// hashing (see ADR-0055 and `ADAPTER.md`).
/// Zero-width space (U+200B) and BOM (U+FEFF) are intentionally excluded.
pub fn is_contract_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000D}'
            | '\u{001C}'..='\u{001F}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Trims leading and trailing whitespace (`is_contract_whitespace`) from an entry body.
pub fn trim_contract_body(body: &str) -> &str {
    body.trim_matches(is_contract_whitespace)
}

/// Builds the canonical entry-content JSON object (`{"body": ..., "fields": ...}`)
/// from a raw Markdown entry file with YAML frontmatter. See ADR-0055 §3.2.
pub fn compute_entry_content_value(raw_entry: &str) -> Result<Value, Yaml12Error> {
    let (fm_slice, body_slice) = split_entry_frontmatter_and_body(raw_entry);
    let parsed_fm = if fm_slice.trim().is_empty() {
        Map::new()
    } else {
        match parse_yaml12_for_jcs(fm_slice)? {
            Value::Null => Map::new(),
            Value::Object(map) => map,
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
                return Err(Yaml12Error::Syntax(
                    "entry frontmatter root must be a YAML mapping".to_owned(),
                ));
            }
        }
    };

    let mut fields = Map::new();
    for (key, value) in parsed_fm {
        let lower = key.trim().to_ascii_lowercase();
        if !NEVER_META_FIELDS.contains(&lower.as_str())
            || CONTENT_HASH_EXCLUDED_NEVER_META.contains(&lower.as_str())
        {
            continue;
        }
        let cleaned = match (lower.as_str(), value) {
            ("sources", Value::Array(items)) => Value::Array(
                items
                    .iter()
                    .map(|item| strip_closed_split_keys("sources", item))
                    .collect(),
            ),
            ("claims", Value::Array(items)) => Value::Array(
                items
                    .iter()
                    .map(|item| strip_closed_split_keys("claims", item))
                    .collect(),
            ),
            (_, other) => other,
        };
        fields.insert(key, cleaned);
    }

    let mut root = Map::new();
    root.insert(
        "body".to_owned(),
        Value::String(trim_contract_body(body_slice).to_owned()),
    );
    root.insert("fields".to_owned(), Value::Object(fields));
    Ok(Value::Object(root))
}

fn split_entry_frontmatter_and_body(raw: &str) -> (&str, &str) {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = if let Some(rest) = text.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = text.strip_prefix("---\n") {
        rest
    } else {
        return ("", text);
    };

    let bytes = after_open.as_bytes();
    let mut pos = 0usize;
    while pos <= bytes.len() {
        let line_end = bytes[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |rel| pos + rel);
        let line_raw = &after_open[pos..line_end];
        let line = line_raw.strip_suffix('\r').unwrap_or(line_raw);
        if line == "---" {
            let fm = &after_open[..pos];
            let body_start = if line_end < bytes.len() {
                line_end + 1
            } else {
                bytes.len()
            };
            return (fm, &after_open[body_start..]);
        }
        if line_end >= bytes.len() {
            break;
        }
        pos = line_end + 1;
    }
    ("", text)
}

fn parse_yaml12_doc(raw: &str, mode: ParseMode) -> Result<Value, Yaml12Error> {
    let mut reader = EventReader::new(raw, mode);
    let mut has_doc = false;
    let mut result = Value::Null;
    loop {
        let ev = reader.next_event()?;
        match ev {
            Event::Nothing | Event::StreamStart => {}
            Event::StreamEnd => break,
            Event::DocumentStart => {
                if has_doc {
                    return Err(Yaml12Error::Syntax(
                        "unexpected second YAML document in stream".to_owned(),
                    ));
                }
                has_doc = true;
                let first = reader.next_event()?;
                match first {
                    Event::DocumentEnd | Event::StreamEnd => {
                        result = Value::Null;
                        if matches!(first, Event::StreamEnd) {
                            break;
                        }
                    }
                    other @ (Event::Nothing
                    | Event::StreamStart
                    | Event::DocumentStart
                    | Event::Alias(_)
                    | Event::Scalar(..)
                    | Event::SequenceStart(..)
                    | Event::SequenceEnd
                    | Event::MappingStart(..)
                    | Event::MappingEnd) => {
                        result = reader.parse_node(other, 0)?;
                    }
                }
            }
            Event::DocumentEnd => {}
            Event::Alias(_)
            | Event::Scalar(_, _, _, _)
            | Event::SequenceStart(_, _)
            | Event::SequenceEnd
            | Event::MappingStart(_, _)
            | Event::MappingEnd => {
                return Err(Yaml12Error::Syntax(
                    "unexpected YAML event outside document".to_owned(),
                ));
            }
        }
    }
    Ok(result)
}

struct EventReader<'a> {
    parser: Parser<std::str::Chars<'a>>,
    mode: ParseMode,
    anchors: HashMap<usize, Value>,
    alias_expansions: usize,
}

impl<'a> EventReader<'a> {
    fn new(raw: &'a str, mode: ParseMode) -> Self {
        Self {
            parser: Parser::new_from_str(raw),
            mode,
            anchors: HashMap::new(),
            alias_expansions: 0,
        }
    }

    fn next_event(&mut self) -> Result<Event, Yaml12Error> {
        self.parser
            .next_token()
            .map(|(ev, _marker)| ev)
            .map_err(|err| Yaml12Error::Syntax(err.to_string()))
    }

    fn parse_node(&mut self, ev: Event, depth: usize) -> Result<Value, Yaml12Error> {
        if depth > MAX_NESTING_DEPTH {
            return Err(Yaml12Error::Syntax(
                "YAML nesting depth exceeds limit".to_owned(),
            ));
        }
        match ev {
            Event::Scalar(raw, style, anchor, tag) => {
                let val = resolve_scalar(&raw, style, tag.as_ref(), self.mode)?;
                if anchor != 0 {
                    self.anchors.insert(anchor, val.clone());
                }
                Ok(val)
            }
            Event::Alias(id) => {
                self.alias_expansions += 1;
                if self.alias_expansions > MAX_ALIAS_EXPANSIONS {
                    return Err(Yaml12Error::Syntax(
                        "YAML alias expansion count exceeds limit".to_owned(),
                    ));
                }
                self.anchors.get(&id).cloned().ok_or_else(|| {
                    Yaml12Error::Syntax(format!("undefined YAML alias anchor id {id}"))
                })
            }
            Event::SequenceStart(anchor, _tag) => {
                let mut items = Vec::new();
                loop {
                    let next = self.next_event()?;
                    if matches!(next, Event::SequenceEnd) {
                        break;
                    }
                    items.push(self.parse_node(next, depth + 1)?);
                }
                let val = Value::Array(items);
                if anchor != 0 {
                    self.anchors.insert(anchor, val.clone());
                }
                Ok(val)
            }
            Event::MappingStart(anchor, _tag) => {
                let mut map = Map::new();
                loop {
                    let key_ev = self.next_event()?;
                    if matches!(key_ev, Event::MappingEnd) {
                        break;
                    }
                    let key = self.parse_mapping_key(key_ev, depth + 1)?;
                    let val_ev = self.next_event()?;
                    let val = self.parse_node(val_ev, depth + 1)?;
                    if self.mode.is_strict() && map.contains_key(&key) {
                        return Err(Yaml12Error::Refused(Yaml12Refusal::DuplicateKey));
                    }
                    map.insert(key, val);
                }
                let val = Value::Object(map);
                if anchor != 0 {
                    self.anchors.insert(anchor, val.clone());
                }
                Ok(val)
            }
            Event::Nothing
            | Event::StreamStart
            | Event::StreamEnd
            | Event::DocumentStart
            | Event::DocumentEnd
            | Event::SequenceEnd
            | Event::MappingEnd => Err(Yaml12Error::Syntax(
                "unexpected structural YAML event while reading node".to_owned(),
            )),
        }
    }

    fn parse_mapping_key(&mut self, ev: Event, depth: usize) -> Result<String, Yaml12Error> {
        let key_val = self.parse_node(ev, depth)?;
        match key_val {
            Value::String(s) => Ok(s),
            Value::Null => match self.mode {
                ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
                    Err(Yaml12Error::Refused(Yaml12Refusal::NonStringKey))
                }
                ParseMode::Frontmatter => Ok("null".to_owned()),
            },
            Value::Bool(b) => match self.mode {
                ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
                    Err(Yaml12Error::Refused(Yaml12Refusal::NonStringKey))
                }
                ParseMode::Frontmatter => Ok(b.to_string()),
            },
            Value::Number(n) => match self.mode {
                ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
                    Err(Yaml12Error::Refused(Yaml12Refusal::NonStringKey))
                }
                ParseMode::Frontmatter => Ok(n.to_string()),
            },
            Value::Array(_) | Value::Object(_) => match self.mode {
                ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
                    Err(Yaml12Error::Refused(Yaml12Refusal::NonStringKey))
                }
                ParseMode::Frontmatter => Err(Yaml12Error::Syntax(
                    "complex YAML mapping key cannot be converted to string".to_owned(),
                )),
            },
        }
    }
}
