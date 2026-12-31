//! `fes lint`: schema, link, topology and protocol-slot findings for the KBs in scope.

pub(crate) mod blockers;
pub(crate) mod links;
pub(crate) mod markdown_links;
pub(crate) mod protocol_slots;
pub(crate) mod readme;
pub(crate) mod schema;
pub(crate) mod topology;

use crate::authz::ScopedLibrary;
use crate::library::cache::{io_entry_read_error, is_unreadable_error};
use crate::library::KbHandle;
use crate::lint::blockers::lint_unclearable_blockers;
use crate::lint::links::{classify_broken_link, lint_asset_embeds};
use crate::lint::markdown_links::lint_markdown_links;
use crate::lint::schema::{lint_entry_schema_and_links, lint_kb_schema_compat, UndeclaredFields};
use crate::lint::topology::lint_kb_topology;
use crate::orient::file::lint_orient_profile_file_paths;
use crate::validate::state_rules::lint_kb_unique_while_open;
use crate::validate::LintValidationContext;
use crate::write::paths::{
    keep_records_hint, read_meta_rel_path_bytes_safe, validate_kb_meta_tree_no_symlinks,
};
use fes2_index::sync::body_links::MARKDOWN_LINK;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    BrokenLinkBreakdown, Capability, EpistemicState, ErrorCode, FesError, KbLintSummary,
    LintFinding, LintOutcome, LintRequest, LintSeverity, KNOWN_LINT_RULES,
};
use fes2_patch::{parse_entry, parse_entry_lenient, parse_meta_jsonl, ParsedEntry};
use fes2_protocols::lint_protocol_gates;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MinSeverityFilter {
    Warning,
    Error,
}

impl MinSeverityFilter {
    fn parse(raw: Option<&str>) -> Result<Self, FesError> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Warning),
            Some(s) => match fes2_model::param_bounds::validate_lint_severity(s)? {
                "error" => Ok(Self::Error),
                _ => Ok(Self::Warning),
            },
        }
    }
}

fn normalize_lint_rule(raw: &str) -> Result<String, FesError> {
    let lower = raw.trim().to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "schema" => "schema_validation",
        other => other,
    };
    if KNOWN_LINT_RULES.contains(&canonical) {
        return Ok(canonical.to_owned());
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "unknown lint rule '{}'; valid rules: {}",
            raw.trim(),
            KNOWN_LINT_RULES.join(", ")
        ),
    )
    .with_did_you_mean(KNOWN_LINT_RULES.iter().map(|s| (*s).to_owned()).collect()))
}

pub fn exec_lint(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &LintRequest,
) -> Result<LintOutcome, FesError> {
    if let Some(lim) = req.limit {
        fes2_model::param_bounds::validate_lint_limit(lim)?;
    }
    let mut rule_filter = BTreeSet::new();
    for raw_rule in &req.rules {
        if !raw_rule.trim().is_empty() {
            rule_filter.insert(normalize_lint_rule(raw_rule)?);
        }
    }
    let min_severity = MinSeverityFilter::parse(req.min_severity.as_deref())?;
    let handles: Vec<&KbHandle> = if let Some(kb) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };
    let scope = scoped.read_scope();

    let mut findings = Vec::new();
    let mut checked_entries = 0usize;
    let mut per_kb: BTreeMap<String, KbLintSummary> = BTreeMap::new();
    let mut unreadable_kbs = if req.kb.is_none() {
        scoped.unreadable_kbs()
    } else {
        Vec::new()
    };
    for handle in handles {
        let vctx = LintValidationContext {
            scoped,
            handle,
            index,
            scope: &scope,
            permissive: req.permissive,
        };
        let mut kb_checked = 0usize;
        let mut kb_findings = Vec::new();
        match lint_single_kb(&vctx, req.ungrouped, &mut kb_checked, &mut kb_findings) {
            Ok(()) => {
                checked_entries += kb_checked;
                filter_findings(&mut kb_findings, &rule_filter, min_severity);
                per_kb.insert(
                    handle.name().to_owned(),
                    summarize_kb_findings(kb_checked, &kb_findings),
                );
                findings.extend(kb_findings);
            }
            Err(err) if req.kb.is_none() && is_unreadable_error(&err) => {
                unreadable_kbs.push(fes2_model::UnreadableKb {
                    kb: handle.name().to_owned(),
                    path: handle.root_dir().to_string_lossy().into_owned(),
                    error_code: err.code,
                    reason: err.message,
                });
            }
            Err(err) => return Err(err),
        }
    }
    unreadable_kbs.sort_by(|a, b| a.kb.cmp(&b.kb));

    let error_count = per_kb.values().map(|s| s.error_count).sum();
    let warning_count = per_kb.values().map(|s| s.warning_count).sum();
    let broken_links = aggregate_broken_links(&per_kb);

    // Stable: keeps scan order within a severity, so a limit never cuts an error to keep a warning.
    findings.sort_by_key(|f| f.severity != LintSeverity::Error);
    // `summary` returns the rollup only; an explicit `limit` still asks for that many findings.
    let max_findings = req.limit.or_else(|| req.summary.then_some(0));
    let truncated = max_findings.is_some_and(|max| findings.len() > max);
    if let Some(max) = max_findings.filter(|_| truncated) {
        findings.truncate(max);
    }

    Ok(LintOutcome {
        library: scoped.library_name().to_owned(),
        checked_entries,
        error_count,
        warning_count,
        truncated,
        summary: req.summary,
        per_kb,
        broken_links,
        findings,
        unreadable_kbs,
    })
}

fn filter_findings(
    findings: &mut Vec<LintFinding>,
    rule_filter: &BTreeSet<String>,
    min_severity: MinSeverityFilter,
) {
    if !rule_filter.is_empty() {
        findings.retain(|f| rule_filter.contains(&f.rule.to_ascii_lowercase()));
    }
    if min_severity == MinSeverityFilter::Error {
        findings.retain(|f| f.severity == LintSeverity::Error);
    }
}

fn summarize_kb_findings(checked_entries: usize, findings: &[LintFinding]) -> KbLintSummary {
    let mut sum = KbLintSummary {
        checked_entries,
        ..KbLintSummary::default()
    };
    for f in findings {
        match f.severity {
            LintSeverity::Error => sum.error_count += 1,
            LintSeverity::Warning => sum.warning_count += 1,
        }
        if f.rule == "broken_link" {
            if let Some(cls) = f.classification {
                sum.broken_links.record(cls);
            }
        }
    }
    sum
}

fn aggregate_broken_links(per_kb: &BTreeMap<String, KbLintSummary>) -> BrokenLinkBreakdown {
    let mut total = BrokenLinkBreakdown::default();
    for kb in per_kb.values() {
        total.total += kb.broken_links.total;
        total.missing += kb.broken_links.missing;
        total.unqualified_cross_kb += kb.broken_links.unqualified_cross_kb;
        total.ambiguous_cross_kb += kb.broken_links.ambiguous_cross_kb;
    }
    total
}

enum LintReadResult {
    Ok(String),
    InvalidUtf8(String),
}

fn read_entry_for_lint(handle: &KbHandle, rel_path: &str) -> Result<LintReadResult, FesError> {
    let abs = handle.root_dir().join(rel_path);
    match std::fs::read_to_string(&abs) {
        Ok(raw) => Ok(LintReadResult::Ok(raw)),
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => Ok(
            LintReadResult::InvalidUtf8(format!("file '{rel_path}' is not valid UTF-8: {err}")),
        ),
        Err(err) => Err(io_entry_read_error(&abs, &err)),
    }
}

fn lint_kb_index_hygiene(
    handle: &KbHandle,
    index: &SqliteIndex,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    if !handle.schema().has_unsupported_meta_format() {
        validate_kb_meta_tree_no_symlinks(handle)?;
    }

    for corrupt_rel in index.list_corrupt_files(handle.name())? {
        if handle.schema().is_non_entry_path(&corrupt_rel) {
            continue;
        }
        *checked_entries += 1;
        let msg = match read_entry_for_lint(handle, &corrupt_rel) {
            Ok(LintReadResult::Ok(raw)) => match parse_entry(&raw) {
                Ok(_) => "entry failed lenient frontmatter/ID validation during sync".to_owned(),
                Err(err) => err.message,
            },
            Ok(LintReadResult::InvalidUtf8(msg)) => msg,
            Err(err) => err.message,
        };
        findings.push(LintFinding::new(
            handle.name(),
            None,
            corrupt_rel,
            LintSeverity::Error,
            "frontmatter_syntax",
            msg,
        ));
    }

    for (dup_id, rel_paths) in index.list_duplicate_ids(handle.name())? {
        for rel in &rel_paths {
            findings.push(LintFinding::new(
                handle.name(),
                Some(dup_id.clone()),
                rel.clone(),
                LintSeverity::Error,
                "duplicate_id",
                format!(
                    "duplicate entry id '{dup_id}' shared across: {}",
                    rel_paths.join(", ")
                ),
            ));
        }
    }

    for (meta_rel, entry_id) in index.list_corrupt_meta_files(handle.name())? {
        let msg = match read_meta_rel_path_bytes_safe(handle, &meta_rel) {
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(raw) => match parse_meta_jsonl(&raw) {
                    Ok(_) => format!("corrupt meta ledger '{meta_rel}'"),
                    Err(err) => format!("{meta_rel}: {}", err.message),
                },
                Err(utf8_err) => {
                    let raw_bytes = utf8_err.into_bytes();
                    let ledger = fes2_model::parse_meta_jsonl_bytes_tolerant(&raw_bytes);
                    match ledger.skipped_lines.first() {
                        Some(first) => format!(
                            "{meta_rel}: corrupt .kb/meta JSONL at line {}: {}",
                            first.line_number, first.error
                        ),
                        None => format!("corrupt meta ledger '{meta_rel}'"),
                    }
                }
            },
            Ok(None) => format!("corrupt meta ledger '{meta_rel}'"),
            Err(err) if err.code == ErrorCode::OutsideKbRoot => return Err(err),
            Err(err) => err.message,
        };
        findings.push(LintFinding::new(
            handle.name(),
            Some(entry_id),
            meta_rel,
            LintSeverity::Error,
            "corrupt_meta",
            msg,
        ));
    }

    for (meta_rel, entry_id) in index.list_orphan_meta_files(handle.name())? {
        if is_tombstoned_meta_file(handle, &meta_rel)? {
            continue;
        }
        let folded_id = index.entry_exists_case_insensitive(handle.name(), &entry_id);
        let numeric_id = match folded_id {
            Some(_) => None,
            None => numeric_id_of_file(handle, index, &entry_id),
        };
        let live_id = folded_id.as_ref().or(numeric_id.as_ref());
        let message = match live_id {
            Some(live) => format!(
                "meta ledger belongs to '{entry_id}', but the entry's id is '{live}', so its records are not read"
            ),
            None => format!("meta ledger references missing entry '{entry_id}'"),
        };
        let mut finding = LintFinding::new(
            handle.name(),
            Some(entry_id.clone()),
            meta_rel,
            LintSeverity::Warning,
            "orphan_meta",
            message,
        );
        finding.hint = folded_id
            .map(|live| keep_records_hint(&entry_id, &live))
            .or_else(|| numeric_id.map(|live| numeric_id_records_hint(&entry_id, &live)));
        findings.push(finding);
    }
    Ok(())
}

/// The id of the file `<path_id>.md` when its `id:` is a number or a boolean. FeS2 once named such
/// an entry by its path, so a ledger of that name can hold its records.
fn numeric_id_of_file(handle: &KbHandle, index: &SqliteIndex, path_id: &str) -> Option<String> {
    let rel_path = format!("{path_id}.md");
    let live_id = index.entry_id_by_rel_path(handle.name(), &rel_path)?;
    let raw = handle.read_entry_raw(&rel_path).ok()?;
    let parsed = parse_entry_lenient(&raw, path_id).ok()?;
    let is_text = parsed.fields.get("id")?.is_string();
    (!is_text).then_some(live_id)
}

fn numeric_id_records_hint(path_id: &str, live_id: &str) -> String {
    let file = fes2_model::encode_meta_filename_str(live_id);
    format!(
        "Do not delete the records. Move the lines of this file to the end of `{file}`, or change \
         the entry's id to `id: {path_id}`."
    )
}

fn is_tombstoned_meta_file(handle: &KbHandle, meta_rel: &str) -> Result<bool, FesError> {
    let bytes = match read_meta_rel_path_bytes_safe(handle, meta_rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(false),
        Err(err) if err.code == ErrorCode::OutsideKbRoot => return Err(err),
        Err(_) => return Ok(false),
    };
    Ok(fes2_model::parse_meta_jsonl_bytes_tolerant(&bytes).ended_at_delete_boundary)
}

fn lint_single_kb(
    vctx: &LintValidationContext<'_>,
    ungrouped: bool,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let handle = vctx.handle;
    let index = vctx.index;
    let scope = vctx.scope;
    lint_kb_schema_compat(handle, findings);
    lint_kb_index_hygiene(handle, index, checked_entries, findings)?;
    lint_kb_topology(handle, index, scope, findings)?;
    lint_kb_unique_while_open(handle, index, findings)?;
    lint_orient_profile_file_paths(handle, findings);
    crate::lint::readme::lint_readme_entries(handle, findings)?;
    crate::artifact::verify::lint_kb_artifacts(vctx.scoped, handle, index, findings)?;
    let mut undeclared = UndeclaredFields::default();
    let rows = index.list_kb_entries_with_paths(handle.name())?;

    for (id, etype, rel_path) in rows {
        if handle.schema().is_non_entry_path(&rel_path) {
            continue;
        }
        *checked_entries += 1;
        let raw = match read_entry_for_lint(handle, &rel_path)? {
            LintReadResult::Ok(raw) => raw,
            LintReadResult::InvalidUtf8(msg) => {
                findings.push(LintFinding::new(
                    handle.name(),
                    Some(id),
                    rel_path,
                    LintSeverity::Error,
                    "frontmatter_syntax",
                    msg,
                ));
                continue;
            }
        };
        let parsed = match parse_entry_lenient(&raw, &id) {
            Ok(p) => p,
            Err(err) => {
                findings.push(LintFinding::new(
                    handle.name(),
                    Some(id),
                    rel_path,
                    LintSeverity::Error,
                    "frontmatter_syntax",
                    err.message,
                ));
                continue;
            }
        };

        lint_entry_schema_and_links(
            vctx,
            (&id, &etype, &rel_path),
            &parsed,
            &mut undeclared,
            findings,
        );

        if let Some(tspec) = handle.schema().get_type_spec(&etype) {
            if tspec.enforce_path {
                if let Some(def_path) = &tspec.default_path {
                    let expected_prefix = def_path.split('{').next().unwrap_or("");
                    if !expected_prefix.is_empty() && !rel_path.starts_with(expected_prefix) {
                        findings.push(LintFinding::new(
                            handle.name(),
                            Some(id.clone()),
                            rel_path.clone(),
                            LintSeverity::Error,
                            "enforce_path",
                            format!("type '{etype}' requires path under '{expected_prefix}'"),
                        ));
                    }
                }
            }
            findings.extend(lint_protocol_gates(
                index,
                handle.name(),
                &id,
                &rel_path,
                tspec,
                &parsed,
            ));
            lint_unclearable_blockers(vctx, (&id, &rel_path), tspec, &parsed, findings);
        }

        let direct_status = parsed
            .fields
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        check_links_and_epistemic(vctx, &parsed, (&id, &rel_path, direct_status), findings)?;
        // Checked against the files on disk; `check_links_and_epistemic` skips these edges.
        lint_markdown_links(handle, &parsed, (&id, &rel_path), findings);
    }
    undeclared.report(handle.name(), ungrouped, findings);
    Ok(())
}

fn check_links_and_epistemic(
    vctx: &LintValidationContext<'_>,
    parsed: &ParsedEntry,
    (id, rel_path, direct_status): (&str, &str, Option<&str>),
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let (handle, index, scope) = (vctx.handle, vctx.index, vctx.scope);
    let all_kbs_readable = vctx
        .scoped
        .all_library_kb_names()
        .iter()
        .all(|name| scope.contains(name));
    let mut outgoing = if all_kbs_readable {
        index.outgoing_links_including_external(handle.name(), id, scope)?
    } else {
        index.outgoing_links_in_scope(handle.name(), id, scope)?
    };
    outgoing.retain(|(rel, _, _)| rel != MARKDOWN_LINK);
    for (rel, dst_kb, dst_id) in outgoing {
        if scope.contains(&dst_kb) {
            if index.resolve_link_target(&dst_kb, &dst_id).is_none() {
                findings.push(classify_broken_link(
                    handle,
                    index,
                    scope,
                    parsed,
                    (id, rel_path, &rel, &dst_kb, &dst_id),
                ));
            }
        } else {
            let mut finding = LintFinding::new(
                handle.name(),
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Warning,
                "unconfigured_kb_link",
                format!(
                    "link '[[{dst_kb}:{dst_id}]]' (via {rel}) targets KB '{dst_kb}', which is not configured in this library"
                ),
            );
            let candidate = format!("{dst_kb}-{dst_id}");
            if index.entry_exists(handle.name(), &candidate) {
                finding.hint = Some(format!("did you mean `{candidate}`?"));
            }
            findings.push(finding);
        }
    }
    lint_asset_embeds(handle, parsed, (id, rel_path), findings);

    let ep = compute_epistemic_summary(index, handle.name(), id, scope)?;
    if direct_status.is_some_and(|s| s.trim().eq_ignore_ascii_case("verified"))
        && ep.state != EpistemicState::Verified
    {
        findings.push(LintFinding::new(
            handle.name(),
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Warning,
            "status_epistemic_mismatch",
            format!(
                "frontmatter status is 'verified' while computed epistemic_state is '{}'",
                ep.state.as_str()
            ),
        ));
    } else if direct_status.is_some_and(|s| s.trim().eq_ignore_ascii_case("supported"))
        && !matches!(
            ep.state,
            EpistemicState::Supported | EpistemicState::Verified
        )
    {
        findings.push(LintFinding::new(
            handle.name(),
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Warning,
            "status_epistemic_mismatch",
            format!(
                "frontmatter status is 'supported' while computed epistemic_state is '{}'",
                ep.state.as_str()
            ),
        ));
    }
    if ep.stale_anchors > 0 {
        findings.push(LintFinding::new(
            handle.name(),
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Warning,
            "stale_verification",
            format!("{} verification anchor(s) are stale", ep.stale_anchors),
        ));
    }
    for comp in &ep.compromised_premises {
        findings.push(LintFinding::new(
            handle.name(),
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Warning,
            "compromised_premise",
            format!(
                "depends on compromised premise '{}:{}' ({})",
                comp.kb, comp.id, comp.reason
            ),
        ));
    }
    Ok(())
}
