"""Comprehensive unit tests for standalone scripts/fes2-legacy-tools.py."""

from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "fes2-legacy-tools.py"


def run_tool(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


class TestPinIds(unittest.TestCase):
    def test_pin_ids_preserves_bom_crlf_comments_and_rewrites_case_folded_wikilinks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            src = root / "kb-src"
            out = root / "kb-out"
            (src / "notes").mkdir(parents=True)
            (src / "datasets").mkdir(parents=True)
            (src / "kb.yaml").write_text(
                "version: 1\nname: demo\nignore_globs:\n  - \"datasets/**\"\n",
                encoding="utf-8",
            )
            # Ignored file must stay untouched
            (src / "datasets" / "raw.md").write_text(
                "---\nid: [unclosed\n---\n[[MixedCase-Target]]\n", encoding="utf-8"
            )
            # BOM + CRLF + comment + empty/null id + mixed-case filename
            (src / "notes" / "MixedCase-Target.md").write_bytes(
                b"\xef\xbb\xbf---\r\n# Keep header comment\r\nid: null # empty\r\ntitle: Mixed Target\r\ntype: note\r\n---\r\n\r\nTarget body.\r\n"
            )
            # Plain markdown with no frontmatter + BOM
            (src / "notes" / "PlainDoc.md").write_bytes(
                b"\xef\xbb\xbf# Plain Doc\r\n\r\nBody without frontmatter.\r\n"
            )
            # Existing ID with mixed-case wikilinks + code spans/fences that must NOT be rewritten
            (src / "notes" / "referrer.md").write_text(
                (
                    "---\n"
                    "id: referrer\n"
                    "title: Referrer\n"
                    "type: note\n"
                    "---\n\n"
                    "Direct [[MixedCase-Target]], alias [[MixedCase-Target|My Label]],\n"
                    "heading [[MixedCase-Target#Details]], block [[MixedCase-Target^b1]],\n"
                    "path [[notes/MixedCase-Target]], plain [[PlainDoc]].\n"
                    "Inline code `[[MixedCase-Target]]` stays untouched.\n"
                    "```markdown\n"
                    "[[MixedCase-Target]] inside fence stays untouched.\n"
                    "```\n"
                    "~~~\n"
                    "[[PlainDoc]] inside tilde fence stays untouched.\n"
                    "~~~\n"
                ),
                encoding="utf-8",
            )

            # Dry run previews diffs without touching disk
            dry = run_tool("pin-ids", str(src), "--dry-run", "--json")
            self.assertEqual(dry.returncode, 0, dry.stderr)
            dry_data = json.loads(dry.stdout)
            self.assertTrue(dry_data["dry_run"])
            self.assertEqual(dry_data["ids_pinned"], 2)
            self.assertEqual(dry_data["ids_preserved"], 1)
            self.assertEqual(dry_data["links_rewritten"], 6)
            self.assertFalse(out.exists())

            # Materialize --out
            res = run_tool("pin-ids", str(src), "--out", str(out), "--json")
            self.assertEqual(res.returncode, 0, res.stderr)
            data = json.loads(res.stdout)
            self.assertEqual(data["ids_pinned"], 2)
            self.assertEqual(data["links_rewritten"], 6)

            target_bytes = (out / "notes" / "MixedCase-Target.md").read_bytes()
            self.assertTrue(target_bytes.startswith(b"\xef\xbb\xbf"))
            target_text = target_bytes[3:].decode("utf-8")
            self.assertIn("# Keep header comment\r\n", target_text)
            self.assertIn("id: mixedcase-target\r\n", target_text)
            self.assertNotIn("\n", target_text.replace("\r\n", ""))

            plain_bytes = (out / "notes" / "PlainDoc.md").read_bytes()
            self.assertTrue(plain_bytes.startswith(b"\xef\xbb\xbf"))
            self.assertIn("id: plaindoc\r\n", plain_bytes[3:].decode("utf-8"))

            ref_text = (out / "notes" / "referrer.md").read_text(encoding="utf-8")
            self.assertIn("Direct [[mixedcase-target]]", ref_text)
            self.assertIn("alias [[mixedcase-target|My Label]]", ref_text)
            self.assertIn("heading [[mixedcase-target#Details]]", ref_text)
            self.assertIn("block [[mixedcase-target^b1]]", ref_text)
            self.assertIn("path [[mixedcase-target]]", ref_text)
            self.assertIn("plain [[plaindoc]]", ref_text)
            self.assertIn("Inline code `[[MixedCase-Target]]` stays untouched.", ref_text)
            self.assertIn("[[MixedCase-Target]] inside fence stays untouched.", ref_text)
            self.assertIn("[[PlainDoc]] inside tilde fence stays untouched.", ref_text)

            # Ignored file preserved verbatim
            self.assertEqual(
                (out / "datasets" / "raw.md").read_text(encoding="utf-8"),
                "---\nid: [unclosed\n---\n[[MixedCase-Target]]\n",
            )

            # Second run is a clean idempotent no-op
            res2 = run_tool("pin-ids", str(out), "--in-place", "--json")
            self.assertEqual(res2.returncode, 0, res2.stderr)
            data2 = json.loads(res2.stdout)
            self.assertEqual(data2["ids_pinned"], 0)
            self.assertEqual(data2["ids_preserved"], 3)
            self.assertEqual(data2["links_rewritten"], 0)
            self.assertEqual(data2["files_changed"], 0)

    def test_pin_ids_strategies_and_collision_avoidance(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            src = root / "kb"
            (src / "sub").mkdir(parents=True)
            (src / "other").mkdir(parents=True)
            (src / "sub" / "foo.md").write_text(
                "---\ntitle: Shared Title\ntype: note\n---\nSub.\n", encoding="utf-8"
            )
            (src / "other" / "foo.md").write_text(
                "---\ntitle: Beta Memo\ntype: note\n---\nOther.\n", encoding="utf-8"
            )
            (src / "existing.md").write_text(
                "---\nid: shared-title\ntitle: Existing Owner\ntype: note\n---\nExisting.\n",
                encoding="utf-8",
            )

            # title-slug avoids colliding with existing `shared-title`
            ts = run_tool(
                "pin-ids", str(src), "--id-strategy", "title-slug", "--dry-run", "--json"
            )
            self.assertEqual(ts.returncode, 0, ts.stderr)
            ts_data = json.loads(ts.stdout)
            pinned_by_path = {c["path"]: c["pinned_id"] for c in ts_data["id_changes"]}
            self.assertEqual(pinned_by_path["sub/foo.md"], "shared-title-2")
            self.assertEqual(pinned_by_path["other/foo.md"], "beta-memo")

            # path strategy matches ADR-0042 path-derived IDs with zero id_changes
            out_path = root / "out-path"
            ps = run_tool(
                "pin-ids", str(src), "--id-strategy", "path", "--out", str(out_path), "--json"
            )
            self.assertEqual(ps.returncode, 0, ps.stderr)
            ps_data = json.loads(ps.stdout)
            self.assertEqual(ps_data["ids_pinned"], 2)
            self.assertEqual(ps_data["id_changes"], [])
            self.assertIn("id: sub/foo\n", (out_path / "sub" / "foo.md").read_text("utf-8"))
            self.assertIn("id: other/foo\n", (out_path / "other" / "foo.md").read_text("utf-8"))

            # stem strategy falls back to rel path when two files share stem `foo`
            out_stem = root / "out-stem"
            st = run_tool(
                "pin-ids", str(src), "--id-strategy", "stem", "--out", str(out_stem), "--json"
            )
            self.assertEqual(st.returncode, 0, st.stderr)
            self.assertIn("id: foo\n", (out_stem / "other" / "foo.md").read_text("utf-8"))
            self.assertIn("id: sub/foo\n", (out_stem / "sub" / "foo.md").read_text("utf-8"))

    def test_path_strategy_pins_the_id_fes_reads_and_leaves_readmes_alone(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = pathlib.Path(tmp) / "kb"
            out = pathlib.Path(tmp) / "out"
            readme = "---\ntitle: About\n---\nNot an entry.\n"
            files = {
                "Mixed-Case.md": "Mixed-Case",
                "Notes/My_Note.md": "Notes/My_Note",
                "Notes/Two Words.md": "Notes/two-words",
                "Notes/Foo#bar.md": "Notes/foo-bar",
                "@tag.md": "'@tag'",
                "True.md": "'True'",
            }
            for rel in files:
                (src / rel).parent.mkdir(parents=True, exist_ok=True)
                (src / rel).write_text("---\ntitle: T\n---\nBody.\n", encoding="utf-8")
            (src / "Notes" / "ReadMe.md").write_text(readme, encoding="utf-8")
            res = run_tool("pin-ids", str(src), "--id-strategy", "path", "--out", str(out), "--json")
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(json.loads(res.stdout)["ids_pinned"], len(files))
            for rel, pinned in files.items():
                self.assertIn(f"id: {pinned}\n", (out / rel).read_text("utf-8"))
            self.assertEqual((out / "Notes" / "ReadMe.md").read_text("utf-8"), readme)

    def test_pin_ids_refuses_escaping_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            outside = root / "outside.md"
            outside.write_text("# Secret\n", encoding="utf-8")
            kb = root / "kb"
            kb.mkdir()
            os.symlink(outside, kb / "escape.md")
            res = run_tool("pin-ids", str(kb), "--dry-run")
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("symlink escaping", res.stderr)


class TestQualifyCrossKbLinks(unittest.TestCase):
    def test_qualify_unambiguous_skips_ambiguous_missing_and_code_blocks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            lib = root / "ws"
            for name in ("alpha", "beta", "gamma"):
                (lib / name).mkdir(parents=True)
                (lib / name / "kb.yaml").write_text(
                    f"version: 1\nname: {name}\nignore_globs:\n  - \"datasets/**\"\n",
                    encoding="utf-8",
                )
            (lib / ".fes2-library.toml").write_text(
                'library = "tri"\n[kbs]\nalpha = "alpha"\nbeta = "beta"\ngamma = "gamma"\n',
                encoding="utf-8",
            )
            (lib / "alpha" / "local-note.md").write_text(
                "---\nid: local-note\ntitle: Local\ntype: note\n---\nLocal.\n",
                encoding="utf-8",
            )
            (lib / "beta" / "beta-only.md").write_text(
                "---\nid: beta-only\ntitle: Beta Only\ntype: note\n---\nBeta.\n",
                encoding="utf-8",
            )
            (lib / "beta" / "shared.md").write_text(
                "---\nid: shared\ntitle: Shared B\ntype: note\n---\nShared.\n",
                encoding="utf-8",
            )
            (lib / "gamma" / "shared.md").write_text(
                "---\nid: shared\ntitle: Shared G\ntype: note\n---\nShared.\n",
                encoding="utf-8",
            )
            (lib / "alpha" / "datasets").mkdir()
            (lib / "alpha" / "datasets" / "ign.md").write_text(
                "---\nid: ign\n---\n[[beta-only]]\n", encoding="utf-8"
            )
            (lib / "alpha" / "a1.md").write_text(
                (
                    "---\n"
                    "id: a1\n"
                    "title: Alpha 1\n"
                    "type: note\n"
                    "---\n\n"
                    "Keep local [[local-note]] and already qualified [[beta:beta-only]].\n"
                    "Qualify [[beta-only]], [[Beta-Only|Alias]], [[beta-only#Sec]], [[beta-only^b1]].\n"
                    "Leave ambiguous [[shared]] and missing [[nowhere]].\n"
                    "Code `[[beta-only]]` stays bare.\n"
                    "```\n[[beta-only]]\n```\n"
                ),
                encoding="utf-8",
            )

            dry = run_tool("qualify-cross-kb-links", str(lib), "--dry-run", "--json")
            self.assertEqual(dry.returncode, 0, dry.stderr)
            d = json.loads(dry.stdout)
            self.assertEqual(d["links_qualified"], 4)
            self.assertEqual(d["links_ambiguous_skipped"], 1)
            self.assertEqual(d["links_missing_skipped"], 1)

            applied = run_tool("qualify-cross-kb-links", str(lib), "--in-place", "--json")
            self.assertEqual(applied.returncode, 0, applied.stderr)
            a1 = (lib / "alpha" / "a1.md").read_text(encoding="utf-8")
            self.assertIn("Keep local [[local-note]]", a1)
            self.assertIn("Qualify [[beta:beta-only]]", a1)
            self.assertIn("[[beta:beta-only|Alias]]", a1)
            self.assertIn("[[beta:beta-only#Sec]]", a1)
            self.assertIn("[[beta:beta-only^b1]]", a1)
            self.assertIn("Leave ambiguous [[shared]] and missing [[nowhere]].", a1)
            self.assertIn("Code `[[beta-only]]` stays bare.", a1)
            self.assertIn("```\n[[beta-only]]\n```", a1)
            # Ignored file untouched
            self.assertIn("[[beta-only]]", (lib / "alpha" / "datasets" / "ign.md").read_text("utf-8"))

            # Idempotent re-run
            rerun = run_tool("qualify-cross-kb-links", str(lib), "--in-place", "--json")
            self.assertEqual(rerun.returncode, 0, rerun.stderr)
            r2 = json.loads(rerun.stdout)
            self.assertEqual(r2["links_qualified"], 0)
            self.assertEqual(r2["files_changed"], 0)


class TestProposeMetaFields(unittest.TestCase):
    def test_propose_excludes_16_never_meta_keys_and_suggests_editorial_and_splits(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            kb = pathlib.Path(tmp) / "kb"
            (kb / "claims").mkdir(parents=True)
            for idx in (1, 2, 3):
                (kb / "claims" / f"c{idx}.md").write_text(
                    (
                        "---\n"
                        f"id: c-{idx}\n"
                        f"title: Claim {idx}\n"
                        "type: claim\n"
                        "status: verified\n"
                        "summary: Short summary\n"
                        "tags: [audit]\n"
                        "date: 2026-01-01\n"
                        "aliases: [alt]\n"
                        "assignee: alice\n"
                        "assigned_at: 2026-01-01T00:00:00Z\n"
                        "lifecycle: active\n"
                        "corrections: []\n"
                        "links: []\n"
                        "_schema_version: 1\n"
                        "work_log: checked\n"
                        "revision_log:\n"
                        "  - pass: 1\n"
                        "custom_audit_score: 95\n"
                        "sources:\n"
                        "  - url: https://example.org/doc\n"
                        "    verified: true\n"
                        "    verified_by: reviewer\n"
                        "claims:\n"
                        "  - id: cl1\n"
                        "    text: Fact\n"
                        "    outcome: verified\n"
                        "    read: fetched\n"
                        "---\n\nBody.\n"
                    ),
                    encoding="utf-8",
                )

            res = run_tool("propose-meta-fields", str(kb), "--json")
            self.assertEqual(res.returncode, 0, res.stderr)
            data = json.loads(res.stdout)
            self.assertEqual(data["entries_scanned"], 3)
            self.assertEqual(data["excluded_never_meta_count"], 17)
            suggested = set(data["suggested_meta_fields"])

            # All 17 never-meta keys strictly excluded as whole fields (synced from Pyrite meta-lists.json)
            for forbidden in (
                "id",
                "type",
                "title",
                "body",
                "links",
                "tags",
                "date",
                "status",
                "summary",
                "sources",
                "claims",
                "corrections",
                "aliases",
                "assignee",
                "assigned_at",
                "lifecycle",
                "_schema_version",
            ):
                self.assertNotIn(forbidden, suggested)

            # Editorial keys, high-frequency keys, and closed list sub-keys proposed
            for expected in (
                "work_log",
                "revision_log",
                "custom_audit_score",
                "sources[].verified",
                "sources[].verified_by",
                "claims[].outcome",
                "claims[].read",
            ):
                self.assertIn(expected, suggested)

            # Default text output emits a ready-to-paste YAML snippet
            yaml_res = run_tool("propose-meta-fields", str(kb))
            self.assertEqual(yaml_res.returncode, 0, yaml_res.stderr)
            self.assertIn("meta_format_version: 1", yaml_res.stdout)
            self.assertIn("meta_fields:", yaml_res.stdout)
            self.assertIn("- work_log", yaml_res.stdout)

    def test_propose_resolves_dot_dir_folds_metadata_prefix_and_case_insensitive_lists(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            kb = pathlib.Path(tmp) / "real-kb-name"
            kb.mkdir()
            (kb / "e1.md").write_text(
                (
                    "---\n"
                    "id: e1\n"
                    "title: E1\n"
                    "type: claim\n"
                    "metadata.status: active\n"
                    "Metadata.Title: Shadow Title\n"
                    "Sources:\n"
                    "  - url: https://example.org/a\n"
                    "    verified: true\n"
                    "CLAIMS:\n"
                    "  - id: c1\n"
                    "    outcome: verified\n"
                    "---\n\nBody.\n"
                ),
                encoding="utf-8",
            )
            proc = subprocess.run(
                [sys.executable, str(SCRIPT), "propose-meta-fields", "."],
                cwd=str(kb),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("entries in real-kb-name ", proc.stdout)
            self.assertNotIn("metadata.status", proc.stdout)
            self.assertNotIn("Metadata.Title", proc.stdout)
            self.assertIn("- sources[].verified", proc.stdout)
            self.assertIn("- claims[].outcome", proc.stdout)


class TestHardeningEdgeCases(unittest.TestCase):
    def test_commonmark_backticks_escapes_and_transclusions(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            src = root / "kb"
            out = root / "out"
            src.mkdir()
            (src / "TargetNote.md").write_text(
                "---\ntitle: Target\ntype: note\n---\nTarget.\n", encoding="utf-8"
            )
            (src / "doc.md").write_text(
                (
                    "---\n"
                    "id: doc\n"
                    "title: Doc\n"
                    "type: note\n"
                    "---\n\n"
                    "Double tick ``inner ` [[TargetNote]] ` span`` then [[TargetNote]].\n"
                    "Unclosed single ` tick does not swallow [[TargetNote]] before ``code``.\n"
                    "Escaped \\[[TargetNote]] and \\![[TargetNote]] stay untouched.\n"
                    "Even slash \\\\[[TargetNote]] rewrites.\n"
                    "Entry transclusion ![[TargetNote]] rewrites.\n"
                    "Assets ![[Diagram.PNG]], ![[Spec.pdf]], ![[Chart.svg]] stay untouched.\n"
                ),
                encoding="utf-8",
            )
            res = run_tool("pin-ids", str(src), "--out", str(out), "--json")
            self.assertEqual(res.returncode, 0, res.stderr)
            text = (out / "doc.md").read_text(encoding="utf-8")
            self.assertIn("Double tick ``inner ` [[TargetNote]] ` span`` then [[targetnote]].", text)
            self.assertIn(
                "Unclosed single ` tick does not swallow [[targetnote]] before ``code``.",
                text,
            )
            self.assertIn("Escaped \\[[TargetNote]] and \\![[TargetNote]] stay untouched.", text)
            self.assertIn("Even slash \\\\[[targetnote]] rewrites.", text)
            self.assertIn("Entry transclusion ![[targetnote]] rewrites.", text)
            self.assertIn(
                "Assets ![[Diagram.PNG]], ![[Spec.pdf]], ![[Chart.svg]] stay untouched.",
                text,
            )

    def test_ambiguous_shared_stems_are_not_silently_rewritten(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            src = root / "kb"
            out = root / "out"
            (src / "alpha").mkdir(parents=True)
            (src / "beta").mkdir(parents=True)
            (src / "alpha" / "Shared.md").write_text(
                "---\ntitle: Alpha Shared\ntype: note\n---\nA.\n", encoding="utf-8"
            )
            (src / "beta" / "Shared.md").write_text(
                "---\ntitle: Beta Shared\ntype: note\n---\nB.\n", encoding="utf-8"
            )
            (src / "ref.md").write_text(
                (
                    "---\n"
                    "id: ref\n"
                    "title: Ref\n"
                    "type: note\n"
                    "---\n\n"
                    "Ambiguous [[Shared]] stays untouched; explicit [[Alpha/Shared]] rewrites.\n"
                ),
                encoding="utf-8",
            )
            res = run_tool(
                "pin-ids", str(src), "--id-strategy", "path", "--out", str(out), "--json"
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            text = (out / "ref.md").read_text(encoding="utf-8")
            self.assertIn("Ambiguous [[Shared]] stays untouched;", text)
            self.assertIn("explicit [[alpha/Shared]] rewrites.", text)

    def test_copy_tree_safe_rejects_symlink_out_skips_internal_symlinks_and_transient_files(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            src = root / "kb"
            (src / "notes").mkdir(parents=True)
            (src / ".kb").mkdir(parents=True)
            (src / "notes" / "ok.md").write_text(
                "---\ntitle: Ok\ntype: note\n---\nBody.\n", encoding="utf-8"
            )
            # Internal symlink dir & file (should be skipped without failing)
            os.symlink(src / "notes", src / "notes-link")
            os.symlink(src / "notes" / "ok.md", src / "ok-link.md")
            # Transient .kb lock/tmp files (should not be copied)
            (src / ".kb" / ".write.lock").write_text("lock", encoding="utf-8")
            (src / ".kb" / ".tmp-123").write_text("tmp", encoding="utf-8")

            # Symlink --out destination must be rejected
            real_dst = root / "real-dst"
            real_dst.mkdir()
            sym_dst = root / "sym-dst"
            os.symlink(real_dst, sym_dst)
            bad = run_tool("pin-ids", str(src), "--out", str(sym_dst))
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn("symlink destination", bad.stderr)

            # Normal --out succeeds, skips internal symlinks & transient lock/tmp files
            out = root / "clean-out"
            good = run_tool("pin-ids", str(src), "--out", str(out), "--json")
            self.assertEqual(good.returncode, 0, good.stderr)
            self.assertTrue((out / "notes" / "ok.md").is_file())
            self.assertFalse((out / "notes-link").exists())
            self.assertFalse((out / "ok-link.md").exists())
            self.assertFalse((out / ".kb" / ".write.lock").exists())
            self.assertFalse((out / ".kb" / ".tmp-123").exists())


if __name__ == "__main__":
    unittest.main()
