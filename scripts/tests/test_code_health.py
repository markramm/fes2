"""Tests for the rule that every integration test file belongs to a declared test program."""

from __future__ import annotations

import importlib.machinery
import importlib.util
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "check-code-health"
LOADER = importlib.machinery.SourceFileLoader("check_code_health", str(SCRIPT))
SPEC = importlib.util.spec_from_loader("check_code_health", LOADER)
code_health = importlib.util.module_from_spec(SPEC)
LOADER.exec_module(code_health)

MANIFEST = """[package]
name = "demo"
autotests = false

[[test]]
name = "integration"
path = "tests/integration/main.rs"
"""
ENV_TARGET = """
[[test]]
name = "env"
path = "tests/env/main.rs"
"""


class TestPrograms(unittest.TestCase):
    def check(self, files: dict[str, str], manifest: str = MANIFEST) -> list[str]:
        with tempfile.TemporaryDirectory() as tmp:
            crate = pathlib.Path(tmp) / "demo"
            for rel, text in {"Cargo.toml": manifest, **files}.items():
                (crate / rel).parent.mkdir(parents=True, exist_ok=True)
                (crate / rel).write_text(text, encoding="utf-8")
            return code_health.check_test_programs(crate)

    def test_declared_files_pass(self) -> None:
        main = '#[path = "../common/mod.rs"]\nmod common;\n#[path = "../a.rs"]\nmod a;\n'
        self.assertEqual(self.check({"tests/integration/main.rs": main, "tests/a.rs": ""}), [])

    def test_undeclared_or_commented_out_file_fails(self) -> None:
        for main in ("", '// #[path = "../a.rs"]\n// mod a;\n'):
            errors = self.check({"tests/integration/main.rs": main, "tests/a.rs": ""})
            self.assertEqual(len(errors), 1)
            self.assertIn("tests/a.rs: never runs", errors[0])

    def test_autotests_must_be_off(self) -> None:
        errors = self.check({"tests/a.rs": ""}, MANIFEST.replace("autotests = false\n", ""))
        self.assertIn("autotests", errors[0])

    def test_missing_program_and_double_declaration_fail(self) -> None:
        self.assertIn("not found", self.check({"tests/a.rs": ""})[0])
        main = '#[path = "../a.rs"]\nmod a;\n#[path = "../a.rs"]\nmod b;\n'
        errors = self.check({"tests/integration/main.rs": main, "tests/a.rs": ""})
        self.assertIn("declared twice", errors[0])

    def test_environment_changes_need_the_env_program(self) -> None:
        main = '#[path = "../a.rs"]\nmod a;\n'
        change = 'fn f() { std::env::set_var("X", "1"); }\n'
        errors = self.check({"tests/integration/main.rs": main, "tests/a.rs": change})
        self.assertIn("changes environment variables", errors[0])
        files = {"tests/integration/main.rs": "", "tests/env/main.rs": main, "tests/a.rs": change}
        self.assertEqual(self.check(files, MANIFEST + ENV_TARGET), [])

    def test_a_crate_without_test_files_passes(self) -> None:
        self.assertEqual(self.check({}), [])


if __name__ == "__main__":
    unittest.main()
