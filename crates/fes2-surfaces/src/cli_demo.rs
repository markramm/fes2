//! 15-second self-contained `fes demo` walkthrough seeder.

use crate::cli_args::OutputFormat;
use crate::cli_convert::resolve_actor;
use crate::render::render_error;
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, FesError, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    PatchOp, PatchRequest, Principal, Request,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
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

/// Seeds a self-contained demo KB and prints a 3-command guided walkthrough.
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
    let kb_dir = resolve_or_create_demo_dir(dir, cwd)?;
    let canon_dir = seed_demo_kb(&kb_dir)?;
    let dir_str = canon_dir.to_string_lossy().into_owned();
    let quoted = shell_quote(&dir_str);

    let commands = vec![
        DemoStep {
            step: 1,
            title: "Inspect dependency-filtered ready work (task-2 is blocked by task-1)",
            command: format!("fes -C {quoted} queue ready"),
            argv: vec![
                "fes".to_owned(),
                "-C".to_owned(),
                dir_str.clone(),
                "queue".to_owned(),
                "ready".to_owned(),
            ],
        },
        DemoStep {
            step: 2,
            title: "Atomically claim WAL lease and load budgeted dev context",
            command: format!("fes -C {quoted} orient dev task-1 --claim demo-agent --budget 400"),
            argv: vec![
                "fes".to_owned(),
                "-C".to_owned(),
                dir_str.clone(),
                "orient".to_owned(),
                "dev".to_owned(),
                "task-1".to_owned(),
                "--claim".to_owned(),
                "demo-agent".to_owned(),
                "--budget".to_owned(),
                "400".to_owned(),
            ],
        },
        DemoStep {
            step: 3,
            title: "Inspect prior-vs-current stale verification diff after an edit",
            command: format!("fes -C {quoted} meta stale-diff adr-0001"),
            argv: vec![
                "fes".to_owned(),
                "-C".to_owned(),
                dir_str.clone(),
                "meta".to_owned(),
                "stale-diff".to_owned(),
                "adr-0001".to_owned(),
            ],
        },
    ];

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

fn resolve_or_create_demo_dir(dir: Option<&Path>, cwd: &Path) -> Result<PathBuf, FesError> {
    if let Some(explicit) = dir {
        let resolved = if explicit.is_absolute() {
            explicit.to_path_buf()
        } else {
            cwd.join(explicit)
        };
        return Ok(resolved);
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
            Ok(()) => return Ok(candidate),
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
    let mut session = engine.open_session()?;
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
        && raw.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':' | b'~')
        })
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
        OutputFormat::Yaml => serde_yaml::to_string(outcome).unwrap_or_else(|_| "---\n".to_owned()),
        OutputFormat::Ids => outcome.dir.clone(),
        OutputFormat::Text | OutputFormat::Markdown => render_demo_text(outcome),
    }
}

fn render_demo_text(outcome: &DemoOutcome) -> String {
    let dir_safe = s_in(&outcome.dir);
    let quoted_safe = shell_quote(&dir_safe);
    let mut lines = vec![
        format!("Seeded FeS2 demo KB ({} entries) at: {dir_safe}", outcome.entries_created),
        "Host config untouched (FES2_CONFIG and ~/.config/fes2 were not modified).".to_owned(),
        String::new(),
        "What's inside:".to_owned(),
        "  - adr-0001      ADR whose ^bench1 claim was verified at 3.8ms p99 and then edited to 4.4ms p99 (stale)".to_owned(),
        "  - comp-patcher  Component implementing adr-0001".to_owned(),
        "  - task-1        Ready high-priority backlog item touching comp-patcher & tracking adr-0001".to_owned(),
        "  - task-2        Accepted backlog item blocked by task-1 (filtered out of `queue ready`)".to_owned(),
        String::new(),
        "Try the 3-command 15-second walkthrough:".to_owned(),
    ];
    for step in &outcome.commands {
        lines.push(format!("  {}. {}", step.step, step.title));
        lines.push(format!("     {}", s_in(&step.command)));
    }
    lines.push(String::new());
    lines.push(format!("Cleanup when done: rm -rf {quoted_safe}"));
    lines.join("\n")
}
