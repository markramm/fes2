//! Sessions that stay open keep working when the index database under them is damaged, or when
//! another process moved a damaged one aside and built a new one.
#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_index::SqliteIndex;
#[cfg(unix)]
use fes2_model::ErrorCode;
use fes2_model::{CreateRequest, Outcome, QueryRequest, Request};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("kb")).unwrap();
        std::fs::write(
            tmp.path().join("kb/kb.yaml"),
            "version: 2\nname: live\ntypes:\n  note: {}\n",
        )
        .unwrap();
        let fx = Self { tmp };
        fx.engine().execute(create("n-1")).unwrap();
        fx
    }

    fn cache(&self) -> PathBuf {
        self.tmp.path().join("cache")
    }

    fn engine(&self) -> Engine {
        Engine::new(self.tmp.path().join("kb")).with_cache_dir(self.cache())
    }

    fn files(&self, pick: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        std::fs::read_dir(self.cache())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| pick(p.file_name().unwrap().to_str().unwrap()))
            .collect()
    }

    fn db(&self) -> PathBuf {
        self.files(|n| n.ends_with(".db") && n != "leases.db")
            .remove(0)
    }

    fn moved(&self) -> usize {
        self.files(|n| n.contains(".damaged-") && !n.ends_with("-wal") && !n.ends_with("-shm"))
            .len()
    }
}

fn create(id: &str) -> Request {
    let req: CreateRequest = serde_json::from_value(serde_json::json!({
        "entry_type": "note", "id": id, "title": format!("Title {id}"), "body": "Walrus.",
    }))
    .unwrap();
    Request::Create(req)
}

fn query() -> Request {
    Request::Query(QueryRequest {
        text: Some("Walrus".into()),
        ..QueryRequest::default()
    })
}

fn hits(outcome: Outcome) -> usize {
    let Outcome::Query(q) = outcome else {
        panic!("expected a query outcome");
    };
    q.total
}

fn junk(db: &Path) {
    std::fs::write(db, b"junk".repeat(4000)).unwrap();
}

/// Overwrites every page after the first.
///
/// When several processes close the index at once, none may be the last, and its pages then stay in
/// `-wal`, where SQLite reads them first. They are written back here, or there would be no damage.
fn damage_pages(db: &Path) {
    SqliteIndex::open_without_leases(db)
        .unwrap()
        .checkpoint_wal();
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    assert_eq!(wal.metadata().map_or(0, |m| m.len()), 0, "pages in -wal");
    let mut bytes = std::fs::read(db).unwrap();
    assert!(bytes.len() > 8192, "nothing to damage");
    bytes[4096..].fill(0xA5);
    std::fs::write(db, bytes).unwrap();
}

#[test]
fn processes_that_find_the_damage_together_move_it_aside_once() {
    let fx = Fixture::new();
    junk(&fx.db());
    query_at_once(&fx);
    assert_eq!(fx.moved(), 1);

    // Still a database, so SQLite keeps `-wal` and `-shm` files that come and go during the move.
    for round in 2..12 {
        damage_pages(&fx.db());
        query_at_once(&fx);
        assert_eq!(fx.moved(), round);
    }
}

fn query_at_once(fx: &Fixture) {
    std::thread::scope(|s| {
        let runs: Vec<_> = (0..8)
            .map(|_| s.spawn(|| hits(fx.engine().execute(query()).unwrap())))
            .collect();
        for run in runs {
            assert_eq!(run.join().unwrap(), 1);
        }
    });
}

// Windows does not let a file be moved while a session holds it open.
#[cfg(unix)]
#[test]
fn an_open_session_follows_an_index_another_process_rebuilt() {
    let fx = Fixture::new();
    let mut session = fx.engine().open_session().unwrap();
    let read = session.open_read_session().unwrap();
    assert_eq!(hits(read.execute(query()).unwrap()), 1);

    // What a second process's recovery leaves behind: the old file moved, a new one in its place.
    let db = fx.db();
    std::fs::rename(&db, fx.cache().join("old")).unwrap();
    fx.engine().execute(create("n-2")).unwrap();

    assert_eq!(hits(read.execute(query()).unwrap()), 2, "read session");
    session.sync_all().unwrap();
    session.execute(create("n-3")).unwrap();
    assert_eq!(hits(read.execute(query()).unwrap()), 3, "same database");
    assert_eq!(hits(fx.engine().execute(query()).unwrap()), 3);

    // A `sync` request gets no sync before it, so it must notice by itself.
    std::fs::rename(&db, fx.cache().join("old-2")).unwrap();
    fx.engine().execute(query()).unwrap();
    std::fs::write(
        fx.tmp.path().join("kb/n-4.md"),
        "---\nid: n-4\ntype: note\ntitle: Four\n---\n\nWalrus.\n",
    )
    .unwrap();
    let sync = Request::Sync {
        kb: None,
        embed: false,
    };
    session.execute(sync).unwrap();
    let live = SqliteIndex::open_read_only(&db).unwrap();
    assert_eq!(
        live.entry_id_by_rel_path("live", "n-4.md")
            .unwrap()
            .as_deref(),
        Some("n-4")
    );
}

// As above: the move needs a system that lets an open file be renamed.
#[cfg(unix)]
#[test]
fn an_open_session_recovers_when_its_index_is_damaged() {
    let fx = Fixture::new();
    let mut session = fx.engine().open_session().unwrap();
    let read = session.open_read_session().unwrap();

    // Move the good file away and put a damaged one there, as a failing disk would show it.
    let db = fx.db();
    std::fs::remove_file(&db).unwrap();
    junk(&db);
    assert_eq!(hits(read.execute(query()).unwrap()), 1, "read session");

    std::fs::remove_file(&db).unwrap();
    junk(&db);
    session.sync_all().unwrap();
    session.execute(create("n-2")).unwrap();
    assert_eq!(hits(session.execute(query()).unwrap()), 2, "write session");
    assert_eq!(hits(read.execute(query()).unwrap()), 2);
    assert_eq!(fx.moved(), 2);
}

#[cfg(unix)]
#[test]
fn a_write_that_fails_on_the_damage_says_what_to_check_and_is_not_repeated() {
    let fx = Fixture::new();
    let mut session = fx.engine().open_session().unwrap();
    // Damaged in place, under the open handle, after its last sync.
    junk(&fx.db());
    let _ = std::fs::write(PathBuf::from(format!("{}-wal", fx.db().display())), b"");
    let err = session.execute(create("n-2")).unwrap_err();
    assert_eq!(err.code, ErrorCode::IndexError);
    assert!(
        err.suggestion()
            .unwrap()
            .contains("before you run it again"),
        "{err}"
    );
    assert_eq!(fx.moved(), 1);
    assert_eq!(hits(fx.engine().execute(query()).unwrap()), 1);
}
