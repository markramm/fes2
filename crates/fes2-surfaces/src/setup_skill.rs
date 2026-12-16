use crate::cli_args::OutputFormat;
use crate::render::render_error;
use clap::ValueEnum;
use fes2_model::{ErrorCode, FesError};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Supported coding-agent skill targets for `fes skill install`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SkillTarget {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

impl SkillTarget {
    /// Returns lowercase CLI identifier for this agent target.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
        }
    }

    fn default_rel_path(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills/fes2/SKILL.md",
            Self::Codex => ".agents/skills/fes2/SKILL.md",
            Self::Cursor => ".cursor/rules/fes2.mdc",
            Self::Antigravity => ".gemini/skills/fes2/SKILL.md",
        }
    }
}

/// Prints or updates `.mcp.json` with a direct `fes2 mcp` server entry.
pub fn run_mcp_setup(
    cwd: &Path,
    project: bool,
    command: &str,
    no_cwd: bool,
    format: OutputFormat,
) -> i32 {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let bin = if command.trim().is_empty() {
        "fes2"
    } else {
        command.trim()
    };
    let args = if no_cwd {
        vec!["mcp".to_owned()]
    } else {
        vec![
            "mcp".to_owned(),
            "-C".to_owned(),
            canonical.display().to_string(),
        ]
    };
    let entry = json!({
        "command": bin,
        "args": args
    });
    let snippet = json!({
        "mcpServers": {
            "fes2": entry
        }
    });

    if project {
        return write_project_mcp_json(&canonical, &entry, &snippet, format);
    }

    let payload = match format {
        OutputFormat::Yaml => serde_yaml::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Json | OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown => {
            serde_json::to_string_pretty(&snippet).unwrap_or_default()
        }
    };
    let _ = crate::write_stdout_line(&payload);
    0
}

fn write_project_mcp_json(
    canonical: &Path,
    entry: &serde_json::Value,
    snippet: &serde_json::Value,
    format: OutputFormat,
) -> i32 {
    let target_path = canonical.join(".mcp.json");
    let mut root_obj = match std::fs::read_to_string(&target_path) {
        Ok(existing) => {
            match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&existing) {
                Ok(map) => map,
                Err(e) => {
                    let fe = FesError::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "existing '{}' is not a JSON object: {e}",
                            target_path.display()
                        ),
                    );
                    eprintln!("{}", render_error(&fe, format));
                    return fe.code.exit_category().exit_code();
                }
            }
        }
        Err(_) => serde_json::Map::new(),
    };
    let mut servers = root_obj
        .get("mcpServers")
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    servers.insert("fes2".to_owned(), entry.clone());
    root_obj.insert("mcpServers".to_owned(), serde_json::Value::Object(servers));
    let rendered = match serde_json::to_string_pretty(&serde_json::Value::Object(root_obj)) {
        Ok(s) => format!("{s}\n"),
        Err(e) => {
            let fe = FesError::new(ErrorCode::IoError, e.to_string());
            eprintln!("{}", render_error(&fe, format));
            return fe.code.exit_category().exit_code();
        }
    };
    if let Err(e) = std::fs::write(&target_path, rendered) {
        let fe = FesError::new(
            ErrorCode::IoError,
            format!("failed writing '{}': {e}", target_path.display()),
        );
        eprintln!("{}", render_error(&fe, format));
        return fe.code.exit_category().exit_code();
    }
    let doc = json!({
        "ok": true,
        "written": target_path.display().to_string(),
        "config": snippet
    });
    let payload = match format {
        OutputFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&doc).unwrap_or_default(),
        OutputFormat::Yaml => serde_yaml::to_string(snippet).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown => {
            format!("Wrote MCP configuration to {}\n", target_path.display())
        }
    };
    let _ = crate::write_stdout_line(payload.trim_end());
    0
}

/// Writes the bundled FeS2 agent skill file to a target-specific relative path under `dir` (or `cwd`).
pub fn run_skill_install(
    cwd: &Path,
    target: SkillTarget,
    dir: Option<&Path>,
    format: OutputFormat,
) -> i32 {
    let base = dir.map_or_else(|| cwd.to_path_buf(), PathBuf::from);
    let dest = base.join(target.default_rel_path());
    if let Some(parent) = dest.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            let fe = FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed creating skill directory '{}': {e}",
                    parent.display()
                ),
            );
            eprintln!("{}", render_error(&fe, format));
            return 3;
        }
    }
    if let Err(e) = std::fs::write(&dest, bundled_skill_markdown(target)) {
        let fe = FesError::new(
            ErrorCode::IoError,
            format!("failed writing skill file '{}': {e}", dest.display()),
        );
        eprintln!("{}", render_error(&fe, format));
        return 3;
    }
    let doc = json!({
        "ok": true,
        "target": target.as_str(),
        "path": dest.display().to_string()
    });
    let out = match format {
        OutputFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&doc).unwrap_or_default(),
        OutputFormat::Yaml => serde_yaml::to_string(&doc).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown => {
            format!(
                "Installed FeS2 skill ({}) to {}",
                target.as_str(),
                dest.display()
            )
        }
    };
    let _ = crate::write_stdout_line(out.trim_end());
    0
}

fn bundled_skill_markdown(target: SkillTarget) -> String {
    let frontmatter = match target {
        SkillTarget::Cursor => {
            "---\ndescription: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI/MCP with truth-functional verification, WAL leases, and safe commits.\nalwaysApply: false\n---\n\n"
        }
        SkillTarget::Claude | SkillTarget::Codex | SkillTarget::Antigravity => {
            "---\nname: fes2\ndescription: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI/MCP with truth-functional verification, WAL leases, and safe commits.\n---\n\n"
        }
    };
    format!("{frontmatter}{}", bundled_skill_body())
}

fn bundled_skill_body() -> &'static str {
    r#"# FeS2 Workflow

1. **Orient first:** Run `fes orient` (or call `kb_orient`) to inspect KBs, declared types, `orient_profiles`, state machines, and epistemic counts.
2. **Pull work atomically:** Run `fes queue ready`, then `fes orient <profile> <id> --claim <worker> --ttl 1800` (exit code `4` means another worker holds the lease).
3. **Read with hashes:** Always inspect `content_hash` (`fes get <id>`) or section `value_hash` (`fes section <id> ^block`) before writing.
4. **Surgical writes:** Use `fes patch <id> --expect-hash <hash> ...` (or `kb_patch`) rather than rewriting whole files, and preview with `--dry-run`.
5. **Truth-functional verification:** Never cite `kb:*` alone or Tier `3` commentary as `verified`. Pass `--source-tier 1A|1B|2` and `--source <primary-ref>` to `fes meta verify`, or import clean `VerifiedAbsence` results via `fes meta sweep --from-proviso -`.
6. **Commit scoped paths cleanly:** Run `fes commit <id> -m "..."` so only the entry Markdown and `.kb/meta/` files are committed.

## Research & Editorial Role Profiles

- **Research worker:** `fes orient research-worker <id> --claim <worker>` loads the focal target, verification/sweep/challenge/work-log tails, and 1-hop supporting/contradicting evidence within `budget_words`.
- **Editorial reviser:** `fes orient editorial-reviser <id>` loads the draft prose, recent `pass_log`/`review`/`comment`/`challenge` ledger records, and linked sources. Record revision passes via `fes meta log <id> --kind pass-log --verdict <outcome> --note "..."`.
- **Editorial fact-checker:** `fes orient editorial-fact-checker <id>` loads draft anchors alongside verification, challenge, sweep, and pass-log tails. Raise discrepancies with `fes meta challenge <id> --target <anchor> --note "..."` and clear them with `fes meta resolve <id> --challenge <rec-id> --note "..."`.

## Safe Migration & Setup

- **Pin IDs before migrating:** Preview non-destructively with `fes migrate <kb-dir> --pin-ids --dry-run` before running `--out <dir>` or `--in-place` on a clean Git checkout.
- **Configure personal libraries:** Register multi-KB workspaces in `~/.config/fes2/config.toml` (`[libraries.<name>]`) or `$FES2_CONFIG`, select with `FES2_LIBRARY=<name>`, and configure MCP via `fes mcp-setup --project` (or `--no-cwd`).

## `kb.yaml` v2 Tips & Anchors

- **`orient_profiles.<name>.budget_words`:** Cap per-session context words (`fes orient <profile> <id> --budget <N>` overrides at runtime), using `sections[].cap_words` and `meta_tail` to bound noisy ledgers.
- **`protocols.claimable`:** Mark work-item types queue-dispatchable by mapping `state`, `dispatchable_states`, `effective_in_progress_state`, `review_state`, `approved_state`, `priority`, and `blocked_by`.
- **`state_machine`:** Declare `field`, `initial`, `settled`, `states`, and directed `transitions` (with optional `reason_required: true`) so invalid transitions fail with `CONFLICT`/`VALIDATION_FAILED`.
- **`.kb/meta/` anchors:** Anchor verifications and challenges precisely to `entry`, `field:<name>`, `^block-id` (`block:^id`), `#heading` (`heading:slug`), or `quote` (with `--quote "..."`) so edits outside an anchor never false-stale unrelated claims.
"#
}
