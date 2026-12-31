use fes2_index::{KbDiskSource, LeaseKey, QueryPlanner, SqliteIndex, SqliteReadPool};
use fes2_model::{KbSchema, QueryRequest, ReadScope};
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;
use tempfile::TempDir;

const TEST_KB_YAML: &str = r#"
version: 2
name: demo
entry_types:
  note:
    description: General note
    fields:
      status:
        type: enum
        values: [open, done]
"#;

fn seed_kb_dir(dir: &Path) -> Result<KbSchema, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir.join("notes"))?;
    std::fs::write(dir.join("kb.yaml"), TEST_KB_YAML)?;
    for i in 1..=12 {
        std::fs::write(
            dir.join(format!("notes/n-{i}.md")),
            format!(
                "---\nid: n-{i}\ntitle: Concurrent WAL Note {i}\ntype: note\nstatus: open\n---\nBody content for note {i} with searchable token walpool.\n"
            ),
        )?;
    }
    Ok(KbSchema::parse_yaml(TEST_KB_YAML)?)
}

#[test]
fn read_pool_enforces_query_only_and_bounded_idle_reuse() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("demo");
    let schema = seed_kb_dir(&kb_dir).unwrap();
    let db_path = tmp.path().join("cache").join("pool-test.db");

    let mut writer = SqliteIndex::open(&db_path).unwrap();
    let src = KbDiskSource {
        kb_name: "demo",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: TEST_KB_YAML,
    };
    let stats = writer.sync_kb(&src).unwrap();
    assert_eq!(stats.files_indexed, 12);

    let pool = Arc::new(SqliteReadPool::with_max_idle(&db_path, 3).unwrap());
    assert_eq!(pool.idle_count(), 1);

    pool.with_reader(|idx| {
        let query_only: i64 = idx
            .connection()
            .query_row("PRAGMA query_only", [], |r| r.get(0))
            .unwrap();
        let busy_timeout: i64 = idx
            .connection()
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            query_only, 1,
            "read pool connections must set query_only=ON"
        );
        assert_eq!(
            busy_timeout, 5000,
            "read pool connections must set busy_timeout=5000"
        );
        let write_err = idx
            .connection()
            .execute("DELETE FROM idx_entry", [])
            .expect_err("read-only connection must reject SQL writes");
        assert!(
            write_err.to_string().to_ascii_lowercase().contains("read"),
            "expected readonly error, got: {write_err}"
        );
        Ok(())
    })
    .unwrap();

    // Check out 6 concurrent readers across threads; idle pool must stay bounded at max_idle=3.
    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();
    for _ in 0..6 {
        let pool_c = Arc::clone(&pool);
        let bar_c = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let guard = pool_c.acquire().unwrap();
            bar_c.wait();
            let scope = ReadScope::from_kbs(["demo".to_owned()]);
            let count = guard
                .as_index()
                .unwrap()
                .total_entries_in_scope(&scope)
                .unwrap();
            assert_eq!(count, 12);
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(pool.idle_count(), 3);
}

#[test]
fn concurrent_wal_readers_succeed_while_writer_holds_immediate_tx() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("demo");
    let schema = seed_kb_dir(&kb_dir).unwrap();
    let db_path = tmp.path().join("cache").join("wal-concurrency.db");

    let mut writer = SqliteIndex::open(&db_path).unwrap();
    let src = KbDiskSource {
        kb_name: "demo",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: TEST_KB_YAML,
    };
    writer.sync_kb(&src).unwrap();

    let pool = Arc::new(SqliteReadPool::open(&db_path).unwrap());
    let writer_locked = Arc::new(Barrier::new(2));
    let readers_done = Arc::new(Barrier::new(2));

    let writer_locked_c = Arc::clone(&writer_locked);
    let readers_done_c = Arc::clone(&readers_done);
    let writer_thread = thread::spawn(move || {
        // Hold an active BEGIN IMMEDIATE write lock on the WAL DB while all readers execute.
        writer
            .connection()
            .execute_batch("BEGIN IMMEDIATE;")
            .unwrap();
        writer
            .connection()
            .execute(
                "INSERT OR REPLACE INTO idx_kb_state (kb, root_path, schema_hash) VALUES ('_wal_probe', '/probe', 'h')",
                [],
            )
            .unwrap();
        writer_locked_c.wait();
        readers_done_c.wait();
        writer.connection().execute_batch("ROLLBACK;").unwrap();
        writer
    });

    // Wait until writer definitely holds BEGIN IMMEDIATE.
    writer_locked.wait();

    let reader_start = Arc::new(Barrier::new(8));
    let mut reader_handles = Vec::new();
    for tid in 0..8 {
        let pool_c = Arc::clone(&pool);
        let start_c = Arc::clone(&reader_start);
        reader_handles.push(thread::spawn(move || {
            start_c.wait();
            let scope = ReadScope::from_kbs(["demo".to_owned()]);
            for iter in 0..5 {
                let req = QueryRequest {
                    text: Some("walpool".to_owned()),
                    limit: 20,
                    ..QueryRequest::default()
                };
                let (count, hits) = pool_c
                    .with_reader(|idx| {
                        let c = idx.total_entries_in_scope(&scope).unwrap();
                        let q = QueryPlanner::default().execute_query(idx, "lib", &scope, &req)?;
                        Ok((c, q.hits.len()))
                    })
                    .unwrap_or_else(|err| {
                        panic!("reader {tid} iter {iter} failed while writer held lock: {err}")
                    });
                assert_eq!(count, 12);
                assert_eq!(hits, 12);
            }
        }));
    }

    for h in reader_handles {
        h.join().unwrap();
    }

    // Release writer lock and commit a brand-new entry on disk; pooled readers must see it immediately.
    readers_done.wait();
    let mut writer = writer_thread.join().unwrap();

    std::fs::write(
        kb_dir.join("notes/n-13.md"),
        "---\nid: n-13\ntitle: Freshly Committed WAL Entry\ntype: note\nstatus: done\n---\nFresh walpool entry.\n",
    )
    .unwrap();
    let src2 = KbDiskSource {
        kb_name: "demo",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: TEST_KB_YAML,
    };
    let stats2 = writer.sync_kb(&src2).unwrap();
    assert_eq!(stats2.files_indexed, 1);

    let scope = ReadScope::from_kbs(["demo".to_owned()]);
    let updated_count = pool
        .with_reader(|idx| idx.total_entries_in_scope(&scope))
        .unwrap();
    assert_eq!(
        updated_count, 13,
        "pooled WAL reader must immediately observe newly committed sync_kb rows"
    );
}

#[test]
fn read_pool_reads_committed_leases_from_shared_leases_db() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("demo");
    let schema = seed_kb_dir(&kb_dir).unwrap();
    let db_path = tmp.path().join("cache").join("lease-read.db");

    let mut writer = SqliteIndex::open(&db_path).unwrap();
    let src = KbDiskSource {
        kb_name: "demo",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: TEST_KB_YAML,
    };
    writer.sync_kb(&src).unwrap();

    let pool = SqliteReadPool::open(&db_path).unwrap();
    let key = LeaseKey {
        kb_root_key: "root-demo",
        kb: "demo",
        id: "n-1",
    };
    writer.claim_lease(&key, "worker-alpha", None, 600).unwrap();

    let lease = pool
        .with_reader(|idx| idx.active_lease_for(&key))
        .unwrap()
        .expect("read pool must see active lease from shared leases.db");
    assert_eq!(lease.worker_id, "worker-alpha");
    assert_eq!(lease.id, "n-1");
}

#[test]
fn read_only_pool_handles_absent_leases_db_and_lazily_opens_on_checkout() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("demo");
    let schema = seed_kb_dir(&kb_dir).unwrap();
    let cache_dir = tmp.path().join("cache");
    let db_path = cache_dir.join("lazy-lease.db");
    let leases_path = cache_dir.join("leases.db");

    // Seed index.db, then drop idx_lease from index.db and remove leases.db so a read-only
    // handle starts with lease_conn=None and index.db lacks idx_lease completely.
    {
        let mut writer = SqliteIndex::open(&db_path).unwrap();
        let src = KbDiskSource {
            kb_name: "demo",
            root_dir: &kb_dir,
            schema: &schema,
            schema_raw: TEST_KB_YAML,
        };
        writer.sync_kb(&src).unwrap();
        writer
            .connection()
            .execute_batch("DROP TABLE idx_lease;")
            .unwrap();
        writer.checkpoint_wal();
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = cache_dir.join(format!("leases.db{suffix}"));
        if p.exists() {
            std::fs::remove_file(&p).unwrap();
        }
    }
    assert!(!leases_path.exists());

    let key = LeaseKey {
        kb_root_key: "root-demo",
        kb: "demo",
        id: "n-1",
    };

    // Direct open_read_only and pooled reader must treat missing leases.db as no active leases
    // rather than falling back to index.db (which lacks idx_lease).
    let direct_ro = SqliteIndex::open_read_only(&db_path).unwrap();
    assert!(direct_ro.active_lease_for(&key).unwrap().is_none());
    assert!(direct_ro
        .list_active_leases_for_roots(&[("root-demo", "demo")])
        .unwrap()
        .is_empty());

    let pool = SqliteReadPool::with_max_idle(&db_path, 1).unwrap();
    assert_eq!(pool.idle_count(), 1);
    assert!(pool
        .with_reader(|idx| idx.active_lease_for(&key))
        .unwrap()
        .is_none());
    assert!(pool
        .with_reader(|idx| idx.list_active_leases_for_roots(&[("root-demo", "demo")]))
        .unwrap()
        .is_empty());

    // Now a writer creates leases.db and claims a lease; checking out the cached idle reader
    // must lazily open leases.db and observe the active lease.
    let mut writer = SqliteIndex::open(&db_path).unwrap();
    assert!(leases_path.is_file());
    writer.claim_lease(&key, "worker-lazy", None, 600).unwrap();

    let active = pool
        .with_reader(|idx| idx.active_lease_for(&key))
        .unwrap()
        .expect("cached idle reader must lazily open newly created leases.db on checkout");
    assert_eq!(active.worker_id, "worker-lazy");
    let listed = pool
        .with_reader(|idx| idx.list_active_leases_for_roots(&[("root-demo", "demo")]))
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].worker_id, "worker-lazy");
}

#[test]
fn read_only_open_defers_future_lease_schema_error_until_lease_query() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("index.db");
    let leases_path = tmp.path().join("leases.db");
    {
        let _writer = SqliteIndex::open(&db_path).unwrap();
    }
    {
        let raw = rusqlite::Connection::open(&leases_path).unwrap();
        raw.execute_batch("PRAGMA user_version = 99;").unwrap();
    }

    let ro = SqliteIndex::open_read_only(&db_path)
        .expect("open_read_only must not fail on future leases.db schema");
    let key = LeaseKey {
        kb_root_key: "root-demo",
        kb: "demo",
        id: "task-1",
    };
    let err_one = ro.active_lease_for(&key).unwrap_err();
    assert_eq!(err_one.code, fes2_model::ErrorCode::SchemaMismatch);
    assert!(err_one.message.contains("v99"));
    assert!(err_one.message.contains("lease_schema=v"));

    let err_list = ro
        .list_active_leases_for_roots(&[("root-demo", "demo")])
        .unwrap_err();
    assert_eq!(err_list.code, fes2_model::ErrorCode::SchemaMismatch);

    let pool = SqliteReadPool::open(&db_path)
        .expect("SqliteReadPool::open must not fail on future leases.db schema");
    let pool_err = pool
        .with_reader(|idx| idx.list_active_leases_for_roots(&[("root-demo", "demo")]))
        .unwrap_err();
    assert_eq!(pool_err.code, fes2_model::ErrorCode::SchemaMismatch);
}
