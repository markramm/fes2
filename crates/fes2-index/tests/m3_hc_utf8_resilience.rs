use fes2_index::{KbDiskSource, SqliteIndex};
use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn sync_isolates_invalid_utf8_md_files_and_recovers_when_fixed() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("utf8_kb");
    std::fs::create_dir_all(kb_dir.join("notes"))?;
    std::fs::create_dir_all(kb_dir.join(".kb").join("meta"))?;

    let kb_yaml = render_init_kb_yaml("utf8_kb", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    std::fs::write(
        kb_dir.join("notes").join("healthy.md"),
        "---\nid: healthy\ntitle: Healthy Note\ntype: note\n---\nReadable content.\n",
    )?;
    let bad_md = kb_dir.join("notes").join("binary.md");
    std::fs::write(&bad_md, [0xff, 0xfe, 0x00, 0x80, b'\n'])?;

    let bad_meta = kb_dir.join(".kb").join("meta").join("healthy.jsonl");
    std::fs::write(&bad_meta, [0xff, 0xfe, 0x80])?;

    let src = KbDiskSource {
        kb_name: "utf8_kb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    };

    let mut idx = SqliteIndex::open_in_memory()?;
    let stats = idx.sync_kb(&src)?;
    assert_eq!(stats.files_indexed, 1);
    assert!(
        stats.warnings.iter().any(|w| w.contains("notes/binary.md")),
        "expected non-UTF-8 warning, got {:?}",
        stats.warnings
    );

    let entries = idx.list_kb_entries_with_paths("utf8_kb")?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, "healthy");

    let corrupt = idx.list_corrupt_files("utf8_kb")?;
    assert_eq!(corrupt, vec!["notes/binary.md".to_owned()]);

    // Unchanged re-sync performs zero write transactions even with corrupt non-UTF-8 file present.
    let tx_before = idx.write_tx_count();
    let noop = idx.sync_kb(&src)?;
    assert_eq!(noop.files_indexed, 0);
    assert_eq!(idx.write_tx_count(), tx_before);

    // Replacing invalid UTF-8 bytes with valid markdown recovers cleanly on next sync.
    std::fs::write(
        &bad_md,
        "---\nid: recovered\ntitle: Recovered Note\ntype: note\n---\nNow valid UTF-8.\n",
    )?;
    let recovered = idx.sync_kb(&src)?;
    assert_eq!(recovered.files_indexed, 1);
    assert!(idx.list_corrupt_files("utf8_kb")?.is_empty());
    let entries_after = idx.list_kb_entries_with_paths("utf8_kb")?;
    assert_eq!(entries_after.len(), 2);
    Ok(())
}

#[test]
fn fs_scan_ignores_fes2_tmp_md_and_jsonl_files() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("tmp_hygiene_kb");
    std::fs::create_dir_all(kb_dir.join("notes"))?;
    std::fs::create_dir_all(kb_dir.join(".kb").join("meta"))?;

    let kb_yaml = render_init_kb_yaml("tmp_hygiene_kb", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    std::fs::write(
        kb_dir.join("notes").join("good.md"),
        "---\nid: good\ntitle: Good Note\ntype: note\n---\nClean body.\n",
    )?;
    std::fs::write(
        kb_dir.join("notes").join(".fes2-tmp-12345678.md"),
        [0xff, 0xfe, 0x00],
    )?;
    std::fs::write(
        kb_dir
            .join(".kb")
            .join("meta")
            .join(".fes2-tmp-abcdef.jsonl"),
        "{half written",
    )?;

    let src = KbDiskSource {
        kb_name: "tmp_hygiene_kb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    let stats = idx.sync_kb(&src)?;
    assert_eq!(stats.files_indexed, 1);
    assert!(stats.warnings.is_empty(), "warnings: {:?}", stats.warnings);
    assert!(idx.list_corrupt_files("tmp_hygiene_kb")?.is_empty());
    assert!(idx.list_corrupt_meta_files("tmp_hygiene_kb")?.is_empty());
    Ok(())
}
