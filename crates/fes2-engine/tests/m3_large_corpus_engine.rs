use chrono::{TimeZone, Utc};
use fes2_engine::{discover_library, discover_library_roots, Engine};
use fes2_index::SqliteIndex;
use fes2_model::{
    InitRequest, InitTemplate, MetaKind, MetaRecord, OrientRequest, Outcome, QueryRequest,
    QueueBoardRequest, QueuePulseRequest, QueueReadyRequest, Request,
};
use fes2_patch::{create_entry_markdown, encode_meta_jsonl_line, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    prev_cfg: Option<OsString>,
    prev_lib: Option<OsString>,
}

impl EnvGuard {
    fn set(cfg: Option<&Path>, lib: Option<&str>) -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_cfg = std::env::var_os("FES2_CONFIG");
        let prev_lib = std::env::var_os("FES2_LIBRARY");
        match cfg {
            Some(p) => std::env::set_var("FES2_CONFIG", p),
            None => std::env::remove_var("FES2_CONFIG"),
        }
        match lib {
            Some(v) => std::env::set_var("FES2_LIBRARY", v),
            None => std::env::remove_var("FES2_LIBRARY"),
        }
        Self {
            _lock: lock,
            prev_cfg,
            prev_lib,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev_cfg {
            Some(v) => std::env::set_var("FES2_CONFIG", v),
            None => std::env::remove_var("FES2_CONFIG"),
        }
        match &self.prev_lib {
            Some(v) => std::env::set_var("FES2_LIBRARY", v),
            None => std::env::remove_var("FES2_LIBRARY"),
        }
    }
}

fn init_kb(dir: &Path, cache: &Path, name: &str, template: InitTemplate) -> TestResult {
    Engine::new(dir)
        .with_cache_dir(cache)
        .execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.to_owned()),
            template,
        }))?;
    Ok(())
}

fn seed_orient_and_pulse_kb(kb_dir: &Path, cache_dir: &Path) -> TestResult {
    init_kb(kb_dir, cache_dir, "sw", InitTemplate::Software)?;
    let empty = BTreeMap::new();
    for i in 0..600usize {
        let content = create_entry_markdown(&NewEntrySpec {
            id: &format!("note-{i:04}"),
            title: &format!("Note {i:04}"),
            entry_type: "note",
            summary: None,
            tags: &[],
            fields: &empty,
            body: "Note content.",
        });
        std::fs::write(kb_dir.join(format!("note-{i:04}.md")), content)?;
    }
    for i in 0..10usize {
        let mut fields = BTreeMap::new();
        fields.insert("kind".into(), json!("task"));
        fields.insert(
            "status".into(),
            json!(if i < 2 { "proposed" } else { "accepted" }),
        );
        fields.insert("priority".into(), json!("high"));
        fields.insert("rank".into(), json!(i + 1));
        let content = create_entry_markdown(&NewEntrySpec {
            id: &format!("task-{i:02}"),
            title: &format!("Task {i:02}"),
            entry_type: "backlog_item",
            summary: None,
            tags: &[],
            fields: &fields,
            body: "Task details.",
        });
        std::fs::write(kb_dir.join(format!("task-{i:02}.md")), content)?;
    }

    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    for i in 0..5u32 {
        let ts = Utc
            .with_ymd_and_hms(2025, 6, 10 + i, 12, 0, 0)
            .single()
            .ok_or("invalid ts")?;
        let rec = MetaRecord {
            id: format!("m-pulse-{i}"),
            ts,
            author: "worker".into(),
            kind: MetaKind::WorkLog,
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
            note: format!("Progress step {i}"),
        };
        std::fs::write(
            meta_dir.join(format!("task-{i:02}.jsonl")),
            encode_meta_jsonl_line(&rec)?,
        )?;
    }
    let orphan_ts = Utc
        .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .single()
        .ok_or("invalid orphan ts")?;
    let orphan_rec = MetaRecord {
        id: "m-orphan".into(),
        ts: orphan_ts,
        author: "ghost".into(),
        kind: MetaKind::Comment,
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
        note: "Orphan meta".into(),
    };
    std::fs::write(
        meta_dir.join("missing-entry.jsonl"),
        encode_meta_jsonl_line(&orphan_rec)?,
    )?;
    Ok(())
}

#[test]
fn orient_and_queue_pulse_use_indexed_sql_without_rereading_meta_files_from_disk() -> TestResult {
    let _env = EnvGuard::set(None, None);
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sw");
    let cache_dir = tmp.path().join("cache");
    seed_orient_and_pulse_kb(&kb_dir, &cache_dir)?;

    let mut session = Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .open_session()?;

    // Remove .kb/meta on disk AFTER initial sync: pulse must still return indexed events from SQLite.
    std::fs::remove_dir_all(kb_dir.join(".kb").join("meta"))?;

    let t0 = Instant::now();
    let Outcome::Orient(orient) = session.execute(Request::Orient(OrientRequest::default()))?
    else {
        return Err("expected OrientOutcome".into());
    };
    let orient_ms = t0.elapsed().as_millis();
    assert_eq!(orient.kbs.len(), 1);
    assert_eq!(orient.kbs[0].total_entries, 610);
    assert_eq!(orient.kbs[0].type_counts.get("note").copied(), Some(600));
    assert_eq!(
        orient.kbs[0].type_counts.get("backlog_item").copied(),
        Some(10)
    );
    assert_eq!(
        orient.epistemic_counts.get("unverified").copied(),
        Some(610)
    );
    assert!(orient_ms < 250, "orient took {orient_ms}ms");

    let since = Utc
        .with_ymd_and_hms(2025, 6, 12, 0, 0, 0)
        .single()
        .ok_or("invalid since")?;
    let t1 = Instant::now();
    let Outcome::QueuePulse(pulse) = session.execute(Request::QueuePulse(QueuePulseRequest {
        kb: None,
        since: Some(since),
        limit: 2,
    }))?
    else {
        return Err("expected QueuePulseOutcome".into());
    };
    let pulse_ms = t1.elapsed().as_millis();
    assert_eq!(pulse.proposed.len(), 2);
    assert_eq!(pulse.recent_meta.len(), 2);
    assert_eq!(pulse.recent_meta[0].id, "task-04");
    assert_eq!(pulse.recent_meta[1].id, "task-03");
    assert!(pulse_ms < 250, "queue pulse took {pulse_ms}ms");
    Ok(())
}

#[test]
fn configured_default_library_is_not_hijacked_by_member_kb_pwd_and_relative_paths_anchor_to_config(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let cfg_dir = tmp.path().join("cfgroot");
    let kb_alpha = cfg_dir.join("kbs").join("alpha");
    let kb_beta = cfg_dir.join("kbs").join("beta");
    let kb_standalone = tmp.path().join("scratch").join("solo");
    let alpha_nested = kb_alpha.join("deep").join("sub");
    std::fs::create_dir_all(&alpha_nested)?;

    init_kb(&kb_alpha, &cache, "alpha", InitTemplate::Notes)?;
    init_kb(&kb_beta, &cache, "beta", InitTemplate::Notes)?;
    init_kb(&kb_standalone, &cache, "solo", InitTemplate::Notes)?;

    let cfg_path = cfg_dir.join("config.toml");
    std::fs::write(
        &cfg_path,
        "default_library = \"main\"\n\n[libraries.main]\nalpha = \"kbs/alpha\"\nbeta = \"kbs/beta\"\n\n[libraries.pinned]\nbeta = \"kbs/beta\"\n",
    )?;

    let _env = EnvGuard::set(Some(&cfg_path), None);

    let from_alpha = discover_library(&kb_alpha, Some(&cache))?;
    assert_eq!(from_alpha.library_name, "main");
    assert_eq!(from_alpha.kb_names(), vec!["alpha", "beta"]);

    let from_nested = discover_library(&alpha_nested, Some(&cache))?;
    assert_eq!(from_nested.library_name, "main");
    assert_eq!(from_nested.kb_names(), vec!["alpha", "beta"]);

    let from_solo = discover_library(&kb_standalone, Some(&cache))?;
    assert_eq!(from_solo.library_name, "local-solo");
    assert_eq!(from_solo.kb_names(), vec!["solo"]);

    drop(_env);
    let _env2 = EnvGuard::set(Some(&cfg_path), Some("pinned"));
    let pinned = discover_library(&kb_standalone, Some(&cache))?;
    assert_eq!(pinned.library_name, "pinned");
    assert_eq!(pinned.kb_names(), vec!["beta"]);
    Ok(())
}

#[test]
fn local_library_toml_anchors_relative_paths_to_toml_dir_and_roots_skip_kb_yaml_parsing(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let ws = tmp.path().join("ws");
    let kb_a = ws.join("kbs").join("kb_a");
    let kb_b = ws.join("kbs").join("kb_b");
    let nested_inside_a = kb_a.join("notes").join("2025").join("q1");
    let nested_sibling = ws.join("other").join("deep");
    std::fs::create_dir_all(&nested_inside_a)?;
    std::fs::create_dir_all(&nested_sibling)?;

    init_kb(&kb_a, &cache, "kb_a", InitTemplate::Notes)?;
    init_kb(&kb_b, &cache, "kb_b", InitTemplate::Notes)?;

    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ws-lib\"\n\n[kbs]\nkb_a = \"kbs/kb_a\"\nkb_b = \"kbs/kb_b\"\n",
    )?;

    let _env = EnvGuard::set(None, None);

    let ctx_from_a = discover_library(&nested_inside_a, Some(&cache))?;
    assert_eq!(ctx_from_a.library_name, "ws-lib");
    assert_eq!(ctx_from_a.kb_names(), vec!["kb_a", "kb_b"]);

    let ctx_from_other = discover_library(&nested_sibling, Some(&cache))?;
    assert_eq!(ctx_from_other.library_name, "ws-lib");
    assert_eq!(ctx_from_other.kb_names(), vec!["kb_a", "kb_b"]);

    std::fs::write(kb_b.join("kb.yaml"), ":::not valid yaml[[[")?;
    let roots = discover_library_roots(&nested_sibling)?;
    let mut expected = vec![std::fs::canonicalize(&kb_a)?, std::fs::canonicalize(&kb_b)?];
    expected.sort();
    assert_eq!(roots, expected);
    Ok(())
}

fn seed_readonly_engine_kb(kb_dir: &Path, cache_dir: &Path) -> TestResult {
    init_kb(kb_dir, cache_dir, "sw_ro", InitTemplate::Software)?;
    let empty = BTreeMap::new();
    for i in 0..20usize {
        let tag = if i % 2 == 0 {
            vec!["alpha".to_owned()]
        } else {
            vec!["beta".to_owned()]
        };
        let content = create_entry_markdown(&NewEntrySpec {
            id: &format!("note-{i:02}"),
            title: &format!("Note {i:02}"),
            entry_type: "note",
            summary: None,
            tags: &tag,
            fields: &empty,
            body: "Quartz crystalline lattice observation.",
        });
        std::fs::write(kb_dir.join(format!("note-{i:02}.md")), content)?;
    }
    let mut task_fields = BTreeMap::new();
    task_fields.insert("kind".into(), json!("task"));
    task_fields.insert("status".into(), json!("accepted"));
    task_fields.insert("priority".into(), json!("high"));
    std::fs::write(
        kb_dir.join("task-01.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "task-01",
            title: "Task 01",
            entry_type: "backlog_item",
            summary: None,
            tags: &["alpha".to_owned()],
            fields: &task_fields,
            body: "Actionable backlog task.",
        }),
    )?;
    Ok(())
}

#[test]
fn engine_repeated_reads_acquire_zero_write_locks_on_already_synced_kb() -> TestResult {
    let _env = EnvGuard::set(None, None);
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sw_ro");
    let cache_dir = tmp.path().join("cache");
    seed_readonly_engine_kb(&kb_dir, &cache_dir)?;

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    // Initial sync populates the cache DB on disk.
    let Outcome::Sync(sync_out) = engine.execute(Request::Sync {
        kb: None,
        embed: false,
    })?
    else {
        return Err("expected SyncOutcome".into());
    };
    assert_eq!(sync_out.files_indexed, 21);

    // Hold an exclusive BEGIN IMMEDIATE writer lock on the SQLite cache DB.
    // If any read operation attempts a write transaction, it would stall or fail on lock.
    let ctx = discover_library(&kb_dir, Some(&cache_dir))?;
    let holder = SqliteIndex::open(&ctx.cache_db_path)?;
    holder.connection().execute_batch(
        "BEGIN IMMEDIATE;
         INSERT OR REPLACE INTO idx_lease (kb_root_key, kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
         VALUES ('lock-root', 'sw_ro', 'task-01', 'holder', NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z');",
    )?;

    let t0 = Instant::now();
    // 1. List (non-text query)
    let Outcome::Query(list_q) = engine.execute(Request::Query(QueryRequest {
        limit: 10,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected QueryOutcome for list".into());
    };
    assert_eq!(list_q.total, 21);

    // 2. Facets
    let Outcome::Query(facet_q) = engine.execute(Request::Query(QueryRequest {
        group_by: Some("tags".into()),
        limit: 10,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected QueryOutcome for facets".into());
    };
    assert_eq!(facet_q.facets.get("tags").map(Vec::len), Some(2));

    // 3. Search (lexical FTS5)
    let Outcome::Query(search_q) = engine.execute(Request::Query(QueryRequest {
        text: Some("quartz lattice".into()),
        limit: 10,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected QueryOutcome for search".into());
    };
    assert_eq!(search_q.total, 20);

    // 4. Orient
    let Outcome::Orient(orient_out) = engine.execute(Request::Orient(OrientRequest::default()))?
    else {
        return Err("expected OrientOutcome".into());
    };
    assert_eq!(orient_out.kbs[0].total_entries, 21);

    // 5. Queue board, ready, and pulse
    let Outcome::QueueBoard(board) =
        engine.execute(Request::QueueBoard(QueueBoardRequest::default()))?
    else {
        return Err("expected QueueBoardOutcome".into());
    };
    assert_eq!(board.ready_count, 1);

    let Outcome::QueueReady(ready) = engine.execute(Request::QueueReady(QueueReadyRequest {
        limit: 10,
        ..QueueReadyRequest::default()
    }))?
    else {
        return Err("expected QueueReadyOutcome".into());
    };
    assert_eq!(ready.total_ready, 1);

    let Outcome::QueuePulse(pulse) = engine.execute(Request::QueuePulse(QueuePulseRequest {
        kb: None,
        since: None,
        limit: 10,
    }))?
    else {
        return Err("expected QueuePulseOutcome".into());
    };
    assert!(pulse.proposed.is_empty());

    // 6. Health
    let Outcome::Health(health) = engine.execute(Request::Health)? else {
        return Err("expected HealthOutcome".into());
    };
    assert_eq!(health.kbs.len(), 1);
    assert!(
        t0.elapsed().as_millis() < 2000,
        "reads under active writer lock should complete without blocking"
    );

    holder.connection().execute_batch("ROLLBACK;")?;
    Ok(())
}
