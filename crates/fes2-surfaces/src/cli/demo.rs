//! `fes demo`: create a small sample KB and print a six-step walkthrough of commands to run
//! against it.

use crate::cli::args::OutputFormat;
use crate::cli::convert::resolve_actor;
use crate::render::render_error;
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, FesError, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    PatchOp, PatchRequest, Principal, Request,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct DemoStep {
    pub step: usize,
    pub title: &'static str,
    pub command: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DemoOutcome {
    pub ok: bool,
    pub kb: &'static str,
    pub dir: String,
    pub template: &'static str,
    pub entries_created: usize,
    pub ready_entry: &'static str,
    pub blocked_entry: &'static str,
    pub stale_entry: &'static str,
    pub commands: Vec<DemoStep>,
}

/// Seeds a self-contained demo KB and prints a 6-step guided walkthrough.
pub(crate) fn run_demo_command(dir: Option<&Path>, cwd: &Path, format: OutputFormat) -> i32 {
    match seed_and_build_outcome(dir, cwd) {
        Ok(outcome) => {
            let rendered = render_demo_outcome(&outcome, format);
            let _ = crate::write_stdout_line(&rendered);
            0
        }
        Err(err) => {
            eprintln!("{}", render_error(&err, format));
            err.code.exit_category().exit_code()
        }
    }
}

fn seed_and_build_outcome(dir: Option<&Path>, cwd: &Path) -> Result<DemoOutcome, FesError> {
    let (kb_dir, is_auto_scratch) = resolve_or_create_demo_dir(dir, cwd)?;
    let canon_dir = match seed_demo_kb(&kb_dir) {
        Ok(path) => path,
        Err(err) => {
            if is_auto_scratch {
                let _ = std::fs::remove_dir_all(&kb_dir);
            }
            return Err(err);
        }
    };
    let dir_str = canon_dir.to_string_lossy().into_owned();
    let commands = build_demo_steps(&dir_str);

    Ok(DemoOutcome {
        ok: true,
        kb: "demo",
        dir: dir_str,
        template: "software",
        entries_created: 4,
        ready_entry: "task-1",
        blocked_entry: "task-2",
        stale_entry: "adr-0001",
        commands,
    })
}

/// The guided daily loop: `status` -> `query` -> ready queue -> claim + orient -> stale
/// verification diff -> `edit`. Every step is `fes -C <dir> <args...>`; `edit` opens `$EDITOR`.
fn build_demo_steps(dir_str: &str) -> Vec<DemoStep> {
    const STEPS: [(&str, &[&str]); 6] = [
        (
            "See the workspace at a glance: KBs, leases, stale claims, lint, next commands",
            &["status"],
        ),
        (
            "Search plain Markdown with sub-5ms structured queries",
            &["query", "blake3"],
        ),
        (
            "Inspect dependency-filtered ready work (task-2 is blocked by task-1)",
            &["queue", "ready"],
        ),
        (
            "Atomically claim WAL lease and load budgeted dev context",
            &[
                "orient",
                "dev",
                "task-1",
                "--claim",
                "demo-agent",
                "--budget",
                "400",
            ],
        ),
        (
            "Inspect prior-vs-current stale verification diff after an edit (meta verify -> stale)",
            &["meta", "stale-diff", "adr-0001"],
        ),
        (
            "Edit an entry in $EDITOR; FeS2 syncs, validates, and flags newly stale claims",
            &["edit", "task-1"],
        ),
    ];
    let quoted = shell_quote(dir_str);
    STEPS
        .iter()
        .enumerate()
        .map(|(i, (title, args))| {
            let rendered: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
            let mut argv = vec!["fes".to_owned(), "-C".to_owned(), dir_str.to_owned()];
            argv.extend(args.iter().map(|a| (*a).to_owned()));
            DemoStep {
                step: i + 1,
                title,
                command: format!("fes -C {quoted} {}", rendered.join(" ")),
                argv,
            }
        })
        .collect()
}

fn resolve_or_create_demo_dir(dir: Option<&Path>, cwd: &Path) -> Result<(PathBuf, bool), FesError> {
    if let Some(explicit) = dir {
        let validated = validate_explicit_demo_dir(explicit, cwd)?;
        return Ok((validated, false));
    }

    let tmp_root = std::env::temp_dir();
    std::fs::create_dir_all(&tmp_root).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed preparing temp directory '{}': {err}",
                tmp_root.display()
            ),
        )
    })?;
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    for attempt in 0u32..64 {
        let candidate = tmp_root.join(format!("fes2-demo-{pid}-{nanos}-{attempt}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok((candidate, true)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "failed creating scratch demo directory '{}': {err}",
                        candidate.display()
                    ),
                ));
            }
        }
    }

    Err(FesError::new(
        ErrorCode::IoError,
        "failed allocating unique scratch directory for demo",
    ))
}

fn validate_explicit_demo_dir(explicit: &Path, cwd: &Path) -> Result<PathBuf, FesError> {
    if explicit.as_os_str().is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "--dir path cannot be empty",
        ));
    }
    reject_symlink_components(explicit, cwd)?;

    let resolved = if explicit.is_absolute() {
        explicit.to_path_buf()
    } else {
        cwd.join(explicit)
    };
    match std::fs::symlink_metadata(&resolved) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("refusing symlink '--dir' target '{}'", resolved.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "'--dir' target '{}' exists and is not a directory",
                        resolved.display()
                    ),
                ));
            }
            if resolved.join("kb.yaml").exists() {
                return Err(FesError::new(
                    ErrorCode::DuplicateId,
                    format!("'{}' already exists", resolved.join("kb.yaml").display()),
                ));
            }
            let mut entries = std::fs::read_dir(&resolved).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed inspecting '{}': {err}", resolved.display()),
                )
            })?;
            if entries.next().is_some() {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing to seed demo into non-empty directory '{}'",
                        resolved.display()
                    ),
                )
                .with_suggestion("Pass an empty or new directory path to `fes demo --dir`."));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", resolved.display()),
            ));
        }
    }
    Ok(resolved)
}

fn reject_symlink_components(explicit: &Path, cwd: &Path) -> Result<(), FesError> {
    let is_abs = explicit.is_absolute();
    let mut cur = if is_abs {
        PathBuf::new()
    } else {
        cwd.to_path_buf()
    };
    let mut depth = 0usize;

    for comp in explicit.components() {
        match comp {
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::RootDir => cur.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                cur.push("..");
                depth = depth.saturating_add(1);
            }
            Component::Normal(seg) => {
                cur.push(seg);
                depth = depth.saturating_add(1);
                // On macOS, top-level `/tmp`, `/var`, and `/etc` are system symlinks into `/private/*`.
                if is_abs && depth == 1 && is_system_root_symlink(&cur) {
                    continue;
                }
                match std::fs::symlink_metadata(&cur) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(FesError::new(
                            ErrorCode::InvalidArgument,
                            format!("refusing symlink path component '{}'", cur.display()),
                        ));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == ErrorKind::NotFound => break,
                    Err(err) => {
                        return Err(FesError::new(
                            ErrorCode::IoError,
                            format!("failed inspecting '{}': {err}", cur.display()),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn is_system_root_symlink(path: &Path) -> bool {
    cfg!(target_os = "macos") && matches!(path.to_str(), Some("/tmp") | Some("/var") | Some("/etc"))
}

fn seed_demo_kb(kb_dir: &Path) -> Result<PathBuf, FesError> {
    let principal = Principal::local(resolve_actor(Some("demo-setup".to_owned())));
    let engine = Engine::new(kb_dir).with_explicit_cwd(true);
    engine.execute_as(
        &principal,
        Request::Init(InitRequest {
            dir: kb_dir.to_path_buf(),
            name: Some("demo".to_owned()),
            template: InitTemplate::Software,
        }),
    )?;

    let canon_dir = std::fs::canonicalize(kb_dir).unwrap_or_else(|_| kb_dir.to_path_buf());
    let standalone = Engine::new(&canon_dir).with_explicit_cwd(true);
    let mut session = standalone.open_standalone_session()?;
    for req in build_seed_requests() {
        session.sync_for_request(&principal, &req)?;
        session.execute_as(&principal, req)?;
    }
    session.execute_as(
        &principal,
        Request::Sync {
            kb: None,
            embed: false,
        },
    )?;
    Ok(canon_dir)
}

fn build_seed_requests() -> Vec<Request> {
    vec![
        create_adr_request(),
        verify_adr_block_request(),
        edit_adr_block_request(),
        create_component_request(),
        create_ready_task_request(),
        create_blocked_task_request(),
    ]
}

fn create_adr_request() -> Request {
    let mut fields = BTreeMap::new();
    fields.insert("status".to_owned(), json!("accepted"));
    Request::Create(CreateRequest {
        kb: None,
        entry_type: "adr".to_owned(),
        id: None,
        title: "Use BLAKE3 CAS for surgical edits".to_owned(),
        summary: Some(
            "Guard frontmatter and section patches with whole-file or layer blake3 hashes."
                .to_owned(),
        ),
        tags: vec!["architecture".to_owned(), "cas".to_owned()],
        fields,
        body: "\
## Context

Concurrent coding agents need conflict-safe frontmatter and section edits without reformatting Markdown.

## Decision

Guard every patch with whole-file or layer `blake3:` content hashes under per-KB advisory `flock`.

## Benchmark Evidence

Measured p99 patch latency under 1,000 entries at 3.8ms p99 on local NVMe. ^bench1
"
        .to_owned(),
        dry_run: false,
    })
}

fn verify_adr_block_request() -> Request {
    let mut data = BTreeMap::new();
    data.insert("source_tier".to_owned(), Value::String("1A".to_owned()));
    Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "adr-0001".to_owned(),
        author: "demo-verifier".to_owned(),
        kind: MetaKind::Verification,
        target: "^bench1".to_owned(),
        quote: None,
        source_ref: Some("bench-log-2026-12".to_owned()),
        scope: None,
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: "Confirmed 3.8ms p99 in raw benchmark trace".to_owned(),
    })
}

fn edit_adr_block_request() -> Request {
    Request::Patch(PatchRequest {
        kb: None,
        id: "adr-0001".to_owned(),
        expect_hash: None,
        expect_body_hash: None,
        expect_frontmatter_hash: None,
        reason: Some("Update p99 reading after follow-up run".to_owned()),
        ops: vec![PatchOp::ReplaceBlock {
            block_id: "^bench1".to_owned(),
            content:
                "Measured p99 patch latency under 1,000 entries at 4.4ms p99 after follow-up audit. ^bench1"
                    .to_owned(),
        }],
        dry_run: false,
        force: true,
        validate_link_targets: false,
    })
}

fn create_component_request() -> Request {
    let mut fields = BTreeMap::new();
    fields.insert("kind".to_owned(), json!("crate"));
    fields.insert("repo_path".to_owned(), json!("crates/fes2-patch"));
    fields.insert("implements".to_owned(), json!(["adr-0001"]));
    Request::Create(CreateRequest {
        kb: None,
        entry_type: "component".to_owned(),
        id: Some("comp-patcher".to_owned()),
        title: "Byte-preserving YAML and Markdown patcher".to_owned(),
        summary: Some("Surgical CAS edits preserving comments, key order, and prose.".to_owned()),
        tags: vec!["core".to_owned()],
        fields,
        body: "Implements whole-file `blake3` CAS and `^block-id` span replacement.\n".to_owned(),
        dry_run: false,
    })
}

fn create_ready_task_request() -> Request {
    let mut fields = BTreeMap::new();
    fields.insert("kind".to_owned(), json!("feature"));
    fields.insert("status".to_owned(), json!("accepted"));
    fields.insert("priority".to_owned(), json!("high"));
    fields.insert("rank".to_owned(), json!(1));
    fields.insert("touches".to_owned(), json!(["comp-patcher"]));
    fields.insert("tracks".to_owned(), json!(["adr-0001"]));
    Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".to_owned(),
        id: Some("task-1".to_owned()),
        title: "Surface disjoint CAS hashes in agent orient brief".to_owned(),
        summary: Some("Include content_hash, frontmatter_hash, and body_hash.".to_owned()),
        tags: vec!["agent-ux".to_owned()],
        fields,
        body: "## Acceptance Criteria\n\n- Orient and get expose disjoint CAS hashes.\n".to_owned(),
        dry_run: false,
    })
}

fn create_blocked_task_request() -> Request {
    let mut fields = BTreeMap::new();
    fields.insert("kind".to_owned(), json!("docs"));
    fields.insert("status".to_owned(), json!("accepted"));
    fields.insert("priority".to_owned(), json!("medium"));
    fields.insert("rank".to_owned(), json!(2));
    fields.insert("blocked_by".to_owned(), json!(["task-1"]));
    fields.insert("touches".to_owned(), json!(["comp-patcher"]));
    Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".to_owned(),
        id: Some("task-2".to_owned()),
        title: "Document disjoint CAS patch flow".to_owned(),
        summary: Some("Blocked until task-1 lands.".to_owned()),
        tags: vec!["docs".to_owned()],
        fields,
        body: "## Goal\n\nDocument `--expect-body-hash` after task-1.\n".to_owned(),
        dry_run: false,
    })
}

fn shell_quote(raw: &str) -> String {
    if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':'))
    {
        return raw.to_owned();
    }
    let escaped = raw.replace('\'', "'\"'\"'");
    format!("'{escaped}'")
}

fn render_demo_outcome(outcome: &DemoOutcome, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => serde_json::to_string(outcome).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => fes2_model::yaml::to_string(outcome)
            .map(|s| s.trim_end().to_owned())
            .unwrap_or_else(|_| "---".to_owned()),
        OutputFormat::Ids => outcome.dir.clone(),
        OutputFormat::Text | OutputFormat::Agent => render_demo_text(outcome),
        OutputFormat::Markdown => render_demo_markdown(outcome),
    }
}

fn active_library_env_is_set() -> bool {
    std::env::var_os("FES2_LIBRARY").is_some_and(|v| !v.is_empty())
}

fn format_step_command(cmd: &str, clear_library_env: bool) -> String {
    if clear_library_env {
        format!("FES2_LIBRARY= {cmd}")
    } else {
        cmd.to_owned()
    }
}

fn render_demo_text(outcome: &DemoOutcome) -> String {
    let dir_safe = s_in(&outcome.dir);
    let quoted_safe = shell_quote(&dir_safe);
    let clear_lib = active_library_env_is_set();
    let mut lines = vec![
        format!(
            "Seeded FeS2 demo KB ({} entries) at: {dir_safe}",
            outcome.entries_created
        ),
        "Host config untouched (FES2_CONFIG and ~/.config/fes2 were not modified).".to_owned(),
    ];
    if clear_lib {
        lines.push(
            "Note: FES2_LIBRARY is set in your shell; commands below clear it so -C targets the demo KB."
                .to_owned(),
        );
    }
    lines.extend([
        String::new(),
        "What's inside:".to_owned(),
        "  - adr-0001      ADR whose ^bench1 claim was verified at 3.8ms p99 and then edited to 4.4ms p99 (stale)".to_owned(),
        "  - comp-patcher  Component implementing adr-0001".to_owned(),
        "  - task-1        Ready high-priority backlog item touching comp-patcher & tracking adr-0001".to_owned(),
        "  - task-2        Accepted backlog item blocked by task-1 (filtered out of `queue ready`)".to_owned(),
        String::new(),
        "Try the 6-step 30-second walkthrough (`edit` opens $EDITOR; set EDITOR=true to skip):".to_owned(),
    ]);
    for step in &outcome.commands {
        lines.push(format!("  {}. {}", step.step, step.title));
        lines.push(format!(
            "     {}",
            s_in(&format_step_command(&step.command, clear_lib))
        ));
    }
    lines.push(String::new());
    lines.push(format!("Cleanup when done: rm -rf {quoted_safe}"));
    lines.join("\n")
}

fn render_demo_markdown(outcome: &DemoOutcome) -> String {
    let dir_safe = s_in(&outcome.dir);
    let quoted_safe = shell_quote(&dir_safe);
    let clear_lib = active_library_env_is_set();
    let mut lines = vec![
        "## FeS2 Demo KB".to_owned(),
        String::new(),
        format!("- **Directory:** `{dir_safe}`"),
        format!(
            "- **Template:** `{}` ({} entries)",
            outcome.template, outcome.entries_created
        ),
        "- **Host Config:** untouched (`FES2_CONFIG` and `~/.config/fes2` were not modified)"
            .to_owned(),
    ];
    if clear_lib {
        lines.push(
            "- **Note:** `FES2_LIBRARY` is set in your shell; commands clear it with `FES2_LIBRARY= ` so `-C` targets the demo KB."
                .to_owned(),
        );
    }
    lines.extend([
        String::new(),
        "### Seeded Entries".to_owned(),
        String::new(),
        "- `adr-0001` — ADR whose `^bench1` claim was verified at `3.8ms p99` and edited to `4.4ms p99` (`stale`)".to_owned(),
        "- `comp-patcher` — Component implementing `adr-0001`".to_owned(),
        "- `task-1` — Ready high-priority backlog item touching `comp-patcher` & tracking `adr-0001`".to_owned(),
        "- `task-2` — Accepted backlog item blocked by `task-1`".to_owned(),
        String::new(),
        "### 30-Second Walkthrough".to_owned(),
        String::new(),
        "```bash".to_owned(),
    ]);
    for step in &outcome.commands {
        lines.push(format!("# {}. {}", step.step, step.title));
        lines.push(s_in(&format_step_command(&step.command, clear_lib)));
    }
    lines.extend([
        "```".to_owned(),
        String::new(),
        format!("Cleanup: `rm -rf {quoted_safe}`"),
    ]);
    lines.join("\n")
}
