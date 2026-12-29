"""Tests for the crate dependency rules and for the rule that every test file is built and run."""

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


class Dependencies(unittest.TestCase):
    def errors(self, crate: str, manifest: str, workspace: str = "") -> list[str]:
        shared = code_health.tomllib.loads(workspace)
        return code_health.check_dependencies(crate, code_health.tomllib.loads(manifest), shared)

    def test_the_grader_may_not_use_a_fes2_crate_in_any_section(self) -> None:
        for section in (
            "dependencies",
            "dev-dependencies",
            "build-dependencies",
            "target.'cfg(unix)'.dependencies",
            "target.'cfg(windows)'.dev-dependencies",
        ):
            for name in ("fes2-model", "fes2"):
                errors = self.errors("fes2-conformance", f"[{section}]\n{name}.workspace = true\n")
                self.assertEqual(len(errors), 1, section)
                self.assertIn(name, errors[0])
        renamed = '[dependencies]\nmodel = { package = "fes2-model", path = "../fes2-model" }\n'
        self.assertEqual(len(self.errors("fes2-conformance", renamed)), 1)
        inherited = "[dependencies]\nmodel.workspace = true\n"
        workspace = 'model = { package = "fes2-model", path = "crates/fes2-model" }\n'
        self.assertEqual(len(self.errors("fes2-conformance", inherited, workspace)), 1)
        self.assertEqual(self.errors("fes2-conformance", '[dependencies]\nsha2 = "0.11"\n'), [])

    def test_the_grader_may_not_use_a_json_crate_whose_features_fes2_would_share(self) -> None:
        for section in ("dependencies", "dev-dependencies"):
            errors = self.errors("fes2-conformance", f'[{section}]\nserde_json = "1"\n')
            self.assertEqual(len(errors), 1, section)
            self.assertIn("serde_json", errors[0])

    def test_no_crate_may_use_the_grader_even_in_tests(self) -> None:
        for crate in code_health.ALLOWED_INTERNAL_DEPS:
            if crate != "fes2-conformance":
                manifest = "[dev-dependencies]\nfes2-conformance.workspace = true\n"
                self.assertIn("fes2-conformance", self.errors(crate, manifest)[0])

    def test_test_dependencies_may_still_point_down_the_layers(self) -> None:
        manifest = "[dev-dependencies]\nfes2-index.workspace = true\n"
        self.assertEqual(self.errors("fes2", manifest), [])

    def test_a_crate_without_rules_fails(self) -> None:
        self.assertIn("no dependency rules", self.errors("fes2-new", "")[0])


if __name__ == "__main__":
    unittest.main()
