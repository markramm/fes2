use chrono::Utc;
use fes2_index::{canonical_index_dump, compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, EntryId, EpistemicState, InitTemplate, KbSchema, MetaAnchorTarget,
    MetaKind, MetaRecord, ReadScope,
};
use fes2_patch::{
    compute_target_hash, create_entry_markdown, encode_meta_jsonl_line, parse_entry, NewEntrySpec,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn write_doc(
    dir: &Path,
    filename: &str,
    id: &str,
    entry_type: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) -> std::io::Result<()> {
    let path = dir.join(filename);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        path,
        create_entry_markdown(&NewEntrySpec {
            id,
            title: id,
            entry_type,
            summary: None,
            tags: &[],
            fields: &fields,
            body,
        }),
    )
}

fn write_verif_meta(root: &Path, eid: &str, vhash: String, source_ref: &str) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let parsed_id = EntryId::parse(eid)?;
    let mut data = BTreeMap::new();
    data.insert("source_tier".into(), json!("1A"));
    let rec = MetaRecord {
        id: "v-1".into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some(vhash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some(source_ref.to_owned()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data,
        note: "check".into(),
    };
    let line = encode_meta_jsonl_line(&rec)?;
    std::fs::write(meta_dir.join(parsed_id.encoded_meta_filename()), line)?;
    Ok(())
}

fn assert_matches_fresh_rebuild(idx: &SqliteIndex, src: &KbDiskSource<'_>) -> TestResult {
    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(src)?;
    assert_eq!(canonical_index_dump(idx)?, canonical_index_dump(&fresh)?);
    Ok(())
}

#[test]
fn incremental_sync_id_swap_and_duplicate_id_cleanup_match_fresh_rebuild() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("swap_kb");
    std::fs::create_dir_all(&root)?;
    let kb_yaml = render_init_kb_yaml("swap_kb", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let src = KbDiskSource {
        kb_name: "swap_kb",
        root_dir: &root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };

    // 1. ID swap in one incremental sync: a.md (x -> y) and b.md (y -> z).
    write_doc(&root, "a.md", "x", "note", BTreeMap::new(), "Initial A.")?;
    write_doc(&root, "b.md", "y", "note", BTreeMap::new(), "Initial B.")?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;

    write_doc(
        &root,
        "a.md",
        "y",
        "note",
        BTreeMap::new(),
        "Swapped A now owns y with extra bytes.",
    )?;
    write_doc(
        &root,
        "b.md",
        "z",
        "note",
        BTreeMap::new(),
        "Swapped B now owns z with different length.",
    )?;
    idx.sync_kb(&src)?;

    let entries = idx.list_kb_entries_with_paths("swap_kb")?;
    let pairs: Vec<(String, String)> = entries.into_iter().map(|(id, _, rel)| (id, rel)).collect();
    assert_eq!(
        pairs,
        vec![
            ("y".to_owned(), "a.md".to_owned()),
            ("z".to_owned(), "b.md".to_owned()),
        ]
    );
    assert_matches_fresh_rebuild(&idx, &src)?;

    // 2. Duplicate-ID cleanup: a.md (dup-1) unchanged while b.md (dup-1 -> b-fixed) is fixed.
    write_doc(&root, "a.md", "dup-1", "note", BTreeMap::new(), "Copy A.")?;
    write_doc(&root, "b.md", "dup-1", "note", BTreeMap::new(), "Copy B.")?;
    idx.sync_kb(&src)?;
    assert_eq!(idx.list_duplicate_ids("swap_kb")?.len(), 1);

    write_doc(
        &root,
        "b.md",
        "b-fixed",
        "note",
        BTreeMap::new(),
        "Fixed B with distinct size.",
    )?;
    idx.sync_kb(&src)?;

    assert!(idx.list_duplicate_ids("swap_kb")?.is_empty());
    let after_dup = idx.list_kb_entries_with_paths("swap_kb")?;
    let after_pairs: Vec<(String, String)> = after_dup
        .into_iter()
        .map(|(id, _, rel)| (id, rel))
        .collect();
    assert_eq!(
        after_pairs,
        vec![
            ("b-fixed".to_owned(), "b.md".to_owned()),
            ("dup-1".to_owned(), "a.md".to_owned()),
        ]
    );
    assert_matches_fresh_rebuild(&idx, &src)?;

    // 3. Reverse collision: a.md changes id to collide with untouched later file b.md.
    write_doc(
        &root,
        "a.md",
        "b-fixed",
        "note",
        BTreeMap::new(),
        "Earlier file now collides with untouched b.md.",
    )?;
    idx.sync_kb(&src)?;
    assert_matches_fresh_rebuild(&idx, &src)?;
    Ok(())
}

#[test]
fn known_library_kbs_addition_and_removal_invalidate_cache_without_extra_writes() -> TestResult {
    let tmp = TempDir::new()?;
    let main_dir = tmp.path().join("main");
    let sib_dir = tmp.path().join("sib-kb");
    std::fs::create_dir_all(&main_dir)?;
    std::fs::create_dir_all(&sib_dir)?;

    let main_yaml = render_init_kb_yaml("main", InitTemplate::Notes);
    let sib_yaml = render_init_kb_yaml("sib-kb", InitTemplate::Notes);
    std::fs::write(main_dir.join("kb.yaml"), &main_yaml)?;
    std::fs::write(sib_dir.join("kb.yaml"), &sib_yaml)?;
    let main_schema = KbSchema::parse_yaml(&main_yaml)?;
    let sib_schema = KbSchema::parse_yaml(&sib_yaml)?;

    let md = create_entry_markdown(&NewEntrySpec {
        id: "c-ref",
        title: "Cross-ref claim",
        entry_type: "claim",
        summary: None,
        tags: &[],
        fields: &BTreeMap::new(),
        body: "Body citing sib-kb:note-1.",
    });
    std::fs::write(main_dir.join("c-ref.md"), &md)?;
    let parsed = parse_entry(&md)?;
    let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::Entry, None)?;
    write_verif_meta(&main_dir, "c-ref", vhash, "sib-kb:note-1")?;
    write_doc(
        &sib_dir,
        "note-1.md",
        "note-1",
        "note",
        BTreeMap::new(),
        "S.",
    )?;

    let main_src = KbDiskSource {
        kb_name: "main",
        root_dir: &main_dir,
        schema: &main_schema,
        schema_raw: &main_yaml,
    };
    let sib_src = KbDiskSource {
        kb_name: "sib-kb",
        root_dir: &sib_dir,
        schema: &sib_schema,
        schema_raw: &sib_yaml,
    };
    let scope = ReadScope::from_kbs(["main"]);

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.set_known_library_kbs(["main"]);
    idx.sync_kb(&main_src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "main", "c-ref", &scope)?.state,
        EpistemicState::Verified
    );

    let tx_after_first = idx.write_tx_count();
    idx.sync_kb(&main_src)?;
    assert_eq!(idx.write_tx_count(), tx_after_first);

    // Adding sibling KB invalidates schema_hash and demotes self-citation to Unverified.
    idx.set_known_library_kbs(["main", "sib-kb"]);
    idx.sync_kb(&sib_src)?;
    idx.sync_kb(&main_src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "main", "c-ref", &scope)?.state,
        EpistemicState::Unverified
    );

    let tx_after_add = idx.write_tx_count();
    idx.sync_kb(&main_src)?;
    assert_eq!(idx.write_tx_count(), tx_after_add);

    // Removing sibling KB invalidates schema_hash and ignores stale idx_kb_state row for sib-kb.
    idx.set_known_library_kbs(["main"]);
    idx.sync_kb(&main_src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "main", "c-ref", &scope)?.state,
        EpistemicState::Verified
    );

    let tx_after_remove = idx.write_tx_count();
    idx.sync_kb(&main_src)?;
    assert_eq!(idx.write_tx_count(), tx_after_remove);
    Ok(())
}

#[cfg(unix)]
#[test]
fn fs_scan_skips_dangling_cyclic_and_outside_root_symlinks_safely() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("safe_kb");
    let outside = tmp.path().join("outside");
    let outside_sub = outside.join("nested");
    std::fs::create_dir_all(kb_dir.join("sub"))?;
    std::fs::create_dir_all(kb_dir.join(".kb").join("meta"))?;
    std::fs::create_dir_all(&outside_sub)?;

    let kb_yaml = render_init_kb_yaml("safe_kb", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    write_doc(&kb_dir, "good.md", "good", "note", BTreeMap::new(), "Safe.")?;
    write_doc(
        &outside,
        "secret.md",
        "secret",
        "note",
        BTreeMap::new(),
        "Ext.",
    )?;
    write_doc(
        &outside_sub,
        "leaked.md",
        "leaked",
        "note",
        BTreeMap::new(),
        "Ext.",
    )?;
    std::fs::write(
        outside.join("secret.jsonl"),
        "{\"id\":\"m1\",\"ts\":\"2026-04-01T00:00:00Z\",\"author\":\"x\",\"kind\":\"challenge\",\"target\":\"entry\",\"note\":\"leaked\"}\n",
    )?;

    symlink(
        tmp.path().join("does_not_exist.md"),
        kb_dir.join("dangling.md"),
    )?;
    symlink(
        tmp.path().join("does_not_exist_dir"),
        kb_dir.join("dangling_dir"),
    )?;
    symlink(&kb_dir, kb_dir.join("sub").join("loop_to_root"))?;
    symlink(outside.join("secret.md"), kb_dir.join("escape_file.md"))?;
    symlink(&outside_sub, kb_dir.join("escape_dir"))?;
    symlink(
        tmp.path().join("missing.jsonl"),
        kb_dir.join(".kb").join("meta").join("dangling.jsonl"),
    )?;
    symlink(
        outside.join("secret.jsonl"),
        kb_dir.join(".kb").join("meta").join("good.jsonl"),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let stats = idx.sync_kb(&KbDiskSource {
        kb_name: "safe_kb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    assert_eq!(stats.files_indexed, 1);

    let entries = idx.list_kb_entries_with_paths("safe_kb")?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, "good");
    assert!(idx
        .query_recent_meta_records(&["safe_kb".into()], None, 10)?
        .is_empty());
    assert_eq!(
        compute_epistemic_summary(&idx, "safe_kb", "good", &ReadScope::from_kbs(["safe_kb"]))?
            .state,
        EpistemicState::Unverified
    );
    Ok(())
}
