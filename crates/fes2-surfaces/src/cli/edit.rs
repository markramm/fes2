//! `fes edit <id>` and `fes create --edit` — launch `$VISUAL`/`$EDITOR` safely on a contained
//! entry `.md` file, then run incremental sync, schema/state validation, and stale-verification alerts.

use crate::cli::args::{CreateArgs, OutputFormat};
use crate::cli::write_convert::build_create_request;
use crate::render::render_error;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::style::{
    style_bold, style_cyan, style_green, style_red, style_yellow, styled_epistemic_badge,
};
use clap::Args;
use fes2_engine::{
    blake3_hex, read_regular_file_nofollow, EditableEntryInfo, Engine, EngineSession,
};
use fes2_model::{
    EpistemicState, ErrorCode, FesError, LintFinding, LintRequest, LintSeverity, MetaKind,
    MetaListRequest, MetaStaleDiffRequest, Outcome, Principal, Request,
};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// CLI arguments for `fes edit <ID>`.
#[derive(Debug, Args)]
pub struct EditArgs {
    /// Entry ID or `<kb>:<id>` handle to open in `$VISUAL`/`$EDITOR`
    pub id: String,
    /// Optional knowledge base name when `<ID>` is unqualified
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
}

/// Structured summary of an interactive `fes edit` or `fes create --edit` cycle.
#[derive(Debug, Clone, Serialize)]
pub struct EditReport {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub path: String,
    pub changed: bool,
    pub content_hash: String,
    pub epistemic_state: EpistemicState,
    pub synced_files: usize,
    pub validation_errors: usize,
    pub validation_warnings: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<LintFinding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub newly_stale_verifications: Vec<StaleVerificationSummary>,
    pub total_stale_verifications: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_diff_hint: Option<String>,
}

/// Concise summary of a newly staled verification anchor after editing.
#[derive(Debug, Clone, Serialize)]
pub struct StaleVerificationSummary {
    pub record_id: String,
    pub target: String,
    pub author: String,
}

pub(crate) struct EditCliCtx<'a> {
    pub cwd: &'a Path,
    pub explicit_cwd: bool,
    pub format: OutputFormat,
    pub color: bool,
    pub bin_name: &'a str,
}

pub(crate) fn run_edit_command(ctx: &EditCliCtx<'_>, id: &str, kb: Option<&str>) -> i32 {
    let result = (|| -> Result<EditReport, FesError> {
        let editor_cmd = resolve_editor_command()?;
        let principal = Principal::local(crate::cli::convert::resolve_actor(None));
        let mut session = Engine::new(ctx.cwd)
            .with_explicit_cwd(ctx.explicit_cwd)
            .open_session()?;
        let info = session.resolve_editable_entry(&principal, kb, id)?;
        edit_resolved_entry(&mut session, &principal, &info, &editor_cmd, ctx.bin_name)
    })();
    emit_edit_result(result, ctx.format, ctx.color)
}

pub(crate) fn run_create_with_edit(ctx: &EditCliCtx<'_>, create: CreateArgs) -> i32 {
    if create.dry_run {
        let err = FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine --edit with --dry-run",
        );
        eprintln!("{}", render_error(&err, ctx.format));
        return err.code.exit_category().exit_code();
    }
    let result = (|| -> Result<EditReport, FesError> {
        let editor_cmd = resolve_editor_command()?;
        let req = build_create_request(create, ctx.cwd)?;
        let principal = Principal::local(crate::cli::convert::resolve_actor(None));
        let mut session = Engine::new(ctx.cwd)
            .with_explicit_cwd(ctx.explicit_cwd)
            .open_session()?;
        let outcome = session.execute_as(&principal, req)?;
        let Outcome::Write(created) = outcome else {
            return Err(FesError::new(
                ErrorCode::IndexError,
                "unexpected outcome from create before --edit",
            ));
        };
        let info = session.resolve_editable_entry(&principal, Some(&created.kb), &created.id)?;
        edit_resolved_entry(&mut session, &principal, &info, &editor_cmd, ctx.bin_name)
    })();
    emit_edit_result(result, ctx.format, ctx.color)
}

fn emit_edit_result(
    result: Result<EditReport, FesError>,
    format: OutputFormat,
    color: bool,
) -> i32 {
    match result {
        Ok(report) => {
            let rendered = render_edit_report(&report, format, color);
            if !rendered.is_empty() || !matches!(format, OutputFormat::Ids | OutputFormat::Jsonl) {
                let _ = crate::write_stdout_line(&rendered);
            }
            if report.validation_errors > 0 {
                5
            } else {
                0
            }
        }
        Err(err) => {
            eprintln!("{}", render_error(&err, format));
            err.code.exit_category().exit_code()
        }
    }
}

fn edit_resolved_entry(
    session: &mut EngineSession,
    principal: &Principal,
    info: &EditableEntryInfo,
    editor_cmd: &[String],
    bin_name: &str,
) -> Result<EditReport, FesError> {
    let before_stale = collect_stale_record_ids(session, principal, &info.kb, &info.id);
    let had_prior_verifications =
        entry_has_prior_verifications(session, principal, &info.kb, &info.id);
    launch_editor(editor_cmd, &info.abs_path)?;

    let validated_path = session.validate_editable_entry_path(&info.kb, &info.rel_path)?;
    let after_bytes = read_regular_file_nofollow(&validated_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading edited file '{}': {e}", info.rel_path),
        )
    })?;
    let after_hash = blake3_hex(&after_bytes);
    let changed = after_hash != info.content_hash;

    let sync_counts = session.sync_kbs_per_kb(std::slice::from_ref(&info.kb))?;
    let synced_files: usize = sync_counts.iter().map(|c| c.files_indexed).sum();

    let effective_id = session
        .indexed_entry_id_for_path(&info.kb, &info.rel_path)
        .unwrap_or_else(|| info.id.clone());
    let effective_ref = format!("{}:{effective_id}", info.kb);

    let lint_res = session.execute_as(
        principal,
        Request::Lint(LintRequest {
            kb: Some(info.kb.clone()),
            ungrouped: true,
            ..LintRequest::default()
        }),
    )?;
    let Outcome::Lint(lint) = lint_res else {
        return Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from lint after edit",
        ));
    };
    let entry_findings: Vec<LintFinding> = lint
        .findings
        .into_iter()
        .filter(|f| {
            f.id.as_deref() == Some(effective_id.as_str())
                || f.id.as_deref() == Some(info.id.as_str())
                || f.path == info.rel_path
        })
        .collect();
    let validation_errors = entry_findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Error)
        .count();
    let validation_warnings = entry_findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Warning)
        .count();

    let mut warnings = Vec::new();
    if effective_id != info.id && had_prior_verifications {
        warnings.push(format!(
            "entry id changed from '{}' to '{}'; prior .kb/meta/ verification records remain keyed under '{}'",
            info.id, effective_id, info.id
        ));
    }

    let (epistemic_state, total_stale, newly_stale) =
        collect_post_edit_stale(session, principal, &info.kb, &effective_id, &before_stale);
    let stale_diff_hint =
        (total_stale > 0).then(|| format!("{bin_name} meta stale-diff {effective_ref}"));

    Ok(EditReport {
        library: info.library.clone(),
        entry_ref: effective_ref,
        kb: info.kb.clone(),
        id: effective_id,
        path: info.rel_path.clone(),
        changed,
        content_hash: after_hash,
        epistemic_state,
        synced_files,
        validation_errors,
        validation_warnings,
        findings: entry_findings,
        newly_stale_verifications: newly_stale,
        total_stale_verifications: total_stale,
        warnings,
        stale_diff_hint,
    })
}

fn entry_has_prior_verifications(
    session: &mut EngineSession,
    principal: &Principal,
    kb: &str,
    id: &str,
) -> bool {
    let Ok(Outcome::Meta(meta)) = session.execute_as(
        principal,
        Request::MetaList(MetaListRequest {
            kb: Some(kb.to_owned()),
            id: id.to_owned(),
            kind: Some(MetaKind::Verification),
            ..MetaListRequest::default()
        }),
    ) else {
        return false;
    };
    !meta.records.is_empty()
}

fn collect_stale_record_ids(
    session: &mut EngineSession,
    principal: &Principal,
    kb: &str,
    id: &str,
) -> BTreeSet<String> {
    let Ok(Outcome::MetaStaleDiff(diff)) = session.execute_as(
        principal,
        Request::MetaStaleDiff(MetaStaleDiffRequest {
            kb: Some(kb.to_owned()),
            id: id.to_owned(),
            record_id: None,
        }),
    ) else {
        return BTreeSet::new();
    };
    diff.diffs.into_iter().map(|d| d.record_id).collect()
}

fn collect_post_edit_stale(
    session: &mut EngineSession,
    principal: &Principal,
    kb: &str,
    id: &str,
    before_stale: &BTreeSet<String>,
) -> (EpistemicState, usize, Vec<StaleVerificationSummary>) {
    let Ok(Outcome::MetaStaleDiff(diff)) = session.execute_as(
        principal,
        Request::MetaStaleDiff(MetaStaleDiffRequest {
            kb: Some(kb.to_owned()),
            id: id.to_owned(),
            record_id: None,
        }),
    ) else {
        return (EpistemicState::Unverified, 0, Vec::new());
    };
    let newly_stale: Vec<StaleVerificationSummary> = diff
        .diffs
        .iter()
        .filter(|d| !before_stale.contains(&d.record_id))
        .map(|d| StaleVerificationSummary {
            record_id: d.record_id.clone(),
            target: d.target.clone(),
            author: d.author.clone(),
        })
        .collect();
    (diff.epistemic.state, diff.stale_count, newly_stale)
}

pub(crate) fn resolve_editor_command() -> Result<Vec<String>, FesError> {
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    resolve_editor_from_values(visual.as_deref(), editor.as_deref())
}

pub(crate) fn resolve_editor_from_values(
    visual: Option<&str>,
    editor: Option<&str>,
) -> Result<Vec<String>, FesError> {
    let raw = visual
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| editor.map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "neither $VISUAL nor $EDITOR is set",
            )
            .with_suggestion("Set $VISUAL or $EDITOR (for example: export EDITOR=vim)")
        })?;
    split_editor_words(raw)
}

fn split_editor_words(raw: &str) -> Result<Vec<String>, FesError> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    for ch in raw.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escape = true,
                other => current.push(other),
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => escape = true,
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if in_single || in_double || escape {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("unterminated quote or escape in editor command '{raw}'"),
        ));
    }
    if !current.is_empty() {
        words.push(current);
    }
    if words.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "editor command is empty",
        ));
    }
    Ok(words)
}

fn launch_editor(editor_cmd: &[String], file_path: &Path) -> Result<(), FesError> {
    let Some((program, args)) = editor_cmd.split_first() else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "editor command is empty",
        ));
    };
    let status = Command::new(program)
        .args(args)
        .arg(file_path)
        .status()
        .map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed launching editor '{program}': {e}"),
            )
            .with_suggestion("Check that $VISUAL / $EDITOR points to an executable program.")
        })?;
    if !status.success() {
        let code_str = status.code().map_or_else(
            || "terminated by signal".to_owned(),
            |c| format!("exit {c}"),
        );
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("editor '{program}' exited unsuccessfully ({code_str})"),
        ));
    }
    Ok(())
}

fn render_edit_report(r: &EditReport, format: OutputFormat, color: bool) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Jsonl => serde_json::to_string(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => fes2_model::yaml::to_string(r)
            .map(|s| s.trim_end_matches('\n').to_owned())
            .unwrap_or_else(|_| "---".to_owned()),
        OutputFormat::Ids => s_in(&r.entry_ref),
        OutputFormat::Markdown => s_ml(&render_edit_markdown(r)),
        OutputFormat::Agent => s_ml(&render_edit_text(r, false)),
        OutputFormat::Text => {
            let out = render_edit_text(r, color);
            if color {
                out
            } else {
                s_ml(&out)
            }
        }
    }
}

fn render_edit_text(r: &EditReport, color: bool) -> String {
    let change_label = if r.changed {
        style_green("saved & synced", color)
    } else {
        "unchanged".to_owned()
    };
    let mut lines = vec![format!(
        "[{}] {} ({}) [{}] — {change_label}",
        s_in(&r.library),
        style_bold(&s_in(&r.entry_ref), color),
        s_in(&r.path),
        styled_epistemic_badge(r.epistemic_state, color),
    )];

    if r.validation_errors > 0 || r.validation_warnings > 0 {
        let err_s = if r.validation_errors > 0 {
            style_red(&format!("{} error(s)", r.validation_errors), color)
        } else {
            "0 errors".to_owned()
        };
        let warn_s = if r.validation_warnings > 0 {
            style_yellow(&format!("{} warning(s)", r.validation_warnings), color)
        } else {
            "0 warnings".to_owned()
        };
        lines.push(format!("  validation: {err_s}, {warn_s}"));
        for f in &r.findings {
            let sev = match f.severity {
                LintSeverity::Error => style_red("error", color),
                LintSeverity::Warning => style_yellow("warning", color),
            };
            lines.push(format!(
                "    - [{sev}] {}: {}",
                s_in(&f.rule),
                s_in(&f.message)
            ));
        }
    }

    for warn in &r.warnings {
        lines.push(format!(
            "  {} {}",
            style_yellow("warning:", color),
            s_in(warn)
        ));
    }
    if !r.newly_stale_verifications.is_empty() {
        let targets: Vec<String> = r
            .newly_stale_verifications
            .iter()
            .map(|s| s_in(&s.target))
            .collect();
        let hint = r
            .stale_diff_hint
            .as_deref()
            .map(|h| format!(" — inspect: {}", style_cyan(&s_in(h), color)))
            .unwrap_or_default();
        lines.push(format!(
            "  {} {} verification anchor(s) became stale ({}){hint}",
            style_yellow("warning:", color),
            r.newly_stale_verifications.len(),
            targets.join(", "),
        ));
    } else if let Some(hint) = &r.stale_diff_hint {
        lines.push(format!(
            "  {} {} stale verification anchor(s) — inspect: {}",
            style_yellow("note:", color),
            r.total_stale_verifications,
            style_cyan(&s_in(hint), color),
        ));
    }
    lines.join("\n")
}

fn render_edit_markdown(r: &EditReport) -> String {
    let status = if r.changed {
        "saved & synced"
    } else {
        "unchanged"
    };
    let mut lines = vec![
        format!("## Edited `{}`", s_in(&r.entry_ref)),
        String::new(),
        format!("- **Path:** `{}` ({status})", s_in(&r.path)),
        format!("- **Epistemic:** `{}`", r.epistemic_state.as_str()),
        format!(
            "- **Validation:** {} error(s), {} warning(s)",
            r.validation_errors, r.validation_warnings
        ),
    ];
    for warn in &r.warnings {
        lines.push(format!("- **Warning:** {}", s_in(warn)));
    }
    if !r.newly_stale_verifications.is_empty() {
        let targets: Vec<String> = r
            .newly_stale_verifications
            .iter()
            .map(|s| format!("`{}`", s_in(&s.target)))
            .collect();
        lines.push(format!(
            "- **Newly stale verifications:** {} ({})",
            r.newly_stale_verifications.len(),
            targets.join(", ")
        ));
    }
    if let Some(hint) = &r.stale_diff_hint {
        lines.push(format!("- **Inspect stale diff:** `{}`", s_in(hint)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{resolve_editor_from_values, split_editor_words};

    #[test]
    fn editor_resolution_prefers_visual_then_editor_and_splits_quoted_args() {
        assert_eq!(
            resolve_editor_from_values(Some("code --wait"), Some("vim")).unwrap(),
            vec!["code", "--wait"]
        );
        assert_eq!(
            resolve_editor_from_values(Some("   "), Some("nvim -u NONE")).unwrap(),
            vec!["nvim", "-u", "NONE"]
        );
        assert!(resolve_editor_from_values(None, None).is_err());
        assert!(resolve_editor_from_values(Some(""), Some("  ")).is_err());
        assert_eq!(
            split_editor_words("'/path/with spaces/edit.sh' --flag \"hello world\"").unwrap(),
            vec!["/path/with spaces/edit.sh", "--flag", "hello world"]
        );
        assert!(split_editor_words("vim 'unclosed").is_err());
    }
}
