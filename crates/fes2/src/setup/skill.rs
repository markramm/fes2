//! `fes skill install` writes the bundled skill file for a coding agent (`claude`, `codex`,
//! `cursor`, `antigravity`, `pi`). `fes mcp-setup` prints or updates `.mcp.json` with a
//! `fes2 mcp` server entry.

use crate::cli::args::OutputFormat;
use crate::render::render_error;
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use crate::setup::skill_templates::bundled_skill_markdown;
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
        OutputFormat::Yaml => fes2_model::yaml::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Json
        | OutputFormat::Ids
        | OutputFormat::Text
        | OutputFormat::Markdown
        | OutputFormat::Agent => serde_json::to_string_pretty(&snippet).unwrap_or_default(),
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
        OutputFormat::Yaml => fes2_model::yaml::to_string(&doc).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown | OutputFormat::Agent => {
            match plan.replaced {
                Some(rep) => format!(
                    "Wrote MCP configuration to {} (replaced: {})\n",
                    s_in(&target_path.display().to_string()),
                    s_in(&rep)
                ),
                None => format!(
                    "Wrote MCP configuration to {}\n",
                    s_in(&target_path.display().to_string())
                ),
            }
        }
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
        OutputFormat::Yaml => fes2_model::yaml::to_string(&doc).unwrap_or_default(),
        OutputFormat::Ids | OutputFormat::Text | OutputFormat::Markdown | OutputFormat::Agent => {
            match replaced {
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
            }
        }
    };
    let _ = crate::write_stdout_line(out.trim_end());
    0
}
