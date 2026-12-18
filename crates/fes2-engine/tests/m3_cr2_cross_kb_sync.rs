use chrono::Utc;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, GetRequest, InitRequest, InitTemplate, MetaKind, MetaRecord,
    Outcome, Principal, QueryRequest, QueueCheckReadyRequest, QueueReadyRequest, Request,
};
use fes2_patch::encode_meta_jsonl_line;
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn seed_cross_kb_workspace(root: &Path, cache: &Path) -> TestResult {
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    for (name, dir) in [("alpha", &alpha), ("beta", &beta)] {
        Engine::new(dir)
            .with_cache_dir(cache)
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.to_owned()),
                template: InitTemplate::Software,
            }))?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"cr2-cross\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )?;

    let engine = Engine::new(root).with_cache_dir(cache);
    // Premise in beta
    engine.execute(Request::Create(CreateRequest {
        kb: Some("beta".into()),
        entry_type: "component".into(),
        id: Some("b-1".into()),
        title: "Beta Premise".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("module")),
            ("repo_path".into(), json!("src/beta.rs")),
        ]),
        body: "Primary measurement.".into(),
        dry_run: false,
    }))?;
    // Entry in alpha depending on beta:b-1
    engine.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "component".into(),
        id: Some("a-1".into()),
        title: "Alpha Derived".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("module")),
            ("repo_path".into(), json!("src/alpha.rs")),
            ("depends_on".into(), json!(["beta:b-1"])),
        ]),
        body: "Depends on [[beta:b-1]].".into(),
        dry_run: false,
    }))?;
    // Blocker task in beta (in_progress)
    engine.execute(Request::Create(CreateRequest {
        kb: Some("beta".into()),
        entry_type: "backlog_item".into(),
        id: Some("b-task".into()),
        title: "Beta Blocker".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("in_progress")),
            ("priority".into(), json!("high")),
        ]),
        body: "Still underway.".into(),
        dry_run: false,
    }))?;
    // Task in alpha blocked_by beta:b-task
    engine.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "backlog_item".into(),
        id: Some("t-1".into()),
        title: "Alpha Downstream Task".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
            ("priority".into(), json!("high")),
            ("blocked_by".into(), json!(["beta:b-task"])),
        ]),
        body: "Blocked by [[beta:b-task]].".into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn find_entry_file(kb_dir: &Path, id: &str) -> Result<std::path::PathBuf, Box<dyn Error>> {
    for subdir in ["backlog", "notes", "."] {
        let candidate = kb_dir.join(subdir).join(format!("{id}.md"));
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(format!("entry file for '{id}' not found under {}", kb_dir.display()).into())
}

fn apply_external_beta_edits(root: &Path) -> TestResult {
    // 1) Add an open Challenge to beta:b-1 so beta:b-1 becomes Contested -> alpha:a-1 Compromised.
    let beta_meta_dir = root.join("beta/.kb/meta");
    std::fs::create_dir_all(&beta_meta_dir)?;
    let challenge = MetaRecord {
        id: "m-chal-1".into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Challenge,
        target: "entry".into(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "External challenge on premise.".into(),
    };
    std::fs::write(
        beta_meta_dir.join("b-1.jsonl"),
        encode_meta_jsonl_line(&challenge)?,
    )?;

    // 2) Mark beta:b-task status: done on disk -> alpha:t-1 becomes ready.
    let b_task_path = find_entry_file(&root.join("beta"), "b-task")?;
    let raw_task = std::fs::read_to_string(&b_task_path)?;
    assert!(raw_task.contains("status: in_progress"));
    std::fs::write(
        &b_task_path,
        raw_task.replace("status: in_progress", "status: done"),
    )?;
    Ok(())
}

#[test]
fn cross_kb_sibling_edits_refresh_get_query_and_check_ready_with_zero_write_tx_when_unchanged(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    seed_cross_kb_workspace(tmp.path(), &cache)?;

    let engine = Engine::new(tmp.path()).with_cache_dir(&cache);
    let mut session = engine.open_session()?;
    let principal = Principal::local_default();

    let get_a1 = Request::Get(GetRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        max_body_lines: None,
        include_fields: true,
        from_index: false,
        with_meta_fields: false,
        outline: false,
        ..Default::default()
    });
    let check_t1 = Request::QueueCheckReady(QueueCheckReadyRequest {
        kb: Some("alpha".into()),
        id: "t-1".into(),
    });
    let query_alpha = Request::Query(QueryRequest {
        kbs: vec!["alpha".into()],
        ..QueryRequest::default()
    });

    session.sync_for_request(&principal, &get_a1)?;
    let Outcome::Entry(e0) = session.execute(get_a1.clone())? else {
        return Err("expected Entry outcome".into());
    };
    assert_ne!(e0.epistemic.state, EpistemicState::Compromised);
    assert!(e0.epistemic.compromised_premises.is_empty());

    let Outcome::QueueCheckReady(c0) = session.execute(check_t1.clone())? else {
        return Err("expected QueueCheckReady outcome".into());
    };
    assert!(!c0.ready);

    // Unchanged KBs must take 0 write transactions across repeated cross-KB sync_for_request calls.
    let tx_before = session.write_tx_count();
    session.sync_for_request(&principal, &get_a1)?;
    session.sync_for_request(&principal, &check_t1)?;
    session.sync_for_request(&principal, &query_alpha)?;
    assert_eq!(
        session.write_tx_count(),
        tx_before,
        "unchanged KBs must acquire zero write transactions"
    );

    // External sibling edits on disk inside `beta` ONLY (alpha is untouched):
    apply_external_beta_edits(tmp.path())?;

    // Stateless Engine::execute with KB-scoped requests must observe fresh beta edits immediately!
    let Outcome::Entry(e_fresh) = engine.execute(get_a1.clone())? else {
        return Err("expected Entry outcome".into());
    };
    assert_eq!(e_fresh.epistemic.state, EpistemicState::Compromised);
    assert!(
        e_fresh
            .epistemic
            .compromised_premises
            .iter()
            .any(|p| p.kb == "beta" && p.id == "b-1"),
        "expected beta:b-1 in compromised_premises: {:?}",
        e_fresh.epistemic.compromised_premises
    );

    let Outcome::QueueCheckReady(c_fresh) = engine.execute(check_t1.clone())? else {
        return Err("expected QueueCheckReady outcome".into());
    };
    assert!(
        c_fresh.ready,
        "alpha:t-1 should now be ready after beta:b-task became done: {c_fresh:?}"
    );

    let Outcome::QueueReady(ready_alpha) =
        engine.execute(Request::QueueReady(QueueReadyRequest {
            kb: Some("alpha".into()),
            limit: 10,
            ..QueueReadyRequest::default()
        }))?
    else {
        return Err("expected QueueReady outcome".into());
    };
    assert!(ready_alpha.items.iter().any(|it| it.id == "t-1"));

    let Outcome::Query(q_fresh) = engine.execute(query_alpha)? else {
        return Err("expected Query outcome".into());
    };
    let hit_a1 = q_fresh
        .hits
        .iter()
        .find(|h| h.id == "a-1")
        .ok_or("missing a-1 hit")?;
    assert_eq!(hit_a1.epistemic_state, EpistemicState::Compromised);

    // Warm EngineSession also stays fresh and returns to 0 write transactions once synced.
    session.sync_for_request(&principal, &get_a1)?;
    let Outcome::Entry(sess_e) = session.execute(get_a1.clone())? else {
        return Err("expected Entry outcome".into());
    };
    assert_eq!(sess_e.epistemic.state, EpistemicState::Compromised);

    let tx_after_sync = session.write_tx_count();
    session.sync_for_request(&principal, &get_a1)?;
    session.sync_for_request(&principal, &check_t1)?;
    assert_eq!(
        session.write_tx_count(),
        tx_after_sync,
        "subsequent reads after sync must acquire zero write transactions"
    );
    Ok(())
}
