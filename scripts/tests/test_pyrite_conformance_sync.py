"""Unit tests for Pyrite single-copy conformance vector sync and FeS2's L0 adapter."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
SYNC_SCRIPT = REPO_ROOT / "scripts" / "sync-pyrite-conformance.py"
ADAPTER_SCRIPT = REPO_ROOT / "scripts" / "conformance-adapter.py"
LEGACY_TOOLS = REPO_ROOT / "scripts" / "fes2-legacy-tools.py"
SUITE = REPO_ROOT / "tests" / "conformance" / "pyrite"
META_LISTS = SUITE / "meta-lists.json"


def _load_module(name: str, path: pathlib.Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


class PyriteConformanceSyncTests(unittest.TestCase):
    def test_synced_vectors_pass_sha256_integrity_check(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(SYNC_SCRIPT), "--check"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(
            proc.returncode,
            0,
            f"sync-pyrite-conformance.py --check failed:\nstdout={proc.stdout}\nstderr={proc.stderr}",
        )
        self.assertIn("OK", proc.stdout)

    def test_sync_mirrors_the_whole_runnable_suite_byte_for_byte(self) -> None:
        suite = {
            "run.py": b"# runner\n",
            "adapters/stub": b"# stub\n",
            "adapters/pyrite": b"# drives Pyrite's CLI: not mirrored\n",
            ".gitattributes": b"fixtures/a/crlf.md -text\n",
            "meta-lists.json": b"{}\n",
            "meta/hash/one.json": b"{}\n",
            "fixtures/a/crlf.md": b"---\r\nid: x\r\n---\r\n",
            "fixtures/a/.kb/meta/x.jsonl": b"{}\n",
            "fixtures/a/.DS_Store": b"junk",
            "expected/a/pin/deep/x.md": b"x\n",
            "known-gaps/pyrite.txt": b"# gaps\n",
        }
        not_mirrored = {"adapters/pyrite", "fixtures/a/.DS_Store"}
        sync = _load_module("sync_pyrite_conformance_under_test", SYNC_SCRIPT)
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            pyrite = root / "pyrite"
            for rel, data in suite.items():
                path = pyrite / "conformance" / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            sync.REPO_ROOT = root
            sync.DEST_ROOT = root / "mirror"
            sync.MANIFEST_PATH = sync.DEST_ROOT / "SOURCE.json"
            sync.pyrite_git_commit = lambda _dir: "0" * 40
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(sync.cmd_sync(pyrite), 0)
                mirrored = {
                    p.relative_to(sync.DEST_ROOT).as_posix(): p.read_bytes()
                    for p in sync.DEST_ROOT.rglob("*")
                    if p.is_file() and p.name != "SOURCE.json"
                }
                self.assertEqual(mirrored, {r: d for r, d in suite.items() if r not in not_mirrored})
                self.assertEqual(sync.cmd_check(pyrite), 0)

                attributes = sync.DEST_ROOT / ".gitattributes"
                attributes.write_bytes(b"# edited\n")
                self.assertEqual(sync.cmd_check(None), 1, "an edited .gitattributes must be noticed")
                attributes.write_bytes(suite[".gitattributes"])
                (pyrite / "conformance/fixtures/a/.kb/meta/x.jsonl").write_bytes(b"{} \n")
                self.assertEqual(sync.cmd_check(pyrite), 1, "a ledger changed upstream must be noticed")

    def test_legacy_tools_meta_lists_match_pyrite_single_copy(self) -> None:
        data = json.loads(META_LISTS.read_text(encoding="utf-8"))
        legacy = _load_module("fes2_legacy_tools_under_test", LEGACY_TOOLS)
        self.assertEqual(legacy.NEVER_META_FIELDS, frozenset(data["never_meta"]))
        self.assertEqual(
            legacy.SOURCES_CLOSED_SPLIT_KEYS,
            frozenset(data["split_lists"]["sources"]),
        )
        self.assertEqual(
            legacy.CLAIMS_CLOSED_SPLIT_KEYS,
            frozenset(data["split_lists"]["claims"]),
        )

    def test_adapter_parses_top_level_and_per_type_meta_fields_declarations(self) -> None:
        adapter = _load_module("fes2_conformance_adapter_under_test", ADAPTER_SCRIPT)
        with tempfile.TemporaryDirectory() as tmp:
            kb_yaml = pathlib.Path(tmp) / "kb.yaml"
            kb_yaml.write_text(
                "\n".join(
                    [
                        "name: sample",
                        "meta_fields: defaults",
                        "types:",
                        "  source_note:",
                        "    fields: {}",
                        "    meta_fields:",
                        "      - sources[].verified",
                        "      - sources[].verified_date",
                        "      - provenance.agent_confidence",
                        "  claim:",
                        "    meta_fields: [claims[].outcome, revision_log]",
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            decls = adapter.parse_kb_yaml_declarations(kb_yaml)
            self.assertEqual(
                decls,
                [
                    ("kb", "defaults"),
                    ("types.source_note", "sources[].verified"),
                    ("types.source_note", "sources[].verified_date"),
                    ("types.source_note", "provenance.agent_confidence"),
                    ("types.claim", "claims[].outcome"),
                    ("types.claim", "revision_log"),
                ],
            )


class AdapterPinTests(unittest.TestCase):
    """`pin` (L0+). What `fes` itself writes is graded by the suite, not here."""

    def test_only_an_entry_with_frontmatter_and_no_id_key_needs_a_pin(self) -> None:
        adapter = _load_module("fes2_conformance_adapter_under_test", ADAPTER_SCRIPT)
        cases = {
            "---\ntitle: x\n---\n": (True, None),
            "---\r\ntitle: x\r\n---\r\n": (True, None),
            "\ufeff---\ntitle: x\n---\n": (True, None),
            "---\ntitle: x\n---\nid: in the body\n": (True, None),
            "---\nmeta:\n  id: nested\n---\n": (True, None),
            "---\nid: x\n---\n": (False, None),
            "\ufeff---\nid: x\n---\n": (False, None),
            "---\n'id': x\n---\n": (False, None),
            '---\n"id" : x\n---\n': (False, None),
            "---\nid:\n  x\n---\n": (False, None),
            "---\nid:\n\n  # why\n  x\n---\n": (False, None),
            "---\nid:\n  # why\ntitle: x\n---\n": (False, "empty_id"),
            "---\nid:\n  null\ntitle: x\n---\n": (False, "empty_id"),
            "---\nid:\n\n  ''\n---\n": (False, "empty_id"),
            '---\ntitle: "a\u2028id: x"\n---\n': (True, None),
            "---\nid:\n---\n": (False, "empty_id"),
            "---\nid:\ntitle: x\n---\n": (False, "empty_id"),
            "---\nid: # none yet\n---\n": (False, "empty_id"),
            "---\nid: ''\n---\n": (False, "empty_id"),
            "---\nid: ~\n---\n": (False, "empty_id"),
            "---\nid: null\n---\n": (False, "empty_id"),
            "No frontmatter.\n": (False, "no_frontmatter"),
            "": (False, "no_frontmatter"),
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "x.md"
            for text, expected in cases.items():
                with self.subTest(text=text):
                    path.write_bytes(text.encode("utf-8"))
                    self.assertEqual(adapter.needs_pin(path), expected)

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.scratch = pathlib.Path(tmp.name)
        self.kb = self.scratch / "kb"

    def ask(self, *args: str) -> dict:
        """What the adapter answers about the KB, run as the suite runs it."""
        adapter = _load_module("fes2_conformance_adapter_under_test", ADAPTER_SCRIPT)
        try:
            adapter.cli_path()
        except adapter.CliError as exc:
            self.skipTest(str(exc))
        proc = subprocess.run(
            [sys.executable, "-X", "utf8", str(ADAPTER_SCRIPT), args[0], str(self.kb), *args[1:]],
            env={**os.environ, "CONFORMANCE_SCRATCH": str(self.scratch)},
            capture_output=True,
            encoding="utf-8",
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return json.loads(proc.stdout)

    def files(self) -> dict[str, bytes]:
        found = (p for p in self.kb.rglob("*") if p.is_file())
        return {p.relative_to(self.kb).as_posix(): p.read_bytes() for p in found}

    def test_pin_writes_the_id_it_reads_and_refuses_the_rest(self) -> None:
        expected = SUITE / "expected" / "hand-written" / "pin"
        refusals = json.loads((expected / "refusals.json").read_text(encoding="utf-8"))
        shutil.copytree(SUITE / "fixtures" / "hand-written", self.kb)
        for name, case in refusals.items():
            (self.kb / name).write_bytes(case["input"].encode("utf-8"))

        before = self.files()
        listed = self.ask("list")
        self.ask("read", "crlf-note.md")
        self.ask("declarations")
        self.assertEqual(self.files(), before, "only `pin` may write to the KB")

        answer = self.ask("pin")
        after = self.files()
        for name, case in refusals.items():
            self.assertEqual(answer.get(name), case["expected"])
        for name in ("crlf-note.md", "no-title.md"):
            self.assertNotIn(name, answer)
            self.assertEqual(after[name], (expected / name).read_bytes())
        targets = {p.relative_to(expected).as_posix() for p in expected.rglob("*.md")}
        for name in before.keys() - targets:
            self.assertEqual(after[name], before[name], f"{name} needs no pin")
        self.assertEqual(self.ask("list"), listed)

    def test_pin_refuses_an_id_that_two_files_share(self) -> None:
        self.kb.mkdir()
        no_id, pair = b"---\ntitle: x\n---\n", {"refuse": "collision"}
        # `foo` is another file's id, and both of the next two read as `a-b`.
        for name in ("foo.md", "a b.md", "a-b.md", "alone.md"):
            (self.kb / name).write_bytes(no_id)
        (self.kb / "other.md").write_bytes(b"---\nid: foo\ntitle: x\n---\n")
        before = self.files()
        self.assertEqual(self.ask("pin"), {"foo.md": pair, "a b.md": pair, "a-b.md": pair})
        after = self.files()
        self.assertEqual(after["alone.md"], b"---\ntitle: x\nid: alone\n---\n")
        for name in before.keys() - {"alone.md"}:
            self.assertEqual(after[name], before[name])


if __name__ == "__main__":
    unittest.main()
