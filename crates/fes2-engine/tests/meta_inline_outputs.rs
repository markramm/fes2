#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes migrate --out`, with and without `--inline`, into a new directory and into one used before.

use super::meta_inline_markers::{frontmatter, Kb, EVERY_SHAPE, EVERY_SHAPE_FIELDS};
use fes2_engine::Engine;
use fes2_model::{MetaInlineRequest, MigrateRequest, Request};
use serde_json::Value;

#[test]
fn migrate_inline_marks_the_ledger_it_writes_and_leaves_the_source_alone() {
    let kb = Kb::new(EVERY_SHAPE, EVERY_SHAPE_FIELDS);
    let before = frontmatter(&kb.file());
    kb.migrate();
    let source_ledger = kb.ledger();
    let dest = kb.root.parent().unwrap().join("out");
    kb.migrate_with(MigrateRequest {
        out: Some(dest.clone()),
        inline: true,
        ..Default::default()
    });
    assert_eq!(kb.ledger(), source_ledger);
    let ledger = std::fs::read_to_string(dest.join(".kb/meta/n1.jsonl")).unwrap();
    assert!(ledger.starts_with(&source_ledger));
    assert_eq!(ledger.matches("\"verdict\":\"inlined\"").count(), 1);
    let raw = std::fs::read_to_string(dest.join("n1.md")).unwrap();
    assert_eq!(frontmatter(&raw), before);

    kb.migrate_with(MigrateRequest {
        in_place: true,
        inline: true,
        ..Default::default()
    });
    kb.assert_nothing_stale();
}

fn migrate_out(kb: &Kb, dest: &std::path::Path, inline: bool) {
    kb.migrate_with(MigrateRequest {
        out: Some(dest.to_path_buf()),
        inline,
        ..Default::default()
    });
}

fn inline_kb_at(kb: &Kb, root: &std::path::Path) -> Value {
    Engine::new(root)
        .with_cache_dir(&kb.cache)
        .execute(Request::MetaInline(MetaInlineRequest::default()))
        .unwrap();
    frontmatter(&std::fs::read_to_string(root.join("n1.md")).unwrap())
}

/// The output's entry files are replaced, so what an earlier inline did there no longer holds.
#[test]
fn an_output_directory_used_again_keeps_the_values_of_the_source() {
    let kb = Kb::new(EVERY_SHAPE, EVERY_SHAPE_FIELDS);
    let before = frontmatter(&kb.file());
    kb.migrate();
    let dest = kb.root.parent().unwrap().join("out");
    for _ in 0..2 {
        migrate_out(&kb, &dest, true);
        migrate_out(&kb, &dest, false);
    }
    assert_eq!(inline_kb_at(&kb, &dest), before);
}

#[test]
fn an_output_directory_used_again_drops_the_restatements_made_there() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n  b: note\n");
    let before = frontmatter(&kb.file());
    kb.migrate();
    let dest = kb.root.parent().unwrap().join("out");
    kb.declare(&["prov.a", "prov.b"]);
    migrate_out(&kb, &dest, false);
    kb.declare(&["prov.a"]);
    migrate_out(&kb, &dest, false);
    assert_eq!(inline_kb_at(&kb, &dest), before);
}

#[test]
fn an_output_directory_used_again_does_not_double_a_list_item() {
    let kb = Kb::new(&["log"], "log:\n  - x\n");
    let before = frontmatter(&kb.file());
    let dest = kb.root.parent().unwrap().join("out");
    migrate_out(&kb, &dest, false);
    assert_eq!(inline_kb_at(&kb, &dest), before);
    migrate_out(&kb, &dest, false);
    kb.migrate();
    migrate_out(&kb, &dest, false);
    assert_eq!(inline_kb_at(&kb, &dest), before);
}
