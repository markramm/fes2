"""`scripts/verify-red` must run the working tree's own code, not what it just built from the base."""

from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
VERIFY_RED = REPO_ROOT / "scripts" / "verify-red"

FILES = {
    ".gitignore": "/target/\n",
    "Cargo.toml": '[workspace]\nresolver = "2"\nmembers = ["crates/demo"]\n',
    "crates/demo/Cargo.toml": '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n',
    "crates/demo/src/lib.rs": "pub fn answer() -> u32 {\n    1\n}\n",
}
FIXED_LIB = "pub fn answer() -> u32 {\n    2\n}\n"
NEW_TEST = "#[test]\nfn answer_is_two() {\n    assert_eq!(demo::answer(), 2);\n}\n"


class TestVerifyRed(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = pathlib.Path(tmp.name).resolve() / "repo"
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "GIT_"))}
        for rel, text in FILES.items():
            self.write(rel, text)
        (self.repo / "scripts").mkdir()
        shutil.copy2(VERIFY_RED, self.repo / "scripts" / "verify-red")
        self.run_ok("git", "init", "-q", "-b", "main")
        self.run_ok("git", "config", "user.email", "test@example.com")
        self.run_ok("git", "config", "user.name", "FeS2 Test")
        self.run_ok("cargo", "generate-lockfile", "--offline")
        self.commit("base", *FILES, "Cargo.lock", "scripts/verify-red")
        self.write("crates/demo/src/lib.rs", FIXED_LIB)
        self.write("crates/demo/tests/answer.rs", NEW_TEST)
        self.commit("fix", "crates/demo/src/lib.rs", "crates/demo/tests/answer.rs")

    def write(self, rel: str, text: str) -> None:
        path = self.repo / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def run_cmd(self, *cmd: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            cmd, cwd=self.repo, env=self.env, text=True, capture_output=True, check=False
        )

    def run_ok(self, *cmd: str) -> None:
        res = self.run_cmd(*cmd)
        self.assertEqual(res.returncode, 0, f"{cmd}\n{res.stdout}\n{res.stderr}")

    def commit(self, message: str, *paths: str) -> None:
        self.run_ok("git", "add", "--", *paths)
        self.run_ok("git", "commit", "-q", "-m", message)

    def assert_red_green_then_own_code(self) -> None:
        self.run_ok("cargo", "test", "--offline")
        self.run_ok("scripts/verify-red", "answer_is_two", "HEAD~1")
        self.run_ok("cargo", "test", "--offline")

    def test_working_tree_built_before_and_untouched(self) -> None:
        self.assert_red_green_then_own_code()

    def test_caller_sets_cargo_target_dir(self) -> None:
        self.env["CARGO_TARGET_DIR"] = str(self.repo.parent / "shared-target")
        self.assert_red_green_then_own_code()

    def test_caller_sets_cargo_build_dir(self) -> None:
        # Cargo 1.91+ keeps test programs and fingerprints here, apart from the target directory.
        self.env["CARGO_BUILD_BUILD_DIR"] = str(self.repo.parent / "shared-build")
        self.assert_red_green_then_own_code()

    def test_later_run_against_another_base_rebuilds_the_base(self) -> None:
        self.assert_red_green_then_own_code()
        # HEAD already has the fix, so a base run that reused the older base's build would be red.
        res = self.run_cmd("scripts/verify-red", "answer_is_two", "HEAD")
        self.assertEqual(res.returncode, 1, res.stdout)
        self.assertIn("unexpectedly passed on base HEAD", res.stderr)


if __name__ == "__main__":
    unittest.main()
