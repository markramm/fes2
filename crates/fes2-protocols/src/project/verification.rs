//! Deciding whether a verification record promotes an entry, and whether its citation points
//! back into a KB.

use fes2_model::{
    split_entry_ref, EntryId, EpistemicPolicySpec, MetaKind, MetaRecord, VerificationStatus,
};
use serde_json::Value as JsonValue;

const EXTERNAL_REF_SCHEMES: &[&str] = &[
    "archive",
    "arxiv",
    "blake3",
    "cage",
    "case",
    "cfr",
    "cik",
    "court",
    "cve",
    "data",
    "docket",
    "doi",
    "edgar",
    "ein",
    "exhibit",
    "fedreg",
    "file",
    "filing",
    "foia",
    "ftp",
    "ftps",
    "geo",
    "git",
    "gs",
    "http",
    "https",
    "ipfs",
    "isbn",
    "issn",
    "lei",
    "local",
    "mailto",
    "md5",
    "oig",
    "orcid",
    "pacer",
    "piid",
    "pmc",
    "pmid",
    "proviso",
    "record",
    "rfc",
    "ror",
    "s3",
    "sam",
    "sec",
    "sha256",
    "tel",
    "uei",
    "urn",
    "usaspending",
    "usc",
    "wikidata",
];

fn is_valid_kb_prefix(prefix: &str) -> bool {
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn split_normalized_citation_ref(raw: &str) -> Option<(&str, &str)> {
    let mut s = raw.trim();
    if let Some(inner) = s.strip_prefix("[[").and_then(|t| t.strip_suffix("]]")) {
        let target = inner.split_once('|').map_or(inner, |(t, _)| t);
        s = target.trim();
    }
    if s.is_empty() || s.contains("://") {
        return None;
    }
    let (Some(prefix), rest) = split_entry_ref(s) else {
        return None;
    };
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        return None;
    }
    let target = rest.split_once(['#', '^']).map_or(rest, |(head, _)| head);
    if target.is_empty() {
        return None;
    }
    Some((prefix, target))
}

/// Returns `true` when `raw` looks like an internal KB handle (`kb:<id>` or `<kb>:<id>`)
/// rather than an external URL, file path, or standard external URI/identifier scheme.
pub fn is_kb_self_citation_ref(raw: &str) -> bool {
    let Some((prefix, target)) = split_normalized_citation_ref(raw) else {
        return false;
    };
    let prefix_lower = prefix.to_ascii_lowercase();
    if prefix_lower == "kb" {
        return true;
    }
    if EXTERNAL_REF_SCHEMES.contains(&prefix_lower.as_str()) {
        return false;
    }
    if prefix.len() == 1 && (target.starts_with('/') || target.starts_with('\\')) {
        return false;
    }
    is_valid_kb_prefix(prefix) && EntryId::parse_lenient(target).is_ok()
}

/// Library-aware KB self-citation check: rejects `kb:<id>` and `<known_kb>:<id>` (case-insensitive)
/// after normalizing `[[...|alias]]` wikilinks and stripping `#`/`^` fragment suffixes.
pub fn is_kb_self_citation_ref_with_kbs(raw: &str, known_kbs: &[String]) -> bool {
    let Some((prefix, target)) = split_normalized_citation_ref(raw) else {
        return false;
    };
    if prefix.eq_ignore_ascii_case("kb") {
        return true;
    }
    known_kbs.iter().any(|kb| kb.eq_ignore_ascii_case(prefix))
        && EntryId::parse_lenient(target).is_ok()
}

/// Returns `true` for a record that a move out of the entry file wrote: `fes migrate`, or
/// `pyrite kb meta move`, which marks its records only by author.
pub fn is_migrated_meta_record(rec: &MetaRecord) -> bool {
    matches!(rec.author.trim(), "fes-migrate" | "pyrite kb meta") || rec.id.starts_with("m-mig-")
}

/// Returns `true` for a migrated record that holds values from the entry file. Moving a value is
/// not a check of it, so such a record says nothing about the entry's epistemic state.
pub fn only_carries_moved_values(rec: &MetaRecord) -> bool {
    // Early `fes migrate` releases wrote `v1_*` keys in place of `source_key`.
    is_migrated_meta_record(rec)
        && rec
            .data
            .keys()
            .any(|k| k == "source_key" || k.starts_with("v1_"))
}

/// Returns `true` if a `MetaRecord` is a promoting verification record under `policy`
/// (not a moved value, no `verified: false`, positive verdict, non-empty `source_ref` or `source_hash`, non-KB self-cite, and tier policy).
pub fn is_promoting_verification(rec: &MetaRecord, policy: &EpistemicPolicySpec) -> bool {
    is_promoting_verification_with_kbs(rec, policy, None)
}

/// Library-aware variant of `is_promoting_verification` checking `<known_kb>:<id>` when supplied.
pub fn is_promoting_verification_with_kbs(
    rec: &MetaRecord,
    policy: &EpistemicPolicySpec,
    known_kbs: Option<&[String]>,
) -> bool {
    if rec.kind != MetaKind::Verification
        || only_carries_moved_values(rec)
        || rec.data.get("verified") == Some(&JsonValue::Bool(false))
    {
        return false;
    }
    let verdict_lower = rec
        .verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if !verdict_lower.as_deref().is_none_or(|v| v == "verified") {
        return false;
    }
    let source_tier = rec
        .data
        .get("source_tier")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let source_ref = rec
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let source_hash = rec
        .data
        .get("source_hash")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if source_ref.is_none() && source_hash.is_none() {
        return false;
    }
    let is_self_cite = source_ref.is_some_and(|r| match known_kbs {
        Some(kbs) => is_kb_self_citation_ref_with_kbs(r, kbs),
        None => is_kb_self_citation_ref(r),
    });
    if !policy.allow_kb_self_citation && is_self_cite {
        return false;
    }
    match source_tier {
        Some(tier) => matches!(tier.to_ascii_uppercase().as_str(), "1A" | "1B" | "2"),
        None => !policy.require_primary_tier,
    }
}

/// Returns `true` when the record named in `rec.supersedes` is retired. A moved record retires the
/// one it restates, though neither is a check. A restated check retires the one it copies, also when
/// that one failed: the copy says the same, and both would count as two.
pub fn retires_superseded_record(
    rec: &MetaRecord,
    policy: &EpistemicPolicySpec,
    known_kbs: Option<&[String]>,
) -> bool {
    rec.resolved
        || only_carries_moved_values(rec)
        || fes2_model::is_restatement(rec)
        || is_promoting_verification_with_kbs(rec, policy, known_kbs)
}

pub(crate) fn eval_verification_state(
    parsed: &fes2_patch::ParsedEntry,
    rec: &MetaRecord,
    is_retired: bool,
    superseded_layers: Option<&fes2_model::SupersededLayerIndex>,
) -> &'static str {
    if is_retired {
        return "superseded";
    }
    match fes2_patch::evaluate_verification_with_superseded_layers(parsed, rec, superseded_layers) {
        Some(VerificationStatus::Fresh) => "fresh",
        Some(VerificationStatus::Stale { .. }) => "stale",
        Some(VerificationStatus::Superseded { .. }) => "superseded",
        None => "unverified",
    }
}
