use chrono::Utc;
use fes2_index::{
    canonical_index_dump, compute_epistemic_summary, FtsSearchBackend, KbDiskSource, SearchBackend,
    SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EntryId, EpistemicState, InitTemplate, KbSchema, MetaAnchorTarget,
    MetaKind, MetaRecord, PatchOp, QueryRequest,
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
        &MetaRecord {
            id: "v1".into(),
            ts: Utc::now(),
            author: "lab-bot".into(),
            kind: MetaKind::Verification,
            target: "block:^ic50".into(),
            quote: None,
            value_hash: Some(vhash),
            source_ref: Some("plate-run-04.csv".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            note: "Confirmed 10nM IC50.".into(),
        },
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
    idx.sync_kb(&src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "lab", "claim-dose")?.state,
        EpistemicState::Verified
    );

    // Edit verified block -> claim goes Stale and synthesis goes Compromised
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
        compute_epistemic_summary(&idx, "lab", "claim-dose")?.state,
        EpistemicState::Stale
    );
    let compromised_syn = compute_epistemic_summary(&idx, "lab", "syn-lead-selection")?;
    assert_eq!(compromised_syn.state, EpistemicState::Compromised);
    assert_eq!(compromised_syn.compromised_premises[0].id, "claim-dose");

    let q_out = FtsSearchBackend.execute_query(
        &idx,
        "test-lib",
        &["lab".into()],
        &QueryRequest {
            kbs: vec!["lab".into()],
            text: None,
            entry_type: None,
            tag: None,
            where_clauses: Vec::new(),
            epistemic_filter: Some(EpistemicState::Compromised),
            group_by: Some("epistemic".into()),
            limit: 20,
            offset: 0,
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

    let ep = compute_epistemic_summary(&idx, "lab", "claim-dose")?;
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
    },
    Delete {
        slot: u8,
    },
    Sweep {
        slot: u8,
    },
}

fn sim_op_strategy() -> impl Strategy<Value = Vec<SimOp>> {
    prop::collection::vec(
        prop_oneof![
            (0u8..5, 0u8..20, "[a-z]{3,7}").prop_map(|(slot, title_ver, tag)| SimOp::Upsert {
                slot,
                title_ver,
                tag,
            }),
            (0u8..5).prop_map(|slot| SimOp::Delete { slot }),
            (0u8..5).prop_map(|slot| SimOp::Sweep { slot }),
        ],
        1..18,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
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
            match op {
                SimOp::Upsert { slot, title_ver, tag } => {
                    let id = format!("note-{slot}");
                    let path = root.join(format!("{id}.md"));
                    let body = format!("Version {title_ver} step {step} {}", "x".repeat(step + usize::from(title_ver)));
                    let title = format!("Title {slot} v{title_ver}");
                    let tags = [tag];
                    let empty_fields = BTreeMap::new();
                    let md = create_entry_markdown(&NewEntrySpec {
                        id: &id,
                        title: &title,
                        entry_type: "note",
                        summary: None,
                        tags: &tags,
                        fields: &empty_fields,
                        body: &body,
                    });
                    std::fs::write(path, md).unwrap();
                }
                SimOp::Delete { slot } => {
                    let path = root.join(format!("note-{slot}.md"));
                    let _ = std::fs::remove_file(path);
                }
                SimOp::Sweep { slot } => {
                    let id = format!("note-{slot}");
                    if root.join(format!("{id}.md")).exists() {
                        write_meta(
                            root,
                            &id,
                            &MetaRecord {
                                id: format!("sw-{step}"),
                                ts: Utc::now(),
                                author: "sim".into(),
                                kind: MetaKind::Sweep,
                                target: "entry".into(),
                                quote: None,
                                value_hash: None,
                                source_ref: None,
                                scope: Some("archive-a".into()),
                                verdict: Some("negative".into()),
                                resolved: false,
                                note: format!("step {step}"),
                            },
                        ).unwrap();
                    }
                }
            }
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
