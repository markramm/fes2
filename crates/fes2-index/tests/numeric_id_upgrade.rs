#![allow(clippy::unwrap_used)]
//! An index written before a numeric `id:` counted as the entry's id names such an entry by its
//! path. The upgrade reads those files again, though they did not change, and no others.

use fes2_index::{KbDiskSource, SqliteIndex};
use fes2_model::KbSchema;
use std::path::Path;
use std::time::UNIX_EPOCH;
use tempfile::TempDir;

const KB_YAML: &str = "version: 1\nname: demo\ntypes:\n  note: {}\n";

fn sync(db: &Path, root: &Path) -> fes2_index::KbSyncStats {
    let schema = KbSchema::parse_yaml(KB_YAML).unwrap();
    let mut idx = SqliteIndex::open(db).unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "demo",
        root_dir: root,
        schema: &schema,
        schema_raw: KB_YAML,
    })
    .unwrap()
}

fn ids(db: &Path) -> Vec<(String, String)> {
    let conn = rusqlite::Connection::open(db).unwrap();
    let mut stmt = conn
        .prepare("SELECT id, rel_path FROM idx_entry ORDER BY rel_path")
        .unwrap();
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

#[test]
fn an_older_index_takes_the_numeric_id_without_an_edit_to_the_file() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("kb.yaml"), KB_YAML).unwrap();
    let write = |file: &str, id_line: &str| {
        let raw = format!("---\n{id_line}title: T\ntype: note\n---\nBody.\n");
        std::fs::write(root.join(file), raw).unwrap();
    };
    // What an older FeS2 indexed: `n1.md` by its path, and `n2.md` hidden, because `a.md` holds
    // the id of its path.
    write("a.md", "id: n2\n");
    write("n1.md", "");
    write("n2.md", "");
    let db = tmp.path().join("index.db");
    sync(&db, &root);
    write("n1.md", "id: 2024\n");
    write("n2.md", "id: 2025\n");
    let conn = rusqlite::Connection::open(&db).unwrap();
    for file in ["n1.md", "n2.md"] {
        let stat = std::fs::metadata(root.join(file)).unwrap();
        let mtime = stat.modified().unwrap().duration_since(UNIX_EPOCH);
        conn.execute(
            "UPDATE idx_file_stat SET mtime_ns = ?1, size = ?2, racy_hash = '' WHERE rel_path = ?3",
            rusqlite::params![
                i64::try_from(mtime.unwrap().as_nanos()).unwrap(),
                i64::try_from(stat.len()).unwrap(),
                file
            ],
        )
        .unwrap();
    }
    conn.execute_batch(
        "UPDATE idx_entry SET fields_json = json_set(fields_json, '$.id', 2024) WHERE id = 'n1';
         PRAGMA user_version = 307;",
    )
    .unwrap();
    drop(conn);

    let stats = sync(&db, &root);
    let pair = |id: &str, path: &str| (id.to_owned(), path.to_owned());
    assert_eq!(
        ids(&db),
        [
            pair("n2", "a.md"),
            pair("2024", "n1.md"),
            pair("2025", "n2.md")
        ]
    );
    assert!(stats.removed_ids.contains(&"n1".to_owned()), "{stats:?}");
    assert_eq!(sync(&db, &root).files_indexed, 0);
}

#[test]
fn an_older_index_of_text_ids_is_not_read_again() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("kb.yaml"), KB_YAML).unwrap();
    std::fs::write(root.join("a.md"), "---\nid: '7'\ntitle: T\n---\nBody.\n").unwrap();
    std::fs::write(root.join("b.md"), "No frontmatter.\n").unwrap();
    let db = tmp.path().join("index.db");
    assert_eq!(sync(&db, &root).files_indexed, 2);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA user_version = 307;")
        .unwrap();
    assert_eq!(sync(&db, &root).files_indexed, 0);
}
