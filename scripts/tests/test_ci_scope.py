"""Tests for the docs-only rule that lets CI skip the build matrix."""

from __future__ import annotations

import importlib.util
import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "ci_scope.py"
SPEC = importlib.util.spec_from_file_location("ci_scope", SCRIPT)
ci_scope = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ci_scope)


class NeedsFullBuild(unittest.TestCase):
    def test_prose_and_kb_records_skip_the_matrix(self) -> None:
        paths = [
            "README.md",
            "docs/architecture.md",
            "changelog.d/x.fixed.md",
            "feedback/note.md",
            "kb/backlog/a.md",
            "kb/.kb/meta/a.jsonl",
        ]
        self.assertFalse(ci_scope.needs_full_build(paths))

    def test_each_of_these_forces_the_matrix(self) -> None:
        for path in (
            "crates/fes2-model/src/lib.rs",
            "crates/fes2-engine/README.md",
            "kb/kb.yaml",
            "skills/fes2/SKILL.md",
            "tests/fixtures/user-kbs/a.md",
            "tests/conformance/meta/a.json",
            "Cargo.lock",
            ".github/workflows/ci.yml",
            "scripts/ci_scope.py",
            "docs/example.sh",
            "README.md\nx.rs",
        ):
            with self.subTest(path=path):
                self.assertTrue(ci_scope.needs_full_build(["README.md", path]))

    def test_empty_diff_forces_the_matrix(self) -> None:
        self.assertTrue(ci_scope.needs_full_build([]))


class CommandLine(unittest.TestCase):
    def run_scope(self, repo: str, base: str, head: str) -> str:
        cmd = [sys.executable, str(SCRIPT), base, head]
        return subprocess.run(
            cmd, cwd=repo, check=True, capture_output=True, text=True
        ).stdout.strip()

    def test_diff_moves_and_bad_revisions(self) -> None:
        with tempfile.TemporaryDirectory() as repo:

            def git(*args: str) -> None:
                ident = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
                subprocess.run(
                    ["git", *ident, *args], cwd=repo, check=True, capture_output=True
                )

            root = pathlib.Path(repo)
            (root / "src").mkdir()
            (root / "docs").mkdir()
            git("init")
            (root / "src" / "guide.md").write_text("one\ntwo\nthree\n", encoding="utf-8")
            git("add", "src/guide.md")
            git("commit", "-m", "base")
            (root / "docs" / "é.md").write_text("doc\n", encoding="utf-8")
            git("add", "docs")
            git("commit", "-m", "docs")
            self.assertEqual(self.run_scope(repo, "HEAD^", "HEAD"), "code=false")
            git("mv", "src/guide.md", "docs/guide.md")
            git("commit", "-m", "move")
            self.assertEqual(self.run_scope(repo, "HEAD^", "HEAD"), "code=true")
            self.assertEqual(self.run_scope(repo, "no-such-rev", "HEAD"), "code=true")


if __name__ == "__main__":
    unittest.main()
