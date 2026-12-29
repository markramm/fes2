//! `fes move` changes only links that resolve to the moved entry, recomputes the moved note's own
//! links to images and other files, and warns about everything it leaves broken: frontmatter
//! references, the meta ledger under the old id, and files it could not read as entries.

use fes2_engine::Engine;
use fes2_model::{LintRequest, MoveRequest, Outcome, Request, WriteOutcome};
use std::error::Error;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

const SCHEMA: &str = "version: 2
name: kb
relations:
  parent: { inverse: children }
types:
  note:
    fields:
      parent: { type: ref }
      related: { type: ref_list }
  bridge:
    protocols:
      connective: { relation: joins, from: left, to: right }
    fields:
      left: { type: text }
      right: { type: text }
";

struct Fixture {
    _tmp: TempDir,
    kb: PathBuf,
    eng: Engine,
}

fn fixture(files: &[(&str, &str)]) -> Result<Fixture, Box<dyn Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(kb.join("kb.yaml"), SCHEMA)?;
    for (rel, text) in files {
        write(&kb, rel, text.as_bytes())?;
    }
    let eng = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    Ok(Fixture { _tmp: tmp, kb, eng })
}

fn write(kb: &Path, rel: &str, bytes: &[u8]) -> TestResult {
    let path = kb.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

impl Fixture {
    fn read(&self, rel: &str) -> Result<String, Box<dyn Error>> {
        Ok(std::fs::read_to_string(self.kb.join(rel))?)
    }

    fn request(&self, id: &str, dest: &str, dry_run: bool) -> Result<WriteOutcome, Box<dyn Error>> {
        let out = self.eng.execute(Request::Move(MoveRequest {
            kb: None,
            id: id.into(),
            new_rel_path: dest.into(),
            expect_hash: None,
            dry_run,
            force: true,
        }))?;
        let Outcome::Write(out) = out else {
            return Err("expected Write".into());
        };
        Ok(out)
    }

    /// Runs the dry run, then the move, and checks that both report the same.
    fn relocate(&self, id: &str, dest: &str) -> Result<WriteOutcome, Box<dyn Error>> {
        let dry = self.request(id, dest, true)?;
        let real = self.request(id, dest, false)?;
        assert_eq!(dry.link_rewrites, real.link_rewrites);
        assert_eq!(dry.warnings, real.warnings);
        Ok(real)
    }
}

fn note(id: Option<&str>, body: &str) -> String {
    let id = id.map_or(String::new(), |id| format!("id: {id}\n"));
    format!("---\n{id}title: T\ntype: note\n---\n{body}\n")
}

#[test]
fn a_link_that_resolves_to_another_entry_is_left_alone() -> TestResult {
    let reference = note(None, "See [[notes/foo]], [[kb:notes/foo#h|A]].");
    let f = fixture(&[
        ("notes/foo.md", &note(Some("explicit-x"), "Moved.")),
        ("other/thing.md", &note(Some("notes/foo"), "Owns the id.")),
        ("ref.md", &reference),
    ])?;
    let out = f.relocate("explicit-x", "arch/foo.md")?;
    assert_eq!(f.read("ref.md")?, reference);
    assert!(out.link_rewrites.is_empty(), "{out:?}");
    Ok(())
}

#[test]
fn a_rewritten_path_link_does_not_land_on_an_entry_whose_id_is_the_new_path() -> TestResult {
    let f = fixture(&[
        ("notes/foo.md", &note(Some("explicit-x"), "Moved.")),
        ("other/thing.md", &note(Some("arch/foo"), "Owns the id.")),
        ("ref.md", &note(None, "See [[notes/foo|A]].")),
    ])?;
    f.relocate("explicit-x", "arch/foo.md")?;
    assert!(f.read("ref.md")?.contains("See [[explicit-x|A]]."));
    Ok(())
}

#[test]
fn a_link_that_found_the_entry_by_its_last_path_part_follows_an_id_change() -> TestResult {
    let f = fixture(&[
        ("old.md", &note(None, "Moved.")),
        ("ref.md", &note(None, "See [[elsewhere/old#h]].")),
    ])?;
    f.relocate("old", "arch/new.md")?;
    assert!(f.read("ref.md")?.contains("See [[arch/new#h]]."));
    Ok(())
}

#[test]
fn the_moved_notes_images_and_files_keep_working() -> TestResult {
    let body = "\
![pic](../img/a.png) and [pdf](<../img/b c.pdf#page=2> \"B\") and [dir](../img/).
Nested [![alt](../img/a.png)](../img/b%20c.pdf) and ![md](peer.md) and [out](../../src/x.rs?raw=1).
Kept: ![vault](img/a.png) [gone](nowhere.pdf) [web](https://x.org/a.png) [top](/img/a.png) `![c](../img/a.png)`";
    let f = fixture(&[
        ("img/a.png", "png"),
        ("img/b c.pdf", "pdf"),
        ("notes/peer.md", &note(None, "Peer.")),
        ("notes/old.md", &note(None, body)),
    ])?;
    f.relocate("notes/old", "archive/deep/new.md")?;
    let expected = "\
![pic](../../img/a.png) and [pdf](<../../img/b c.pdf#page=2> \"B\") and [dir](../../img/).
Nested [![alt](../../img/a.png)](../../img/b%20c.pdf) and ![md](../../notes/peer.md) and [out](../../../src/x.rs?raw=1).
Kept: ![vault](img/a.png) [gone](nowhere.pdf) [web](https://x.org/a.png) [top](/img/a.png) `![c](../img/a.png)`";
    assert_eq!(f.read("archive/deep/new.md")?, note(None, expected));
    Ok(())
}

#[test]
fn an_embedded_asset_found_beside_the_moved_note_is_reported() -> TestResult {
    let f = fixture(&[
        ("notes/pic.png", "png"),
        ("assets/ok.png", "png"),
        (
            "notes/old.md",
            &note(None, "![[pic.png]] ![[assets/ok.png]]"),
        ),
    ])?;
    let out = f.relocate("notes/old", "archive/new.md")?;
    let hits: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| w.contains("pic.png"))
        .collect();
    assert_eq!(hits.len(), 1, "{out:?}");
    assert!(!out.warnings.iter().any(|w| w.contains("ok.png")));
    Ok(())
}

#[test]
fn frontmatter_references_to_a_changed_id_are_listed() -> TestResult {
    let child = "---\ntitle: C\ntype: note\nparent: notes/old\nrelated: [notes/old, keep]\nlinks:\n  - { target: notes/old, relation: cites }\n---\nBody.\n";
    let bridge = "---\ntitle: B\ntype: bridge\nleft: notes/old\nright: keep\n---\nBody.\n";
    let f = fixture(&[
        ("notes/old.md", &note(None, "Moved.")),
        ("keep.md", &note(None, "Kept.")),
        ("child.md", child),
        ("bridge.md", bridge),
    ])?;
    let out = f.relocate("notes/old", "archive/new.md")?;
    assert_eq!(f.read("child.md")?, child);
    let warning = out
        .warnings
        .iter()
        .find(|w| w.contains("frontmatter"))
        .ok_or("no frontmatter warning")?;
    for part in [
        "kb:child.md (parent)",
        "kb:child.md (related)",
        "kb:child.md (cites)",
        "kb:bridge.md (joins)",
    ] {
        assert!(warning.contains(part), "missing {part}: {warning}");
    }
    let Outcome::Lint(lint) = f.eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert!(lint.error_count >= 3, "{lint:?}");
    Ok(())
}

#[test]
fn frontmatter_references_that_still_resolve_are_not_listed() -> TestResult {
    let child = "---\ntitle: C\ntype: note\nparent: stable\n---\nBody.\n";
    let f = fixture(&[
        ("notes/s.md", &note(Some("stable"), "Moved.")),
        ("child.md", child),
    ])?;
    let out = f.relocate("stable", "archive/s.md")?;
    assert!(out.warnings.is_empty(), "{out:?}");
    Ok(())
}

#[test]
fn a_meta_ledger_left_under_the_old_id_is_reported() -> TestResult {
    let record = "{\"id\":\"r1\",\"ts\":\"2026-01-01T00:00:00Z\",\"author\":\"a\",\"kind\":\"worklog\",\"target\":\"entry\",\"note\":\"n\"}\n";
    let f = fixture(&[
        ("notes/old.md", &note(None, "Moved.")),
        ("notes/fixed.md", &note(Some("fixed"), "Moved.")),
        (".kb/meta/notes%2Fold.jsonl", record),
        (".kb/meta/fixed.jsonl", record),
    ])?;
    let same_id = f.relocate("fixed", "archive/fixed.md")?;
    assert!(same_id.warnings.is_empty(), "{same_id:?}");

    let out = f.relocate("notes/old", "archive/new.md")?;
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains(".kb/meta/notes%2Fold.jsonl") && w.contains("id: notes/old")),
        "{out:?}"
    );
    assert_eq!(f.read(".kb/meta/notes%2Fold.jsonl")?, record);
    Ok(())
}

#[test]
fn a_linking_file_that_is_not_a_readable_entry_is_reported() -> TestResult {
    let f = fixture(&[
        ("old.md", &note(None, "Moved.")),
        ("broken.md", "---\ntitle: [unclosed\n---\nSee [[old]].\n"),
        ("unrelated.md", "---\ntitle: [unclosed\n---\nNothing.\n"),
    ])?;
    write(
        &f.kb,
        "latin1.md",
        b"---\ntitle: L\n---\nCaf\xe9 [o](old.md).\n",
    )?;
    let out = f.relocate("old", "arch/new.md")?;
    for rel in ["kb:broken.md", "kb:latin1.md"] {
        assert!(
            out.warnings.iter().any(|w| w.contains(rel)),
            "missing {rel}: {out:?}"
        );
    }
    assert!(!out.warnings.iter().any(|w| w.contains("unrelated.md")));
    assert!(f.read("broken.md")?.contains("[[old]]"));
    Ok(())
}

#[test]
fn a_file_that_shares_its_id_with_another_has_its_links_rewritten_too() -> TestResult {
    let f = fixture(&[
        ("old.md", &note(None, "Moved.")),
        ("a.md", &note(Some("dup"), "See [[old]].")),
        ("b.md", &note(Some("dup"), "See [[old]].")),
    ])?;
    f.relocate("old", "arch/new.md")?;
    for rel in ["a.md", "b.md"] {
        assert!(f.read(rel)?.contains("See [[arch/new]]."), "{rel}");
    }
    Ok(())
}
