#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, LintRequest, LintSeverity, OrientRequest, Outcome, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

fn create_note(
    engine: &Engine,
    id: &str,
    title: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".to_owned(),
            id: Some(id.to_owned()),
            title: title.to_owned(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: body.to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

#[test]
fn missing_heading_on_source_file_records_left_out_diagnostic() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    std::fs::write(
        kb_dir.join("docs/guide.md"),
        "# Guide\n\n## Present Section\n\nReal content.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/extra.md"),
        "# Extra\n\n## Other\n\nFallback content without target heading.\n",
    )
    .unwrap();

    let yaml = r#"version: 2
name: diagkb
types:
  note:
    fields: {}
orient_profiles:
  reader:
    budget_words: 1000
    sections:
      - name: found_sec
        source: file
        path: "docs/guide.md#Present Section"
      - name: missing_hash_sec
        source: file
        path: "docs/guide.md#NoSuchHeading"
      - name: missing_explicit_sec
        source: file
        path: "docs/guide.md"
        heading: "MissingExplicit"
      - name: missing_glob_sec
        source: file
        path: "docs/absent.md"
        fallback_glob: "docs/extra.md"
        heading: "WantedHeading"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "n-1", "Note One", BTreeMap::new(), "Focal body.");

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("reader".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };

    assert_eq!(out.sections["found_sec"].len(), 1);
    assert!(!out.sections.contains_key("missing_hash_sec"));
    assert!(!out.sections.contains_key("missing_explicit_sec"));
    assert!(!out.sections.contains_key("missing_glob_sec"));

    assert!(
        out.left_out.iter().any(|l| l.section == "missing_hash_sec"
            && l.id == "diagkb:docs/guide.md#NoSuchHeading"
            && l.reason.contains("NoSuchHeading")
            && l.reason.contains("docs/guide.md")),
        "left_out={:?}",
        out.left_out
    );
    assert!(
        out.left_out
            .iter()
            .any(|l| l.section == "missing_explicit_sec"
                && l.id == "diagkb:docs/guide.md#MissingExplicit"
                && l.reason.contains("MissingExplicit")),
        "left_out={:?}",
        out.left_out
    );
    assert!(
        out.left_out.iter().any(|l| l.section == "missing_glob_sec"
            && l.id == "diagkb:docs/extra.md#WantedHeading"
            && l.reason.contains("docs/extra.md")),
        "left_out={:?}",
        out.left_out
    );
}

fn write_lint_orient_schema(kb_dir: &Path, extra_sections: &str) {
    let yaml = format!(
        r#"version: 2
name: lintkb
types:
  note:
    fields:
      track: {{ type: text }}
orient_profiles:
  clean_profile:
    budget_words: 800
    sections:
      - name: ok_file
        source: file
        path: "docs/style.md#Tone"
      - name: ok_interpolated
        source: file
        path: "docs/{{track}}/map.md#Rules"
      - name: ok_glob
        source: file
        path: "docs/missing.md"
        fallback_glob: "docs/*.md"
  unsafe_profile:
    budget_words: 800
    sections:
{extra_sections}
"#
    );
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
}

#[test]
fn static_lint_flags_invalid_orient_source_file_paths_without_breaking_runtime_guard() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let outside_dir = tmp.path().join("outside");
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(
        kb_dir.join("docs/style.md"),
        "# Style\n\n## Tone\n\nClean.\n",
    )
    .unwrap();
    std::fs::write(outside_dir.join("secret.md"), "# Secret\n").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside_dir.join("secret.md"),
        kb_dir.join("docs/escape-link.md"),
    )
    .unwrap();

    let extra = concat!(
        "      - name: parent_escape\n",
        "        source: file\n",
        "        path: \"../outside/secret.md#Secret\"\n",
        "      - name: abs_escape\n",
        "        source: file\n",
        "        path: \"/etc/hosts\"\n",
        "      - name: glob_escape\n",
        "        source: file\n",
        "        path: \"docs/style.md\"\n",
        "        fallback_glob: \"../outside/*.md\"\n",
        "      - name: empty_before_hash\n",
        "        source: file\n",
        "        path: \"#OnlyHeading\"\n",
        "      - name: symlink_escape\n",
        "        source: file\n",
        "        path: \"docs/escape-link.md\"\n",
    );
    write_lint_orient_schema(&kb_dir, extra);

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(
        &engine,
        "n-1",
        "Lint Note",
        BTreeMap::from([("track".into(), json!("editorial"))]),
        "Body.",
    );

    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["outside_kb_root".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    assert_eq!(lint.error_count, 0, "findings={:?}", lint.findings);
    let expected_sections = if cfg!(unix) {
        vec![
            "parent_escape",
            "abs_escape",
            "glob_escape",
            "empty_before_hash",
            "symlink_escape",
        ]
    } else {
        vec![
            "parent_escape",
            "abs_escape",
            "glob_escape",
            "empty_before_hash",
        ]
    };
    assert_eq!(
        lint.findings.len(),
        expected_sections.len(),
        "findings={:?}",
        lint.findings
    );
    for sec in expected_sections {
        assert!(
            lint.findings.iter().any(|f| {
                f.severity == LintSeverity::Warning
                    && f.rule == "outside_kb_root"
                    && f.path == "kb.yaml"
                    && f.message.contains("unsafe_profile")
                    && f.message.contains(sec)
                    && f.hint.is_some()
            }),
            "missing warning for '{sec}' in {:?}",
            lint.findings
        );
    }
    assert!(
        lint.findings
            .iter()
            .all(|f| !f.message.contains("clean_profile")),
        "clean_profile should not trigger warnings: {:?}",
        lint.findings
    );

    // min_severity=error filters out static warning findings cleanly.
    let Outcome::Lint(err_only) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["outside_kb_root".to_owned()],
            min_severity: Some("error".to_owned()),
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(err_only.findings.is_empty());

    // Runtime orient enforcement still rejects escaping paths with OUTSIDE_KB_ROOT.
    let runtime_err = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("unsafe_profile".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(runtime_err.code, ErrorCode::OutsideKbRoot);
}

#[test]
fn cold_copy_retains_subtitle_only_when_present_and_strips_all_other_fields() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: cold
types:
  note:
    fields:
      subtitle: { type: text }
      status: { type: text }
      author: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(
        &engine,
        "with-sub",
        "Article Headline",
        BTreeMap::from([
            ("subtitle".into(), json!("Article Deck")),
            ("status".into(), json!("revising")),
            ("author".into(), json!("hidden-author")),
        ]),
        "Cold body text.",
    );
    create_note(
        &engine,
        "no-sub",
        "Plain Headline",
        BTreeMap::from([
            ("status".into(), json!("revising")),
            ("author".into(), json!("hidden-author")),
        ]),
        "Plain body text.",
    );

    let Outcome::Orient(with_sub) = engine
        .execute(Request::Orient(OrientRequest {
            id: Some("with-sub".into()),
            cold_copy: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal1 = with_sub.focal_entry.unwrap();
    assert_eq!(focal1.title, "Article Headline");
    assert_eq!(focal1.fields.len(), 1);
    assert_eq!(focal1.fields.get("subtitle"), Some(&json!("Article Deck")));

    let Outcome::Orient(no_sub) = engine
        .execute(Request::Orient(OrientRequest {
            id: Some("no-sub".into()),
            cold_copy: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal2 = no_sub.focal_entry.unwrap();
    assert_eq!(focal2.title, "Plain Headline");
    assert!(focal2.fields.is_empty());
}
