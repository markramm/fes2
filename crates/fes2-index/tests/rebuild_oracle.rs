use chrono::Utc;
use fes2_index::{
    canonical_index_dump, compute_epistemic_summary, KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EntryId, EpistemicState, InitTemplate, KbSchema, MetaAnchorTarget,
    MetaKind, MetaRecord, PatchOp, QueryRequest, ReadScope,
};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, create_entry_markdown, encode_meta_jsonl_line,
    parse_entry, NewEntrySpec,
};
use proptest::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_meta(root: &Path, eid: &str, rec: &MetaRecord) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse(eid)?;
    let path = meta_dir.join(id.encoded_meta_filename());
    let line = encode_meta_jsonl_line(rec)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

fn make_verif_rec(id: &str, target: &str, vhash: String, source: &str) -> MetaRecord {
    MetaRecord {
        id: id.into(),
        ts: Utc::now(),
        author: "lab-bot".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        value_hash: Some(vhash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some(source.into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Confirmed verification anchor.".into(),
    }
}

#[test]
fn truth_functional_epistemic_propagation_tracks_staleness() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("lab", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let mut claim_fields = BTreeMap::new();
    claim_fields.insert("status".into(), json!("verified"));
    let claim_md = create_entry_markdown(&NewEntrySpec {
        id: "claim-dose",
        title: "Compound A inhibits Target X at 10nM",
        entry_type: "claim",
        summary: Some("IC50 measured at 10nM across triplicate runs."),
        tags: &["assay".into()],
        fields: &claim_fields,
        body: "Triplicate assay measured IC50 = 10nM. ^ic50",
    });
    std::fs::create_dir_all(root.join("claims"))?;
    let claim_path = root.join("claims/claim-dose.md");
    std::fs::write(&claim_path, &claim_md)?;

    let parsed_claim = parse_entry(&claim_md)?;
    let target = MetaAnchorTarget::parse("block:^ic50")?;
    let vhash = compute_target_hash(&parsed_claim, &target, None)?;
    write_meta(
        root,
        "claim-dose",
        &make_verif_rec("v1", "block:^ic50", vhash, "plate-run-04.csv"),
    )?;

    let mut syn_fields = BTreeMap::new();
    syn_fields.insert("depends_on".into(), json!(["claim-dose"]));
    let syn_md = create_entry_markdown(&NewEntrySpec {
        id: "syn-lead-selection",
        title: "Advance Compound A as lead series",
        entry_type: "synthesis",
        summary: None,
        tags: &[],
        fields: &syn_fields,
        body: "Based on [[claim-dose]], Compound A advances to in-vivo PK.",
    });
    std::fs::create_dir_all(root.join("syntheses"))?;
    std::fs::write(root.join("syntheses/syn-lead-selection.md"), &syn_md)?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let src = KbDiskSource {
        kb_name: "lab",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let scope = ReadScope::from_kbs(["lab"]);
    idx.sync_kb(&src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "lab", "claim-dose", &scope)?.state,
        EpistemicState::Verified
    );

    let patched_claim = apply_patch_ops(
        &claim_md,
        &[PatchOp::ReplaceBlock {
            block_id: "ic50".into(),
            content: "Re-analysis showed IC50 = 850nM due to dilution error.".into(),
        }],
    )?;
    std::fs::write(&claim_path, &patched_claim.content)?;
    idx.sync_kb(&src)?;

    assert_eq!(
        compute_epistemic_summary(&idx, "lab", "claim-dose", &scope)?.state,
        EpistemicState::Stale
    );
    let compromised_syn = compute_epistemic_summary(&idx, "lab", "syn-lead-selection", &scope)?;
    assert_eq!(compromised_syn.state, EpistemicState::Compromised);
    assert_eq!(compromised_syn.compromised_premises[0].id, "claim-dose");

    let q_out = QueryPlanner::default().execute_query(
        &idx,
        "test-lib",
        &scope,
        &QueryRequest {
            kbs: vec!["lab".into()],
            epistemic_filter: Some(EpistemicState::Compromised),
            group_by: Some("epistemic".into()),
            limit: 20,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(q_out.total, 1);
    assert_eq!(q_out.hits[0].id, "syn-lead-selection");
    Ok(())
}

#[test]
fn incoming_contradicts_edge_marks_claim_contested_and_downstream_compromised() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("lab", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let mut claim_fields = BTreeMap::new();
    claim_fields.insert("status".into(), json!("supported"));
    std::fs::write(
        root.join("claim-dose.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "claim-dose",
            title: "Compound A binds Target X",
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &claim_fields,
            body: "Initial screen hit.",
        }),
    )?;

    let mut counter_fields = BTreeMap::new();
    counter_fields.insert("contradicts".into(), json!(["claim-dose"]));
    std::fs::write(
        root.join("note-spr.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "note-spr",
            title: "Orthogonal SPR negative",
            entry_type: "note",
            summary: None,
            tags: &[],
            fields: &counter_fields,
            body: "Aggregation artifact.",
        }),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "lab",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;

    let ep = compute_epistemic_summary(&idx, "lab", "claim-dose", &ReadScope::from_kbs(["lab"]))?;
    assert_eq!(ep.state, EpistemicState::Contested);
    assert_eq!(ep.contradicted_by, vec!["note-spr"]);
    Ok(())
}

#[derive(Debug, Clone)]
enum SimOp {
    Upsert {
        slot: u8,
        title_ver: u8,
        tag: String,
        target_slot: Option<u8>,
    },
    Delete {
        slot: u8,
    },
    Verify {
        slot: u8,
    },
    DuplicatePair {
        slot: u8,
        delete_second: bool,
    },
}

fn sim_op_strategy() -> impl Strategy<Value = Vec<SimOp>> {
    prop::collection::vec(
        prop_oneof![
            (0u8..5, 0u8..20, "[a-z]{3,7}", prop::option::of(0u8..5)).prop_map(
                |(slot, title_ver, tag, target_slot)| SimOp::Upsert {
                    slot,
                    title_ver,
                    tag,
                    target_slot,
                },
            ),
            (0u8..5).prop_map(|slot| SimOp::Delete { slot }),
            (0u8..5).prop_map(|slot| SimOp::Verify { slot }),
            (0u8..3, any::<bool>()).prop_map(|(slot, delete_second)| SimOp::DuplicatePair {
                slot,
                delete_second
            }),
        ],
        1..18,
    )
}

fn apply_sim_op(root: &Path, step: usize, op: SimOp) -> TestResult {
    match op {
        SimOp::Upsert {
            slot,
            title_ver,
            tag,
            target_slot,
        } => {
            let id = format!("note-{slot}");
            let mut fields = BTreeMap::new();
            let mut body = format!(
                "Version {title_ver} step {step} {}",
                "x".repeat(step + usize::from(title_ver))
            );
            if let Some(t) = target_slot.filter(|t| *t != slot) {
                fields.insert("depends_on".into(), json!([format!("note-{t}")]));
                body.push_str(&format!(" See [[note-{t}]]."));
            }
            let title = format!("Title {slot} v{title_ver}");
            let tags = [tag];
            let md = create_entry_markdown(&NewEntrySpec {
                id: &id,
                title: &title,
                entry_type: "note",
                summary: None,
                tags: &tags,
                fields: &fields,
                body: &body,
            });
            std::fs::write(root.join(format!("{id}.md")), md)?;
        }
        SimOp::Delete { slot } => {
            let _ = std::fs::remove_file(root.join(format!("note-{slot}.md")));
            let _ = std::fs::remove_file(root.join(format!("dup-note-{slot}.md")));
        }
        SimOp::Verify { slot } => {
            let id = format!("note-{slot}");
            let path = root.join(format!("{id}.md"));
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = parse_entry(&raw) {
                    let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::Entry, None)?;
                    write_meta(
                        root,
                        &id,
                        &make_verif_rec(&format!("v-{step}"), "entry", vhash, "oracle"),
                    )?;
                }
            }
        }
        SimOp::DuplicatePair {
            slot,
            delete_second,
        } => {
            let id = format!("note-{slot}");
            let empty = BTreeMap::new();
            let md1 = create_entry_markdown(&NewEntrySpec {
                id: &id,
                title: &format!("Primary {slot} s{step}"),
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "First copy.",
            });
            let md2 = create_entry_markdown(&NewEntrySpec {
                id: &id,
                title: &format!("Duplicate {slot} s{step}"),
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "Second copy.",
            });
            std::fs::write(root.join(format!("{id}.md")), md1)?;
            let dup_path = root.join(format!("dup-{id}.md"));
            if delete_second && dup_path.exists() {
                let _ = std::fs::remove_file(&dup_path);
            } else {
                std::fs::write(dup_path, md2)?;
            }
        }
    }
    Ok(())
}

/// Gives every synced file the same modification time, as a coarse filesystem clock does to
/// writes that land in one tick. The time is ahead of the clock so no file ever counts as settled.
fn pin_mtimes(dir: &Path, at: std::time::SystemTime) -> TestResult {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            pin_mtimes(&path, at)?;
        } else {
            std::fs::File::options()
                .write(true)
                .open(&path)?
                .set_modified(at)?;
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn proptest_incremental_sync_equals_fresh_rebuild(ops in sim_op_strategy()) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("sim", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml).unwrap();
        let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
        let src = KbDiskSource {
            kb_name: "sim",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        };

        let mut incremental = SqliteIndex::open_in_memory().unwrap();
        for (step, op) in ops.into_iter().enumerate() {
            apply_sim_op(root, step, op).unwrap();
            incremental.sync_kb(&src).unwrap();
        }

        let mut rebuilt = SqliteIndex::open_in_memory().unwrap();
        rebuilt.sync_kb(&src).unwrap();

        prop_assert_eq!(
            canonical_index_dump(&incremental).unwrap(),
            canonical_index_dump(&rebuilt).unwrap()
        );
    }

    #[test]
    fn proptest_incremental_sync_sees_edits_within_one_mtime_tick(ops in sim_op_strategy()) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("sim", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml).unwrap();
        let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
        let src = KbDiskSource {
            kb_name: "sim",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        };
        let tick = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);

        let mut incremental = SqliteIndex::open_in_memory().unwrap();
        for (step, op) in ops.into_iter().enumerate() {
            apply_sim_op(root, step, op).unwrap();
            pin_mtimes(root, tick).unwrap();
            incremental.sync_kb(&src).unwrap();
        }

        let mut rebuilt = SqliteIndex::open_in_memory().unwrap();
        rebuilt.sync_kb(&src).unwrap();

        prop_assert_eq!(
            canonical_index_dump(&incremental).unwrap(),
            canonical_index_dump(&rebuilt).unwrap()
        );
    }
}
