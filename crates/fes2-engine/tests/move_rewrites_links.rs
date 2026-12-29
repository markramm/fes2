//! End-to-end tests for `fes move` byte-span link rewriting: wikilinks, relative Markdown links,
//! moved file's own outgoing links, code-block preservation, `--dry-run` parity, cross-KB
//! writable vs read-only handling, change-feed attribution, and partial-failure reporting.

use fes2_engine::Engine;
use fes2_model::{
    ChangesRequest, InitRequest, InitTemplate, LintRequest, MoveRequest, Outcome, Principal,
    Request,
};
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn init_kb(dir: &Path, cache: &Path, name: &str) -> Result<Engine, Box<dyn Error>> {
    let eng = Engine::new(dir).with_cache_dir(cache);
    eng.execute(Request::Init(InitRequest {
        dir: dir.to_path_buf(),
        name: Some(name.into()),
        template: InitTemplate::Notes,
    }))?;
    Ok(eng)
}

fn seed_move_fixture(kb: &Path) -> Result<(&'static str, &'static str), Box<dyn Error>> {
    std::fs::create_dir_all(kb.join("deep/sub"))?;
    let old_body = "\
---
# keep comment
title: Old Note
type: note
---
# Heading

Paragraph. ^b1
See [peer](peer.md#p) and [deep](deep/sub/leaf.md).
";
    let peer_body = "\
---
id: peer
title: Peer
type: note
---
Links: [[old]], [[kb:old]], [[old#heading]], [[old^b1]], [[old|Alias]], [[kb:old#heading|A]].
Relative: [r](old.md) and [a](old.md#heading).
Inline code: `[[old]]` and `[r](old.md)`.
```markdown
[[old]]
[r](old.md)
```
";
    let leaf_body = "\
---
id: leaf
title: Leaf
type: note
---
From deeper: [up](../../old.md#heading) and [[old|Up]].
";
    std::fs::write(kb.join("old.md"), old_body)?;
    std::fs::write(kb.join("peer.md"), peer_body)?;
    std::fs::write(kb.join("deep/sub/leaf.md"), leaf_body)?;
    Ok((peer_body, leaf_body))
}

fn run_move(
    eng: &Engine,
    actor: &str,
    id: &str,
    new_rel_path: &str,
    dry_run: bool,
) -> Result<fes2_model::WriteOutcome, Box<dyn Error>> {
    let Outcome::Write(out) = eng.execute_as(
        &Principal::local(actor),
        Request::Move(MoveRequest {
            kb: Some("kb".into()),
            id: id.into(),
            new_rel_path: new_rel_path.into(),
            expect_hash: None,
            dry_run,
            force: true,
        }),
    )?
    else {
        return Err("expected Write".into());
    };
    Ok(out)
}

#[test]
fn move_rewrites_wikilinks_markdown_links_and_own_links_with_dry_run_and_change_feed() -> TestResult
{
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = init_kb(&kb, &cache, "kb")?;
    let (peer_body, leaf_body) = seed_move_fixture(&kb)?;

    // Prime index so initial files have no history and all entries are indexed.
    eng.execute(Request::Changes(ChangesRequest::default()))?;

    // 1. Dry-run writes nothing and previews every rewrite.
    let dry = run_move(&eng, "ochre", "old", "archive/moved.md", true)?;
    assert!(dry.dry_run && dry.changed);
    assert_eq!(dry.id, "archive/moved");
    assert_eq!(dry.path, "archive/moved.md");
    assert!(kb.join("old.md").is_file(), "dry-run must not move file");
    assert!(!kb.join("archive/moved.md").exists());
    assert_eq!(std::fs::read_to_string(kb.join("peer.md"))?, peer_body);
    assert_eq!(
        std::fs::read_to_string(kb.join("deep/sub/leaf.md"))?,
        leaf_body
    );
    assert!(!dry.link_rewrites.is_empty());

    // 2. Real move produces the exact same link_rewrites set and updates every file cleanly.
    let real = run_move(&eng, "ochre", "old", "archive/moved.md", false)?;
    assert!(!real.dry_run && real.changed);
    assert_eq!(real.id, "archive/moved");
    assert_eq!(real.link_rewrites, dry.link_rewrites);

    let moved_after = std::fs::read_to_string(kb.join("archive/moved.md"))?;
    assert!(moved_after.contains("# keep comment"));
    assert!(
        moved_after.contains("See [peer](../peer.md#p) and [deep](../deep/sub/leaf.md)."),
        "{moved_after}"
    );

    let peer_after = std::fs::read_to_string(kb.join("peer.md"))?;
    assert!(peer_after.contains(
        "Links: [[archive/moved]], [[kb:archive/moved]], [[archive/moved#heading]], [[archive/moved^b1]], [[archive/moved|Alias]], [[kb:archive/moved#heading|A]]."
    ));
    assert!(
        peer_after.contains("Relative: [r](archive/moved.md) and [a](archive/moved.md#heading).")
    );
    assert!(peer_after.contains("Inline code: `[[old]]` and `[r](old.md)`."));
    assert!(peer_after.contains("```markdown\n[[old]]\n[r](old.md)\n```"));

    let leaf_after = std::fs::read_to_string(kb.join("deep/sub/leaf.md"))?;
    assert!(
        leaf_after.contains(
            "From deeper: [up](../../archive/moved.md#heading) and [[archive/moved|Up]]."
        ),
        "{leaf_after}"
    );

    // 3. Lint is 100% clean (0 errors, 0 broken links).
    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert_eq!(lint.error_count, 0, "{lint:?}");
    assert_eq!(lint.broken_links.total, 0, "{lint:?}");

    // 4. Change feed attributes both the move and every rewritten file to the mover (`ochre`),
    //    with no bogus entry.patched or fs.removed row for the deleted old ID.
    let Outcome::Changes(ch) = eng.execute(Request::Changes(ChangesRequest::default()))? else {
        return Err("expected Changes".into());
    };
    assert_eq!(ch.changes.len(), 3, "{ch:?}");
    assert!(
        ch.changes.iter().any(|r| r.op == "entry.moved"
            && r.id.as_deref() == Some("archive/moved")
            && r.actor == "ochre"),
        "{ch:?}"
    );
    assert!(
        ch.changes.iter().any(|r| r.op == "entry.patched"
            && r.id.as_deref() == Some("peer")
            && r.actor == "ochre"),
        "{ch:?}"
    );
    assert!(
        ch.changes.iter().any(|r| r.op == "entry.patched"
            && r.id.as_deref() == Some("leaf")
            && r.actor == "ochre"),
        "{ch:?}"
    );
    assert!(
        !ch.changes.iter().any(|r| r.id.as_deref() == Some("old")),
        "deleted old id must not appear as bogus entry.patched/fs.removed: {ch:?}"
    );
    assert!(
        !ch.changes.iter().any(|r| r.actor == "external"),
        "rewritten files must not be logged as external: {ch:?}"
    );
    Ok(())
}

#[test]
fn move_with_explicit_id_rewrites_relative_links_and_preserves_id_wikilinks() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = init_kb(&kb, &cache, "kb")?;

    std::fs::create_dir_all(kb.join("notes"))?;
    std::fs::write(
        kb.join("notes/stable.md"),
        "---\nid: stable-id\ntitle: Stable\ntype: note\n---\nOut: [p](peer.md).\n",
    )?;
    std::fs::write(
        kb.join("notes/peer.md"),
        "---\nid: peer\ntitle: Peer\ntype: note\n---\nKeep [[stable-id]] and update [s](stable.md#h).\n",
    )?;
    eng.execute(Request::Lint(LintRequest::default()))?;

    let Outcome::Write(out) = eng.execute(Request::Move(MoveRequest {
        kb: Some("kb".into()),
        id: "stable-id".into(),
        new_rel_path: "archive/stable.md".into(),
        expect_hash: None,
        dry_run: false,
        force: true,
    }))?
    else {
        return Err("expected Write".into());
    };
    assert_eq!(out.id, "stable-id");
    assert_eq!(out.link_rewrites.len(), 2);

    let peer_after = std::fs::read_to_string(kb.join("notes/peer.md"))?;
    assert!(
        peer_after.contains("Keep [[stable-id]] and update [s](../archive/stable.md#h)."),
        "{peer_after}"
    );
    let moved_after = std::fs::read_to_string(kb.join("archive/stable.md"))?;
    assert!(
        moved_after.contains("Out: [p](../notes/peer.md)."),
        "{moved_after}"
    );
    Ok(())
}

#[test]
fn move_rewrites_writable_sibling_kb_and_reports_readonly_sibling_kb() -> TestResult {
    let tmp = TempDir::new()?;
    let main_kb = tmp.path().join("main");
    let sib_rw = tmp.path().join("sib_rw");
    let sib_ro = tmp.path().join("sib_ro");
    let cache = tmp.path().join("cache");

    init_kb(&main_kb, &cache, "main")?;
    init_kb(&sib_rw, &cache, "sib_rw")?;
    init_kb(&sib_ro, &cache, "sib_ro")?;

    std::fs::write(
        tmp.path().join(".fes2-library.toml"),
        "library = \"multi\"\n\n[kbs.main]\npath = \"main\"\n\n[kbs.sib_rw]\npath = \"sib_rw\"\n\n[kbs.sib_ro]\npath = \"sib_ro\"\nread_only = true\n",
    )?;
    std::fs::write(
        main_kb.join("old.md"),
        "---\ntitle: Old\ntype: note\n---\nBody.\n",
    )?;
    std::fs::write(
        sib_rw.join("ref.md"),
        "---\nid: rw-ref\ntitle: RW Ref\ntype: note\n---\nSee [[main:old#sec|Cross]].\n",
    )?;
    let ro_orig = "---\nid: ro-ref\ntitle: RO Ref\ntype: note\n---\nSee [[main:old|Locked]].\n";
    std::fs::write(sib_ro.join("ref.md"), ro_orig)?;

    let eng = Engine::new(tmp.path()).with_cache_dir(&cache);
    // Prime index, then add an unindexed file in sib_rw and an outside edit in main so we verify
    // `move` syncs sibling KBs AND preserves `external` attribution for outside edits.
    eng.execute(Request::Changes(ChangesRequest::default()))?;
    std::fs::write(
        sib_rw.join("added-later.md"),
        "---\nid: added-later\ntitle: Added Later\ntype: note\n---\nAlso [[main:old]].\n",
    )?;
    std::fs::write(
        main_kb.join("outside.md"),
        "---\nid: outside\ntitle: Outside\ntype: note\n---\nHand-written.\n",
    )?;

    let Outcome::Write(out) = eng.execute_as(
        &Principal::local("mover"),
        Request::Move(MoveRequest {
            kb: Some("main".into()),
            id: "old".into(),
            new_rel_path: "moved/new.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }),
    )?
    else {
        return Err("expected Write".into());
    };
    assert!(
        out.link_rewrites
            .iter()
            .any(|r| r.kb == "sib_rw" && r.path == "added-later.md" && r.to == "main:moved/new"),
        "unindexed sibling file must be synced and rewritten: {out:?}"
    );
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("sib_ro") && w.contains("main:old -> main:moved/new")),
        "{out:?}"
    );
    assert!(std::fs::read_to_string(sib_rw.join("ref.md"))?
        .contains("See [[main:moved/new#sec|Cross]]."));
    assert!(std::fs::read_to_string(sib_rw.join("added-later.md"))?
        .contains("Also [[main:moved/new]]."));
    assert_eq!(std::fs::read_to_string(sib_ro.join("ref.md"))?, ro_orig);

    let Outcome::Changes(ch) = eng.execute(Request::Changes(ChangesRequest::default()))? else {
        return Err("expected Changes".into());
    };
    assert!(
        ch.changes
            .iter()
            .any(|r| r.id.as_deref() == Some("outside") && r.actor == "external"),
        "pre-existing outside edit must remain external, not mover: {ch:?}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn move_partial_failure_leaves_files_intact_and_reports_already_changed_files() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = init_kb(&kb, &cache, "kb")?;

    let locked_dir = kb.join("locked");
    std::fs::create_dir_all(&locked_dir)?;
    std::fs::write(
        kb.join("old.md"),
        "---\ntitle: Old\ntype: note\n---\nBody.\n",
    )?;
    let blocked_orig = "---\nid: z-blocked\ntitle: Blocked\ntype: note\n---\nSee [[old]].\n";
    std::fs::write(locked_dir.join("blocked.md"), blocked_orig)?;
    eng.execute(Request::Lint(LintRequest::default()))?;

    // Make `locked` directory read+exec only (0555) so reading succeeds while atomic temp-file
    // creation fails during rewrite. Skip if running as root.
    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o555))?;
    let probe = std::fs::File::create(locked_dir.join(".probe"));
    if probe.is_ok() {
        let _ = std::fs::remove_file(locked_dir.join(".probe"));
        std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }

    let err = eng
        .execute(Request::Move(MoveRequest {
            kb: Some("kb".into()),
            id: "old".into(),
            new_rel_path: "archive/new.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }))
        .expect_err("expected partial failure on non-writable directory");

    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755))?;

    assert!(
        err.message.contains("files already changed:")
            && err.message.contains("kb:old.md -> archive/new.md"),
        "error must report already-changed files: {}",
        err.message
    );
    assert_eq!(
        std::fs::read_to_string(locked_dir.join("blocked.md"))?,
        blocked_orig,
        "failed file must remain intact old content, never half-rewritten"
    );
    Ok(())
}
