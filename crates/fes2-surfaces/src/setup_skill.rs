use crate::cli_args::OutputFormat;
use crate::render::render_error;
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use clap::{Subcommand, ValueEnum};
use fes2_engine::{blake3_hex, read_regular_file_nofollow, UndoLog};
use fes2_model::{ErrorCode, FesError};
use serde_json::json;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Supported coding-agent skill targets for `fes skill install`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SkillTarget {
    Claude,
    Codex,
    Cursor,
    Antigravity,
    Pi,
}

#[derive(Debug, Subcommand)]
pub enum SkillSubcommand {
    /// Install the bundled FeS2 skill into a client-specific location
    Install {
        /// Agent harness target (`claude`, `codex`, `cursor`, `antigravity`, `pi`)
        #[arg(long, value_enum)]
        target: SkillTarget,
        /// Base directory override for project-local install (defaults to current working directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Install into the project-local skill directory (default)
        #[arg(long)]
        project: bool,
        /// Install into the user's global skill directory (e.g. `~/.pi/agent/skills/fes2/SKILL.md`)
        #[arg(long)]
        global: bool,
        /// Replace an existing user-modified host skill file instead of refusing
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct SkillInstallOptions<'a> {
    pub target: SkillTarget,
    pub dir: Option<&'a Path>,
    pub project: bool,
    pub global: bool,
    pub force: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct McpSetupOptions<'a> {
    pub project: bool,
    pub command: &'a str,
    pub no_cwd: bool,
    pub force: bool,
}

impl SkillTarget {
    /// Returns lowercase CLI identifier for this agent target.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::Pi => "pi",
        }
    }

    fn default_rel_path(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills/fes2/SKILL.md",
            Self::Codex => ".agents/skills/fes2/SKILL.md",
            Self::Cursor => ".cursor/rules/fes2.mdc",
            Self::Antigravity => ".gemini/skills/fes2/SKILL.md",
            Self::Pi => ".pi/skills/fes2/SKILL.md",
        }
    }

    fn global_rel_path(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills/fes2/SKILL.md",
            Self::Codex => ".agents/skills/fes2/SKILL.md",
            Self::Cursor => ".cursor/rules/fes2.mdc",
            Self::Antigravity => ".gemini/skills/fes2/SKILL.md",
            Self::Pi => ".pi/agent/skills/fes2/SKILL.md",
        }
    }
}

/// Prints or updates `.mcp.json` with a direct `fes2 mcp` server entry.
pub fn run_mcp_setup(cwd: &Path, opts: McpSetupOptions<'_>, format: OutputFormat) -> i32 {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let bin = if opts.command.trim().is_empty() {
        "fes2"
    } else {
        opts.command.trim()
    };
    let args = if opts.no_cwd {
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

    if opts.project {
        return write_project_mcp_json(&canonical, &entry, &snippet, opts.force, format);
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

struct McpMergePlan {
    rendered: String,
    replaced: Option<String>,
    unchanged: bool,
}

fn read_host_file_nofollow(path: &Path, label: &str) -> Result<Option<Vec<u8>>, FesError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "refusing symlink or non-regular {label} path '{}'",
                        path.display()
                    ),
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", path.display()),
            ));
        }
    }
    read_regular_file_nofollow(path).map(Some).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", path.display()),
        )
    })
}

fn prepare_mcp_json_merge(
    target_path: &Path,
    entry: &serde_json::Value,
    force: bool,
) -> Result<McpMergePlan, FesError> {
    let mut replaced: Option<String> = None;
    let existing_bytes = read_host_file_nofollow(target_path, "host config")?;
    let mut had_valid_root = false;
    let mut root_obj = match existing_bytes {
        Some(bytes) => {
            let existing = String::from_utf8(bytes).map_err(|e| {
                FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing lossy rewrite of non-UTF-8 host config '{}': {e}",
                        target_path.display()
                    ),
                )
            })?;
            match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&existing) {
                Ok(map) => {
                    had_valid_root = true;
                    map
                }
                Err(_e) if force => {
                    replaced = Some(format!(
                        "unparseable .mcp.json ({} bytes, {})",
                        existing.len(),
                        blake3_hex(existing.as_bytes())
                    ));
                    serde_json::Map::new()
                }
                Err(e) => {
                    return Err(FesError::new(
                        ErrorCode::Conflict,
                        format!(
                            "refusing lossy rewrite of unparseable host config '{}': {e}",
                            target_path.display()
                        ),
                    )
                    .with_suggestion(
                        "Fix the JSON syntax manually or pass --force to replace it.",
                    ));
                }
            }
        }
        None => serde_json::Map::new(),
    };

    let mut had_servers_object = false;
    let mut servers = match root_obj.get("mcpServers") {
        Some(serde_json::Value::Object(map)) => {
            had_servers_object = true;
            map.clone()
        }
        Some(other) if force => {
            replaced = Some(format!("non-object 'mcpServers' ({other})"));
            serde_json::Map::new()
        }
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "refusing lossy rewrite of non-object 'mcpServers' in '{}' without --force",
                    target_path.display()
                ),
            )
            .with_suggestion("Fix 'mcpServers' manually or pass --force to replace it."));
        }
        None => serde_json::Map::new(),
    };

    let mut unchanged = false;
    if let Some(prev) = servers.get("fes2") {
        if prev == entry {
            unchanged = had_valid_root && had_servers_object && replaced.is_none();
        } else {
            if !force {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing to overwrite existing 'mcpServers.fes2' entry in '{}' without --force",
                        target_path.display()
                    ),
                )
                .with_suggestion("Inspect the existing entry or pass --force to replace it."));
            }
            replaced = Some(format!("existing mcpServers.fes2 ({prev})"));
        }
    }

    servers.insert("fes2".to_owned(), entry.clone());
    root_obj.insert("mcpServers".to_owned(), serde_json::Value::Object(servers));
    let rendered = serde_json::to_string_pretty(&serde_json::Value::Object(root_obj))
        .map(|s| format!("{s}\n"))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    Ok(McpMergePlan {
        rendered,
        replaced,
        unchanged,
    })
}

fn write_project_mcp_json(
    canonical: &Path,
    entry: &serde_json::Value,
    snippet: &serde_json::Value,
    force: bool,
    format: OutputFormat,
) -> i32 {
    let target_path = canonical.join(".mcp.json");
    let plan = match prepare_mcp_json_merge(&target_path, entry, force) {
        Ok(res) => res,
        Err(fe) => {
            eprintln!("{}", render_error(&fe, format));
            return fe.code.exit_category().exit_code();
        }
    };
    if !plan.unchanged {
        let mut undo = UndoLog::new();
        if let Err(err) = undo.write_file_atomic(&target_path, plan.rendered.as_bytes()) {
            let fe = undo.attach_rollback_to_error(err);
            eprintln!("{}", render_error(&fe, format));
            return fe.code.exit_category().exit_code();
        }
        undo.commit();
    }

    let mut doc = json!({
        "ok": true,
        "written": target_path.display().to_string(),
        "config": snippet
    });
    if let (Some(rep), Some(obj)) = (plan.replaced.as_deref(), doc.as_object_mut()) {
        obj.insert("replaced".to_owned(), json!(rep));
    }
    let payload = match format {
        OutputFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&doc).unwrap_or_default(),
        OutputFormat::Yaml => serde_yaml::to_string(&doc).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown => match plan.replaced {
            Some(rep) => format!(
                "Wrote MCP configuration to {} (replaced: {})\n",
                s_in(&target_path.display().to_string()),
                s_in(&rep)
            ),
            None => format!(
                "Wrote MCP configuration to {}\n",
                s_in(&target_path.display().to_string())
            ),
        },
    };
    let _ = crate::write_stdout_line(payload.trim_end());
    0
}

fn resolve_home_dir() -> Result<PathBuf, FesError> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    Err(FesError::new(
        ErrorCode::IoError,
        "unable to resolve user home directory (HOME / USERPROFILE not set)",
    ))
}

fn resolve_skill_install_dest(
    cwd: &Path,
    opts: SkillInstallOptions<'_>,
) -> Result<PathBuf, FesError> {
    if opts.global {
        if opts.dir.is_some() || opts.project {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "cannot combine --global with --dir or --project",
            ));
        }
        let home = resolve_home_dir()?;
        return Ok(home.join(opts.target.global_rel_path()));
    }
    let base = opts.dir.map_or_else(|| cwd.to_path_buf(), PathBuf::from);
    Ok(base.join(opts.target.default_rel_path()))
}

enum SkillWriteAction {
    Write { replaced: Option<String> },
    Unchanged,
}

fn check_existing_skill_file(
    dest: &Path,
    desired: &[u8],
    force: bool,
) -> Result<SkillWriteAction, FesError> {
    let Some(existing) = read_host_file_nofollow(dest, "skill destination")? else {
        return Ok(SkillWriteAction::Write { replaced: None });
    };
    if existing == desired {
        return Ok(SkillWriteAction::Unchanged);
    }
    if !force {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!(
                "refusing to overwrite modified host skill file '{}' without --force",
                dest.display()
            ),
        )
        .with_suggestion("Inspect the existing skill file or pass --force to replace it."));
    }
    Ok(SkillWriteAction::Write {
        replaced: Some(format!(
            "existing skill file ({} bytes, {})",
            existing.len(),
            blake3_hex(&existing)
        )),
    })
}

/// Writes the bundled FeS2 agent skill file to a target-specific path (project-local or `--global`).
pub fn run_skill_install(cwd: &Path, opts: SkillInstallOptions<'_>, format: OutputFormat) -> i32 {
    let dest = match resolve_skill_install_dest(cwd, opts) {
        Ok(p) => p,
        Err(fe) => {
            eprintln!("{}", render_error(&fe, format));
            return fe.code.exit_category().exit_code();
        }
    };
    let desired = bundled_skill_markdown(opts.target);
    let replaced = match check_existing_skill_file(&dest, desired.as_bytes(), opts.force) {
        Ok(SkillWriteAction::Unchanged) => None,
        Ok(SkillWriteAction::Write { replaced }) => {
            let mut undo = UndoLog::new();
            if let Err(err) = undo.write_file_atomic(&dest, desired.as_bytes()) {
                let fe = undo.attach_rollback_to_error(err);
                eprintln!("{}", render_error(&fe, format));
                return fe.code.exit_category().exit_code();
            }
            undo.commit();
            replaced
        }
        Err(fe) => {
            eprintln!("{}", render_error(&fe, format));
            return fe.code.exit_category().exit_code();
        }
    };

    let mut doc = json!({
        "ok": true,
        "target": opts.target.as_str(),
        "path": dest.display().to_string()
    });
    if let (Some(rep), Some(obj)) = (replaced.as_deref(), doc.as_object_mut()) {
        obj.insert("replaced".to_owned(), json!(rep));
    }
    let out = match format {
        OutputFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&doc).unwrap_or_default(),
        OutputFormat::Yaml => serde_yaml::to_string(&doc).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown => match replaced {
            Some(rep) => format!(
                "Installed FeS2 skill ({}) to {} (replaced: {})",
                opts.target.as_str(),
                s_in(&dest.display().to_string()),
                s_in(&rep)
            ),
            None => format!(
                "Installed FeS2 skill ({}) to {}",
                opts.target.as_str(),
                s_in(&dest.display().to_string())
            ),
        },
    };
    let _ = crate::write_stdout_line(out.trim_end());
    0
}

fn bundled_skill_markdown(target: SkillTarget) -> String {
    match target {
        SkillTarget::Pi => bundled_pi_skill_markdown().to_owned(),
        SkillTarget::Cursor => format!(
            "---\ndescription: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI/MCP with truth-functional verification, WAL leases, and safe commits.\nalwaysApply: false\n---\n\n{}",
            bundled_skill_body()
        ),
        SkillTarget::Claude | SkillTarget::Codex | SkillTarget::Antigravity => format!(
            "---\nname: fes2\ndescription: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI/MCP with truth-functional verification, WAL leases, and safe commits.\n---\n\n{}",
            bundled_skill_body()
        ),
    }
}

fn bundled_pi_skill_markdown() -> &'static str {
    r#"---
name: fes2
description: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI with truth-functional verification, WAL leases, and safe commits.
---

# FeS2 CLI Workflow (Pi)

Use `fes` (or `fes2`) directly from the shell. Output defaults to JSON when piped and text on a TTY (`--json`, `--jsonl`, `--ids`, `--format markdown`).

1. **Orient first:** Run `fes orient` to inspect KBs, declared types, `orient_profiles`, state machines, and epistemic counts. Use `fes kb list` / `fes kb add` / `fes kb discover` to manage registered KBs.
2. **Pull work atomically:** Run `fes queue ready`, then `fes orient <profile> <id> --claim <worker> --ttl 1800` (or `fes queue claim <id> --worker <worker>`). Exit code `4` (`LEASE_HELD`) means another worker holds the active WAL lease.
3. **Search and read with hashes:** Use `fes query "<terms>" --where status=open`, `fes get <id>`, and `fes section <id> ^block` to obtain `content_hash` or `value_hash` before editing.
4. **Surgical writes:** Use `fes patch <id> --expect-hash <hash> ...` (preview with `--dry-run`) rather than rewriting whole files. Commit entry Markdown and `.kb/meta/` atomically with `fes commit <id> -m "..."`.
5. **Lint and inspect findings:** Run `fes lint --json || true` to inspect structured findings without aborting a shell step (`fes lint` exits `5` when `error_count > 0`, and `0` when clean or warning-only).
6. **Truth-functional verification & Proviso handoffs:**
   - Positive verification: pass `--source-tier 1A|1B|2` and an external `--source <primary-ref>` to `fes meta verify <id> --target <anchor> ...` (never cite `kb:*` alone or Tier `3` as `verified`).
   - Lockstep `proviso` sweeps: invoke `proviso` with `--exit-zero` (or `PROVISO_EXIT_ZERO=1`) and `--out <path>`, then import clean `VerifiedAbsence` or `Hit` records with `fes meta sweep <id> --from-proviso <path>` (or `--from-proviso -` from stdin).
   - Operational blockers (`AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`) are rejected as sweeps; record them with `fes meta log <id> --kind work-log --note "..."`.

## Exit Codes

- `0`: Healthy success (including zero-hit `fes query` and warning-only `fes lint`).
- `1`: Domain refusal (`NOT_FOUND`, `CONFLICT`, `PERMISSION_DENIED`, `VALIDATION_FAILED`).
- `2`: Usage or invalid argument error.
- `3`: Operational I/O or index error.
- `4`: `LEASE_HELD` (claim race lost; pick another ready item).
- `5`: Lint or artifact integrity findings (`fes lint` or `fes artifact verify` with `error_count > 0`; use `fes lint --json || true` to inspect findings).

## Skill Placement

- Project-local: `fes skill install --target pi` (writes `.pi/skills/fes2/SKILL.md`).
- User-global: `fes skill install --target pi --global` (writes `~/.pi/agent/skills/fes2/SKILL.md`).
"#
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

- **Declared `meta_fields:` extraction & legacy cleanup:** FeS2 opens Format-1 and schema-less KBs in place with zero migration. Preview declared `meta_fields:` extraction via `fes migrate <kb-dir> --dry-run` (or `--inline --dry-run` for the inverse), and use `./scripts/fes2-legacy-tools.py` for one-off legacy ID pinning or cross-KB link qualification.
- **Configure personal libraries:** Register multi-KB workspaces in `~/.config/fes2/config.toml` (`[libraries.<name>]`) or `$FES2_CONFIG`, select with `FES2_LIBRARY=<name>`, and configure MCP via `fes mcp-setup --project` (or `--no-cwd`).

## `kb.yaml` v2 Tips & Anchors

- **`orient_profiles.<name>.budget_words`:** Cap per-session context words (`fes orient <profile> <id> --budget <N>` overrides at runtime), using `sections[].cap_words` and `meta_tail` to bound noisy ledgers.
- **`protocols.claimable`:** Mark work-item types queue-dispatchable by mapping `state`, `dispatchable_states`, `effective_in_progress_state`, `review_state`, `approved_state`, `priority`, and `blocked_by`.
- **`state_machine`:** Declare `field`, `initial`, `settled`, `states`, and directed `transitions` (with optional `reason_required: true`) so invalid transitions fail with `CONFLICT`/`VALIDATION_FAILED`.
- **`.kb/meta/` anchors:** Anchor verifications and challenges precisely to `entry`, `field:<name>`, `^block-id` (`block:^id`), `#heading` (`heading:slug`), or `quote` (with `--quote "..."`) so edits outside an anchor never false-stale unrelated claims.
"#
}
