//! Edits that keep a file's size and modification time must still reach the index when the file was
//! written too recently for its timestamp to tell the two writes apart.
#![allow(clippy::unwrap_used)]

use fes2_index::{KbDiskSource, SqliteIndex};
use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema};
use std::path::Path;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

fn write_note(root: &Path, id: &str, title: &str, mtime: SystemTime) {
    let path = root.join(format!("{id}.md"));
    let md = format!("---\nid: {id}\ntitle: {title}\ntype: note\n---\n\nBody.\n");
    std::fs::write(&path, md).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(mtime).unwrap();
}

struct Kb {
    tmp: TempDir,
    yaml: String,
    schema: KbSchema,
    db: std::path::PathBuf,
    index: SqliteIndex,
}

impl Kb {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let yaml = render_init_kb_yaml("racy", InitTemplate::Notes);
        std::fs::create_dir(tmp.path().join("kb")).unwrap();
        std::fs::write(tmp.path().join("kb/kb.yaml"), &yaml).unwrap();
        let schema = KbSchema::parse_yaml(&yaml).unwrap();
        let db = tmp.path().join("index.db");
        let index = SqliteIndex::open(&db).unwrap();
        Self {
            tmp,
            yaml,
            schema,
            db,
            index,
        }
    }

    fn root(&self) -> std::path::PathBuf {
        self.tmp.path().join("kb")
    }

    fn sync(&mut self) -> Vec<String> {
        let root = self.root();
        self.index
            .sync_kb(&KbDiskSource {
                kb_name: "racy",
                root_dir: &root,
                schema: &self.schema,
                schema_raw: &self.yaml,
            })
            .unwrap()
            .changed_ids
    }

    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.db).unwrap()
    }

    fn title(&self, id: &str) -> String {
        self.sql()
            .query_row("SELECT title FROM idx_entry WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn racy_hash(&self, id: &str) -> String {
        self.sql()
            .query_row(
                "SELECT racy_hash FROM idx_file_stat WHERE entry_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }
}

#[test]
fn same_size_edit_in_the_same_mtime_tick_is_reindexed() {
    let mut kb = Kb::new();
    let tick = SystemTime::now() + Duration::from_secs(3600);
    write_note(&kb.root(), "a", "Title 1", tick);
    kb.sync();

    write_note(&kb.root(), "a", "Title 2", tick);
    assert_eq!(kb.sync(), vec!["a".to_owned()]);
    assert_eq!(kb.title("a"), "Title 2");
}

#[test]
fn unchanged_recent_file_takes_no_write_lock() {
    let mut kb = Kb::new();
    let tick = SystemTime::now() + Duration::from_secs(3600);
    write_note(&kb.root(), "a", "Title 1", tick);
    kb.sync();
    assert!(!kb.racy_hash("a").is_empty());

    let before = kb.index.write_tx_count();
    assert!(kb.sync().is_empty());
    assert_eq!(kb.index.write_tx_count(), before);
}

#[test]
fn hash_is_dropped_once_the_timestamp_can_be_trusted() {
    let mut kb = Kb::new();
    let old = SystemTime::now() - Duration::from_secs(3600);
    write_note(&kb.root(), "a", "Title 1", old);
    kb.sync();
    assert!(kb.racy_hash("a").is_empty());

    // As if "a" had been indexed within its own mtime tick.
    let hash = {
        let raw = std::fs::read(kb.root().join("a.md")).unwrap();
        format!("blake3:{}", blake3::hash(&raw).to_hex())
    };
    kb.sql()
        .execute(
            "UPDATE idx_file_stat SET racy_hash = ?1 WHERE entry_id = 'a'",
            [&hash],
        )
        .unwrap();
    let before = kb.index.write_tx_count();
    assert!(kb.sync().is_empty());
    assert_eq!(kb.index.write_tx_count(), before);
    assert_eq!(kb.racy_hash("a"), hash);

    // The next sync that writes anyway settles it, without re-indexing it.
    write_note(&kb.root(), "b", "Other", old);
    assert_eq!(kb.sync(), vec!["b".to_owned()]);
    assert!(kb.racy_hash("a").is_empty());
}

#[test]
fn cache_from_before_the_hash_column_upgrades_without_a_rebuild() {
    let mut kb = Kb::new();
    let old = SystemTime::now() - Duration::from_secs(3600);
    write_note(&kb.root(), "a", "Title 1", old);
    kb.sync();
    kb.sql()
        .execute_batch(
            "ALTER TABLE idx_file_stat DROP COLUMN racy_hash; PRAGMA user_version = 302;",
        )
        .unwrap();

    kb.index = SqliteIndex::open(&kb.db).unwrap();
    assert!(kb.sync().is_empty(), "upgrade must keep indexed rows");
    assert!(kb.racy_hash("a").is_empty());
}
