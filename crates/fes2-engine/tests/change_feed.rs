//! The change feed: every change FeS2 makes or finds is logged once, under the right name, and a
//! cursor resumes after the last record a caller saw.

use fes2_engine::{Authorizer, Engine};
use fes2_model::Capability;
use fes2_model::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactLayerKind, ChangesOutcome,
    ChangesRequest, CreateRequest, DeleteRequest, GitChangesOutcome, InitRequest, InitTemplate,
    MetaAppendRequest, MetaInlineRequest, MetaKind, Outcome, Principal, Request,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn setup() -> Result<(TempDir, PathBuf, Engine), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let eng = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("notes".into()),
        template: InitTemplate::Notes,
    }))?;
    // The first sync indexes the KB; a KB seen for the first time has no history to report.
    changes(&eng, None)?;
    Ok((tmp, kb, eng))
}

fn create_as(eng: &Engine, actor: &str, id: &str) -> TestResult {
    eng.execute_as(
        &Principal::local(actor),
        Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Body.".into(),
            dry_run: false,
        }),
    )?;
    Ok(())
}

fn write_by_hand(kb: &Path, id: &str) -> TestResult {
    std::fs::write(
        kb.join(format!("{id}.md")),
        format!("---\nid: {id}\ntitle: {id}\ntype: note\n---\nTyped by hand.\n"),
    )?;
    Ok(())
}

fn changes(
    eng: &Engine,
    since: Option<&str>,
) -> Result<ChangesOutcome, Box<dyn std::error::Error>> {
    let Outcome::Changes(c) = eng.execute(Request::Changes(ChangesRequest {
        since: since.map(str::to_owned),
        ..ChangesRequest::default()
    }))?
    else {
        return Err("expected a changes outcome".into());
    };
    Ok(c)
}

/// `(op, id, actor)` for each record.
fn records(c: &ChangesOutcome) -> Vec<(String, String, String)> {
    c.changes
        .iter()
        .map(|r| {
            (
                r.op.clone(),
                r.id.clone().unwrap_or_default(),
                r.actor.clone(),
            )
        })
        .collect()
}

fn rec(op: &str, id: &str, actor: &str) -> (String, String, String) {
    (op.into(), id.into(), actor.into())
}

#[test]
fn a_write_is_logged_once_under_the_writers_name() -> TestResult {
    let (_tmp, _kb, eng) = setup()?;
    create_as(&eng, "ochre", "from-app")?;
    let c = changes(&eng, None)?;
    assert_eq!(records(&c), vec![rec("entry.created", "from-app", "ochre")]);
    assert_eq!(c.changes[0].path.as_deref(), Some("notes/from-app.md"));
    assert_eq!(c.entries.len(), 1);
    Ok(())
}

#[test]
fn edits_made_outside_fes2_are_logged_as_external() -> TestResult {
    let (_tmp, kb, eng) = setup()?;
    write_by_hand(&kb, "by-hand")?;
    let first = changes(&eng, None)?;
    assert_eq!(
        records(&first),
        vec![rec("fs.changed", "by-hand", "external")]
    );

    std::fs::remove_file(kb.join("by-hand.md"))?;
    let second = changes(&eng, Some(&first.next))?;
    assert_eq!(
        records(&second),
        vec![rec("fs.removed", "by-hand", "external")]
    );
    Ok(())
}

#[test]
fn a_write_that_syncs_an_outside_edit_logs_both_under_their_own_names() -> TestResult {
    let (_tmp, kb, eng) = setup()?;
    write_by_hand(&kb, "by-hand")?;
    // The write syncs the KB before and after it writes; both see the hand edit.
    create_as(&eng, "ochre", "from-app")?;
    let mut got = records(&changes(&eng, None)?);
    got.sort();
    assert_eq!(
        got,
        vec![
            rec("entry.created", "from-app", "ochre"),
            rec("fs.changed", "by-hand", "external"),
        ]
    );
    Ok(())
}

#[test]
fn a_cursor_resumes_after_the_last_record_and_a_foreign_one_asks_for_a_resync() -> TestResult {
    let (_tmp, _kb, eng) = setup()?;
    create_as(&eng, "a", "one")?;
    let first = changes(&eng, None)?;
    assert!(!first.resync_required);
    create_as(&eng, "a", "two")?;
    eng.execute(Request::Delete(DeleteRequest {
        kb: None,
        id: "one".into(),
        force: true,
        ..DeleteRequest::default()
    }))?;
    let next = changes(&eng, Some(&first.next))?;
    assert_eq!(
        next.changes
            .iter()
            .map(|r| r.op.as_str())
            .collect::<Vec<_>>(),
        vec!["entry.created", "entry.deleted"]
    );
    let nothing_new = changes(&eng, Some(&next.next))?;
    assert!(nothing_new.changes.is_empty());
    assert_eq!(nothing_new.next, next.next);

    let foreign = changes(&eng, Some("000000000000:1"))?;
    assert!(foreign.resync_required);
    assert_eq!(
        foreign.changes.len(),
        3,
        "a resync starts from the whole log"
    );
    Ok(())
}

#[test]
fn a_changed_kb_yaml_is_logged_as_a_reindex() -> TestResult {
    let (_tmp, kb, eng) = setup()?;
    let yaml = std::fs::read_to_string(kb.join("kb.yaml"))?;
    std::fs::write(kb.join("kb.yaml"), format!("{yaml}\n# edited\n"))?;
    let c = changes(&eng, None)?;
    assert_eq!(records(&c), vec![rec("fs.reindexed", "", "external")]);
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .status()?
        .success();
    if ok {
        Ok(())
    } else {
        Err(format!("git {args:?} failed").into())
    }
}

#[test]
fn git_mode_reports_committed_changes_between_two_commits() -> TestResult {
    let (_tmp, kb, eng) = setup()?;
    git(&kb, &["init", "-q"])?;
    write_by_hand(&kb, "old")?;
    git(&kb, &["add", "-A"])?;
    git(&kb, &["commit", "-qm", "first"])?;
    git(&kb, &["mv", "old.md", "renamed.md"])?;
    write_by_hand(&kb, "new")?;
    git(&kb, &["add", "-A"])?;
    git(&kb, &["commit", "-qm", "second"])?;
    write_by_hand(&kb, "uncommitted")?;

    let Outcome::GitChanges(GitChangesOutcome { commits, files, .. }) =
        eng.execute(Request::Changes(ChangesRequest {
            git: Some("HEAD~1".into()),
            ..ChangesRequest::default()
        }))?
    else {
        return Err("expected git changes".into());
    };
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].subject, "second");
    let mut got: Vec<(String, String, Option<String>)> = files
        .iter()
        .map(|f| (f.status.clone(), f.path.clone(), f.from_path.clone()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            ("added".into(), "new.md".into(), None),
            ("renamed".into(), "renamed.md".into(), Some("old.md".into())),
        ],
        "uncommitted work is not in git's answer"
    );
    let renamed = files
        .iter()
        .find(|f| f.path == "renamed.md")
        .ok_or("renamed")?;
    assert_eq!(renamed.id.as_deref(), Some("old"));
    Ok(())
}

struct ReadsNothing;

impl Authorizer for ReadsNothing {
    fn permits(&self, _principal: &Principal, _kb: &str, _cap: Capability) -> bool {
        false
    }
}

#[test]
fn a_caller_who_can_read_no_kb_sees_no_changes() -> TestResult {
    let (tmp, kb, eng) = setup()?;
    create_as(&eng, "a", "secret-one")?;
    let blind = Engine::new(&kb)
        .with_cache_dir(tmp.path().join("cache"))
        .with_authorizer(Arc::new(ReadsNothing));
    let seen = match blind.execute(Request::Changes(ChangesRequest::default())) {
        Ok(Outcome::Changes(c)) => c.changes,
        Ok(_) | Err(_) => Vec::new(),
    };
    assert!(seen.is_empty(), "leaked: {seen:?}");
    Ok(())
}

#[test]
fn a_sync_in_another_process_does_not_claim_a_write_as_external() -> TestResult {
    let (tmp, kb, eng) = setup()?;
    let other = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let syncer = {
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = other.execute(Request::Sync {
                    kb: None,
                    embed: false,
                });
            }
        })
    };
    for i in 0..60 {
        create_as(&eng, "writer", &format!("w-{i}"))?;
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    syncer.join().map_err(|_| "syncer panicked")?;
    let c = changes(&eng, None)?;
    let external: Vec<_> = c.changes.iter().filter(|r| r.actor == "external").collect();
    assert!(
        external.is_empty(),
        "own writes logged as external: {external:?}"
    );
    assert_eq!(c.changes.len(), 60);
    Ok(())
}

#[test]
fn heartbeats_and_writes_that_change_nothing_are_not_logged() -> TestResult {
    let (_tmp, _kb, eng) = setup()?;
    create_as(&eng, "a", "same")?;
    let first = changes(&eng, None)?;
    eng.execute(Request::Patch(fes2_model::PatchRequest {
        kb: None,
        id: "same".into(),
        ops: vec![fes2_model::PatchOp::Set {
            field: "title".into(),
            value: serde_json::json!("same"),
        }],
        ..fes2_model::PatchRequest::default()
    }))?;
    let after = changes(&eng, Some(&first.next))?;
    assert!(after.changes.is_empty(), "{:?}", after.changes);
    Ok(())
}

#[test]
fn meta_inline_logs_rewritten_entries_under_caller_not_external() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join(".kb/meta"))?;
    std::fs::write(
        kb.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: notes\ntypes:\n  note:\n    meta_fields:\n      - review_note\n",
    )?;
    std::fs::write(
        kb.join("n1.md"),
        "---\nid: n1\ntitle: Note 1\ntype: note\n---\nBody.\n",
    )?;
    std::fs::write(
        kb.join(".kb/meta/n1.jsonl"),
        "{\"id\":\"r-1\",\"ts\":\"2026-02-01T00:00:00Z\",\"author\":\"checker\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"data\":{\"source_key\":\"review_note\",\"shape\":\"value\",\"value\":\"checked\"}}\n",
    )?;

    let eng = Engine::new(&kb).with_cache_dir(&cache);
    let baseline = changes(&eng, None)?;
    eng.execute_as(
        &Principal::local("inliner"),
        Request::MetaInline(MetaInlineRequest {
            kb: Some("notes".into()),
            id: Some("n1".into()),
            dry_run: false,
        }),
    )?;

    let after = changes(&eng, Some(&baseline.next))?;
    assert!(
        after.changes.iter().any(|r| r.op == "entry.patched"
            && r.id.as_deref() == Some("n1")
            && r.actor == "inliner"),
        "meta_inline must log entry.patched under caller: {:?}",
        after.changes
    );
    assert!(
        !after.changes.iter().any(|r| r.actor == "external"),
        "meta_inline must not log external rows: {:?}",
        after.changes
    );
    Ok(())
}

fn attach_ocr_layer(
    eng: &Engine,
    actor: &str,
    source_hash: &str,
    file: PathBuf,
    processor: &str,
    supersedes: Option<String>,
) -> Result<String, Box<dyn std::error::Error>> {
    let Outcome::ArtifactAttach(out) = eng.execute_as(
        &Principal::local(actor),
        Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: Some("notes".into()),
            source_hash: source_hash.to_owned(),
            layer_kind: ArtifactLayerKind::OcrText,
            file: Some(file),
            content: None,
            archive_root: None,
            layer_hash: None,
            processor: Some(processor.to_owned()),
            verbatim_text_layer: Some(false),
            supersedes_layer_hash: supersedes,
            source_ref: None,
            capture_id: None,
            data: BTreeMap::new(),
        }),
    )?
    else {
        return Err("expected ArtifactAttachLayer".into());
    };
    Ok(out.layer_hash.ok_or("missing layer_hash")?)
}

#[test]
fn artifact_attach_layer_recheck_logs_affected_entries_under_caller() -> TestResult {
    let (tmp, _kb, eng) = setup()?;
    let src_file = tmp.path().join("filing.txt");
    std::fs::write(&src_file, "Original filing text.\n")?;
    let Outcome::ArtifactAttach(attached) = eng.execute_as(
        &Principal::local("ingestor"),
        Request::ArtifactAttach(ArtifactAttachRequest {
            kb: Some("notes".into()),
            file: Some(src_file),
            source_ref: Some("https://example.org/filing".into()),
            ..ArtifactAttachRequest::default()
        }),
    )?
    else {
        return Err("expected ArtifactAttach".into());
    };
    let layer1_file = tmp.path().join("ocr-v1.txt");
    std::fs::write(&layer1_file, "OCR v1\n")?;
    let layer1_hash = attach_ocr_layer(
        &eng,
        "ingestor",
        &attached.source_hash,
        layer1_file,
        "ocr-v1",
        None,
    )?;
    create_as(&eng, "writer", "cited")?;
    let mut data = BTreeMap::new();
    data.insert("source_tier".into(), serde_json::json!("1A"));
    data.insert(
        "source_hash".into(),
        serde_json::json!(attached.source_hash),
    );
    data.insert("layer_hash".into(), serde_json::json!(layer1_hash));
    eng.execute_as(
        &Principal::local("verifier"),
        Request::MetaAppend(MetaAppendRequest {
            kb: Some("notes".into()),
            id: "cited".into(),
            kind: MetaKind::Verification,
            author: "verifier".into(),
            target: "entry".into(),
            quote: None,
            note: "verified against ocr v1".into(),
            source_ref: Some("https://example.org/filing".into()),
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data,
        }),
    )?;

    let baseline = changes(&eng, None)?;
    // Supersede layer1 with layer2 -> re-checks `cited` during sync inside the attach request.
    let layer2_file = tmp.path().join("ocr-v2.txt");
    std::fs::write(&layer2_file, "OCR v2\n")?;
    attach_ocr_layer(
        &eng,
        "re-ocr",
        &attached.source_hash,
        layer2_file,
        "ocr-v2",
        Some(layer1_hash),
    )?;

    let after = changes(&eng, Some(&baseline.next))?;
    assert!(
        after
            .changes
            .iter()
            .any(|r| r.id.as_deref() == Some("cited") && r.actor == "re-ocr"),
        "affected entry must be logged under artifact caller: {:?}",
        after.changes
    );
    assert!(
        !after.changes.iter().any(|r| r.actor == "external"),
        "artifact attach re-check must not log external rows: {:?}",
        after.changes
    );
    Ok(())
}

#[test]
fn git_changes_preserves_trailing_spaces_in_file_paths() -> TestResult {
    let (tmp, kb, eng) = setup()?;
    let git = |args: &[&str]| -> TestResult {
        let out = Command::new("git").current_dir(&kb).args(args).output()?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
        }
        Ok(())
    };
    git(&["init"])?;
    git(&["config", "user.name", "Tester"])?;
    git(&["config", "user.email", "t@example.org"])?;
    git(&["add", "kb.yaml"])?;
    git(&["commit", "-m", "init"])?;

    std::fs::write(
        kb.join("trailing .md"),
        "---\nid: trailing-space\ntitle: Trailing\ntype: note\n---\nBody.\n",
    )?;
    #[cfg(unix)]
    std::fs::write(kb.join("ends-space "), "raw\n")?;
    git(&["add", "."])?;
    git(&["commit", "-m", "add trailing space files"])?;
    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })?;

    let Outcome::GitChanges(git_out) = eng.execute(Request::Changes(ChangesRequest {
        git: Some("HEAD~1..HEAD".into()),
        ..ChangesRequest::default()
    }))?
    else {
        return Err("expected GitChanges".into());
    };
    assert!(
        git_out
            .files
            .iter()
            .any(|f| f.path == "trailing .md" && f.id.as_deref() == Some("trailing-space")),
        "expected 'trailing .md': {:?}",
        git_out.files
    );
    #[cfg(unix)]
    assert!(
        git_out.files.iter().any(|f| f.path == "ends-space "),
        "trailing space in path must not be trimmed: {:?}",
        git_out.files
    );
    let _ = tmp;
    Ok(())
}
