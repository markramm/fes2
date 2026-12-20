#![allow(clippy::unwrap_used)]

use fes2_model::{
    EntryProjection, EpistemicState, EpistemicSummary, LeftOutItem, OrientOutcome, Outcome,
};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::render::render_outcome;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env("FES2_CACHE_DIR", cache_dir)
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write_orient_text_schema(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("guides")).unwrap();
    let yaml = r#"version: 2
name: desk
relations:
  parent: { inverse: children }
types:
  epic:
    fields:
      status: { type: text }
      owner: { type: text }
      secret_note: { type: text }
  draft:
    fields:
      subtitle: { type: text }
      status: { type: text }
      priority: { type: text }
      parent: { type: ref, target_types: [epic], inverse: children }
      author_secret: { type: text }
orient_profiles:
  editor:
    budget_words: 1500
    sections:
      - name: focal
        source: entry
        id: "{id}"
        keep: [id, title, subtitle, status, priority]
      - name: parent_epic
        source: entry
        id: "{parent}"
        keep: [id, status, owner]
      - name: peers
        source: siblings
        from: parent
        max: 1
        keep: [id, status, priority]
      - name: missing_guide_section
        source: file
        path: "guides/style.md#NonexistentHeading"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("guides/style.md"),
        "# Style Guide\n\n## Voice\n\nKeep sentences crisp.\n",
    )
    .unwrap();
}

fn seed_orient_text_kb(kb_dir: &Path, cache_dir: &Path) {
    write_orient_text_schema(kb_dir);

    let cmds: &[&[&str]] = &[
        &[
            "create",
            "-t",
            "epic",
            "--id",
            "ep-1",
            "--title",
            "Series One",
            "-f",
            "status=active",
            "-f",
            "owner=desk-lead",
            "-f",
            "secret_note=must-stay-hidden",
        ],
        &[
            "create",
            "-t",
            "draft",
            "--id",
            "d-1",
            "--title",
            "Harbor Transit Audit",
            "-f",
            "subtitle=How commuter ferries missed winter targets",
            "-f",
            "status=revising",
            "-f",
            "priority=high",
            "-f",
            "parent=ep-1",
            "-f",
            "author_secret=reporter-redacted",
            "--body",
            "Opening paragraph of the cold manuscript.",
        ],
        &[
            "create",
            "-t",
            "draft",
            "--id",
            "d-2",
            "--title",
            "Peer Draft Two",
            "-f",
            "status=review",
            "-f",
            "priority=medium",
            "-f",
            "parent=ep-1",
        ],
        &[
            "create",
            "-t",
            "draft",
            "--id",
            "d-3",
            "--title",
            "Peer Draft Three",
            "-f",
            "status=queued",
            "-f",
            "priority=low",
            "-f",
            "parent=ep-1",
        ],
        &[
            "meta",
            "log",
            "d-1",
            "--kind",
            "review",
            "--note",
            "Private editor critique never for cold copy",
        ],
    ];
    for args in cmds {
        let (code, _, err) = run_fes(kb_dir, cache_dir, args);
        assert_eq!(code, 0, "seed failed for {args:?}: {err}");
    }
}

#[test]
fn orient_text_renders_focal_and_linked_keep_fields_and_itemized_left_out() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_orient_text_kb(&kb_dir, &cache_dir);

    let (code, txt, err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "editor", "d-1", "--format", "text"],
    );
    assert_eq!(code, 0, "stderr: {err}");

    // Focal keep fields appear cleanly right under focal header; dropped fields do not leak.
    assert!(txt.contains("fields:\n"), "txt:\n{txt}");
    assert!(txt.contains("  status=revising"), "txt:\n{txt}");
    assert!(txt.contains("  priority=high"), "txt:\n{txt}");
    assert!(
        txt.contains("  subtitle=How commuter ferries missed winter targets"),
        "txt:\n{txt}"
    );
    assert!(
        !txt.contains("reporter-redacted"),
        "non-keep focal field leaked:\n{txt}"
    );

    // Linked section keep fields render compactly; non-keep fields stay filtered out.
    assert!(
        txt.contains("fields: owner=desk-lead, status=active"),
        "missing parent_epic keep fields:\n{txt}"
    );
    assert!(
        !txt.contains("must-stay-hidden"),
        "non-keep linked field leaked:\n{txt}"
    );
    assert!(
        txt.contains("fields: priority=medium, status=review"),
        "missing peers keep fields:\n{txt}"
    );

    // Itemized left_out names both the capped sibling and the missing #heading file target.
    assert!(txt.contains("left_out (2):"), "txt:\n{txt}");
    assert!(
        txt.contains("- [peers] desk:d-3: exceeded 1-item section max"),
        "txt:\n{txt}"
    );
    assert!(
        txt.contains(
            "- [missing_guide_section] desk:guides/style.md#NonexistentHeading: heading 'NonexistentHeading' not found in file 'guides/style.md'"
        ),
        "txt:\n{txt}"
    );
}

#[test]
fn orient_cold_copy_preserves_title_and_subtitle_with_zero_metadata_leak() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_orient_text_kb(&kb_dir, &cache_dir);

    let (code, cc_txt, err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "editor", "d-1", "--cold-copy", "--format", "text"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        cc_txt.starts_with("# Harbor Transit Audit\nHow commuter ferries missed winter targets\n\nOpening paragraph of the cold manuscript."),
        "unexpected cold-copy text:\n{cc_txt}"
    );
    for forbidden in [
        "library:",
        "profile:",
        "Focal Entry",
        "revising",
        "priority",
        "reporter-redacted",
        "Private editor critique",
        "ep-1",
        "desk-lead",
        "Peer Draft",
        "left_out",
    ] {
        assert!(
            !cc_txt.contains(forbidden),
            "cold-copy text leaked '{forbidden}':\n{cc_txt}"
        );
    }

    let (j_code, j_out, j_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "editor", "d-1", "--cold-copy", "--json"],
    );
    assert_eq!(j_code, 0, "stderr: {j_err}");
    let jv: Value = serde_json::from_str(&j_out).unwrap();
    assert_eq!(jv["cold_copy"], true);
    assert_eq!(jv["focal_entry"]["title"], "Harbor Transit Audit");
    assert_eq!(
        jv["focal_entry"]["fields"],
        json!({"subtitle": "How commuter ferries missed winter targets"})
    );
    assert!(jv["focal_entry"].get("meta_tail").is_none());
    assert!(jv.get("sections").is_none());

    // When the body already begins with `# <title>`, cold-copy does not duplicate the heading.
    let (c2, _, e2) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "draft",
            "--id",
            "d-heading",
            "--title",
            "Already Headed",
            "-f",
            "subtitle=Clean deck line",
            "--body",
            "# Already Headed\n\nBody starts below.",
        ],
    );
    assert_eq!(c2, 0, "stderr: {e2}");
    let (h_code, h_txt, h_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editor",
            "d-heading",
            "--cold-copy",
            "--format",
            "text",
        ],
    );
    assert_eq!(h_code, 0, "stderr: {h_err}");
    assert_eq!(
        h_txt.matches("# Already Headed").count(),
        1,
        "txt:\n{h_txt}"
    );
    assert!(h_txt.contains("Clean deck line"), "txt:\n{h_txt}");
    assert!(h_txt.contains("Body starts below."), "txt:\n{h_txt}");
}

#[test]
fn no_arg_orient_text_summarizes_large_schemas_compactly() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("lib");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();

    let mut kb_entries = String::from("library = \"wide\"\n[kbs]\n");
    for kb_idx in 1..=3 {
        let kb_name = format!("kb{kb_idx}");
        let kb_dir = root.join(&kb_name);
        std::fs::create_dir_all(&kb_dir).unwrap();
        kb_entries.push_str(&format!("{kb_name} = \"{kb_name}\"\n"));

        let mut yaml = format!("version: 2\nname: {kb_name}\ntypes:\n");
        for t_idx in 1..=3 {
            yaml.push_str(&format!("  record_{t_idx}:\n    fields:\n"));
            for f_idx in 1..=12 {
                yaml.push_str(&format!(
                    "      field_{f_idx:02}: {{ type: select, options: [alpha_option_one, beta_option_two, gamma_option_three, delta_option_four] }}\n"
                ));
            }
        }
        std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    }
    std::fs::write(root.join(".fes2-library.toml"), kb_entries).unwrap();

    let (code, txt, err) = run_fes(&root, &cache_dir, &["orient", "--format", "text"]);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        txt.contains("(+6 more; run 'fes schema' for full field catalog)"),
        "expected capped field summary hint:\n{txt}"
    );
    assert!(
        !txt.contains("alpha_option_one"),
        "verbose enum options should stay in 'fes schema', not no-arg orient:\n{txt}"
    );
    assert!(
        txt.len() < 3000,
        "no-arg orient text should remain compact, got {} bytes:\n{txt}",
        txt.len()
    );
}

#[test]
fn orient_text_caps_huge_left_out_list_at_fifteen_items() {
    let mut left_out = Vec::new();
    for i in 1..=20 {
        left_out.push(LeftOutItem {
            section: "peers".to_owned(),
            id: format!("kb:item-{i:02}"),
            reason: "exceeded budget".to_owned(),
        });
    }
    let outcome = OrientOutcome {
        library: "demo".to_owned(),
        profile: Some("worker".to_owned()),
        focal_entry: Some(EntryProjection {
            library: "demo".to_owned(),
            entry_ref: "kb:root".to_owned(),
            kb: "kb".to_owned(),
            id: "root".to_owned(),
            title: "Root".to_owned(),
            entry_type: "note".to_owned(),
            path: "notes/root.md".to_owned(),
            content_hash: "h".to_owned(),
            frontmatter_hash: "fh".to_owned(),
            body_hash: "bh".to_owned(),
            frontmatter_lines: (1, 3),
            body_lines: (4, 5),
            fields: BTreeMap::new(),
            epistemic: EpistemicSummary {
                state: EpistemicState::Unverified,
                verified_anchors: 0,
                stale_anchors: 0,
                negative_sweeps: 0,
                open_challenges: 0,
                supported_by: Vec::new(),
                contradicted_by: Vec::new(),
                compromised_premises: Vec::new(),
            },
            spans: Vec::new(),
            outline: None,
            body: "Body.".to_owned(),
            body_truncated: false,
            meta_tail: Vec::new(),
            meta_tail_omitted: BTreeMap::new(),
            omitted: Vec::new(),
            from_index: false,
            warnings: Vec::new(),
            meta_fields: None,
            kb_meta: None,
            meta_field_stale: Vec::new(),
            meta_field_orphaned: Vec::new(),
        }),
        left_out,
        ..OrientOutcome::default()
    };

    let txt = render_outcome(&Outcome::Orient(Box::new(outcome)), OutputFormat::Text);
    assert!(txt.contains("left_out (20):"), "txt:\n{txt}");
    assert!(
        txt.contains("- [peers] kb:item-01: exceeded budget"),
        "txt:\n{txt}"
    );
    assert!(
        txt.contains("- [peers] kb:item-15: exceeded budget"),
        "txt:\n{txt}"
    );
    assert!(!txt.contains("kb:item-16"), "should cap at 15:\n{txt}");
    assert!(txt.contains("... (+5 more)"), "txt:\n{txt}");
}
