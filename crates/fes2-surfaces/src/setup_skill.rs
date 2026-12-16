use crate::cli_args::OutputFormat;
use crate::render::render_error;
use clap::ValueEnum;
use fes2_model::{ErrorCode, FesError};
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SkillTarget {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

impl SkillTarget {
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

pub fn run_mcp_setup(cwd: &Path, project: bool, format: OutputFormat) -> i32 {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let entry = json!({
        "command": "fes2",
        "args": ["mcp", "-C", canonical.display().to_string()]
    });
    let snippet = json!({
        "mcpServers": {
            "fes2": entry
        }
    });

    if project {
        let target_path = canonical.join(".mcp.json");
        let mut root_obj = match std::fs::read_to_string(&target_path) {
            Ok(existing) => {
                match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&existing)
                {
                    Ok(map) => map,
                    Err(e) => {
                        let fe = FesError::new(
                            ErrorCode::IoError,
                            format!(
                                "existing '{}' is not a JSON object: {e}",
                                target_path.display()
                            ),
                        );
                        eprintln!("{}", render_error(&fe, format));
                        return 3;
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
        servers.insert("fes2".to_owned(), entry);
        root_obj.insert("mcpServers".to_owned(), serde_json::Value::Object(servers));
        let rendered = match serde_json::to_string_pretty(&serde_json::Value::Object(root_obj)) {
            Ok(s) => format!("{s}\n"),
            Err(e) => {
                let fe = FesError::new(ErrorCode::IoError, e.to_string());
                eprintln!("{}", render_error(&fe, format));
                return 3;
            }
        };
        if let Err(e) = std::fs::write(&target_path, rendered) {
            let fe = FesError::new(
                ErrorCode::IoError,
                format!("failed writing '{}': {e}", target_path.display()),
            );
            eprintln!("{}", render_error(&fe, format));
            return 3;
        }
        let doc = json!({
            "ok": true,
            "written": target_path.display().to_string(),
            "config": snippet
        });
        let payload = match format {
            OutputFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default(),
            OutputFormat::Jsonl => serde_json::to_string(&doc).unwrap_or_default(),
            OutputFormat::Yaml => serde_yaml::to_string(&snippet).unwrap_or_default(),
            OutputFormat::Ids | OutputFormat::Text => {
                format!("Wrote MCP configuration to {}\n", target_path.display())
            }
        };
        let _ = crate::write_stdout_line(payload.trim_end());
        return 0;
    }

    let payload = match format {
        OutputFormat::Yaml => serde_yaml::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&snippet).unwrap_or_default(),
        OutputFormat::Json | OutputFormat::Ids | OutputFormat::Text => {
            serde_json::to_string_pretty(&snippet).unwrap_or_default()
        }
    };
    let _ = crate::write_stdout_line(&payload);
    0
}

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
    if let Err(e) = std::fs::write(&dest, bundled_skill_markdown()) {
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
        OutputFormat::Ids | OutputFormat::Text => {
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

fn bundled_skill_markdown() -> &'static str {
    r#"---
name: fes2
description: Operate FeS2 (fes2 / fes) knowledge bases with truth-functional verification, WAL leases, and safe commits.
---

# FeS2 Workflow

1. **Orient first:** Run `fes orient` (or call `kb_orient`) to inspect KBs, declared types, state machines, and epistemic counts.
2. **Pull work atomically:** Run `fes queue ready`, then `fes orient <profile> <id> --claim <worker> --ttl 1800` (exit code `4` means another worker holds the lease).
3. **Read with hashes:** Always inspect `content_hash` (`fes get <id>`) or section `value_hash` (`fes section <id> ^block`) before writing.
4. **Surgical writes:** Use `fes patch <id> --expect-hash <hash> ...` (or `kb_patch`) rather than rewriting whole files.
5. **Truth-functional verification:** Never cite `kb:*` alone or Tier `3` commentary as `verified`. Pass `--source-tier 1A|1B|2` and `--source <primary-ref>` to `fes meta verify`, or import clean `VerifiedAbsence` Proviso results via `fes meta sweep --from-proviso -`.
6. **Commit scoped paths cleanly:** Run `fes commit <id> -m "..."` so only the entry Markdown and `.kb/meta/` files are committed.

## `kb.yaml` v2 Tips & Anchors

- **`orient_profiles.<name>.budget_words`:** Cap per-session context words (`fes orient <profile> <id> --budget <N>` overrides at runtime), using `sections[].cap_words` and `meta_tail` to bound noisy ledgers.
- **`protocols.claimable`:** Mark work-item types queue-dispatchable by mapping `state`, `dispatchable_states`, `effective_in_progress_state`, `review_state`, `approved_state`, `priority`, and `blocked_by`.
- **`state_machine`:** Declare `field`, `initial`, `settled`, `states`, and directed `transitions` (with optional `reason_required: true`) so invalid transitions fail with `CONFLICT`/`VALIDATION_FAILED`.
- **`.kb/meta/` anchors:** Anchor verifications and challenges precisely to `entry`, `field:<name>`, `^block-id` (`block:^id`), `#heading` (`heading:slug`), or `quote` (with `--quote "..."`) so edits outside an anchor never false-stale unrelated claims.
"#
}
