"""Consistency checks across v0.1.0 packaging metadata (installer, binstall, release workflow,
Homebrew formula renderer, and the reusable `fes-lint` GitHub Action)."""

from __future__ import annotations

import importlib.util
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
RELEASE_YML = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
INSTALL_SH = (REPO_ROOT / "scripts" / "install.sh").read_text(encoding="utf-8")
ACTION_YML = (REPO_ROOT / ".github" / "actions" / "fes-lint" / "action.yml").read_text(encoding="utf-8")
FORMULA = (REPO_ROOT / "Formula" / "fes2.rb").read_text(encoding="utf-8")
SURFACES_TOML = (REPO_ROOT / "crates" / "fes2-surfaces" / "Cargo.toml").read_text(encoding="utf-8")
RENDERER = REPO_ROOT / "scripts" / "render-homebrew-formula.py"


def load_renderer():
    spec = importlib.util.spec_from_file_location("render_homebrew_formula", RENDERER)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


class TestPackagingConsistency(unittest.TestCase):
    def test_installer_targets_are_all_built_by_release_workflow(self) -> None:
        built = set(re.findall(r"- target: (\S+)", RELEASE_YML))
        wanted = set(re.findall(r'TARGET="([a-z0-9_]+-[a-z]+-[a-z]+(?:-[a-z]+)?)"', INSTALL_SH))
        self.assertTrue(wanted, "install.sh declares no targets")
        self.assertLessEqual(wanted, built, f"install.sh targets not built by release.yml: {wanted - built}")

    def test_archive_naming_matches_across_installer_binstall_and_workflow(self) -> None:
        self.assertIn('ARCHIVE_STEM="fes2-${VERSION}-${TARGET}-${VARIANT}"', RELEASE_YML)
        self.assertIn('STEM="fes2-${VERSION}-${TARGET}-${VARIANT}"', INSTALL_SH)
        self.assertIn("fes2-v{ version }-{ target }-semantic-binstall.tar.xz", SURFACES_TOML)
        self.assertIn('"dist/${STEM}-binstall.tar.xz"', RELEASE_YML)
        self.assertIn('pkg-fmt = "txz"', SURFACES_TOML)
        self.assertIn("fes2-v{ version }-{ target }-semantic/{ bin }{ binary-ext }", SURFACES_TOML)

    def test_every_archive_a_packager_asks_for_is_built(self) -> None:
        rows = re.findall(r"- target: (\S+)\n\s+os: (\S+)\n\s+variant: (\S+)", RELEASE_YML)
        built = {(target, variant) for target, _os, variant in rows}
        mod = load_renderer()
        for target in mod.TARGETS.values():
            for variant in ("semantic", "lexical"):
                self.assertIn((target, variant), built)
        # `ort` has no prebuilt ONNX Runtime for Intel Macs, and one failed row blocks the release.
        self.assertNotIn("x86_64-apple-darwin", {target for target, _variant in built})

    def test_lexical_linux_builds_use_the_oldest_glibc(self) -> None:
        rows = re.findall(r"- target: (\S+-linux-gnu)\n\s+os: (\S+)\n\s+variant: lexical", RELEASE_YML)
        self.assertEqual(
            dict(rows),
            {"x86_64-unknown-linux-gnu": "ubuntu-22.04", "aarch64-unknown-linux-gnu": "ubuntu-22.04-arm"},
        )

    def test_arrays_that_may_be_empty_expand_safely_on_macos(self) -> None:
        # macOS runners have bash 3.2, where "${A[@]}" of an empty array is an error under `set -u`.
        for text in (RELEASE_YML, ACTION_YML):
            for name in re.findall(r"(\w+)=\(\)", text):
                uses = text.count(f'"${{{name}[@]}}"')
                guarded = text.count(f'${{{name}[@]+"${{{name}[@]}}"}}')
                self.assertGreater(guarded, 0, name)
                self.assertEqual(uses, guarded, f"unguarded expansion of {name}")

    def test_archives_carry_one_binary_and_a_link(self) -> None:
        self.assertIn('ln -s fes "${STAGE}/fes2"', RELEASE_YML)
        self.assertNotIn("--bin fes2", RELEASE_YML)
        self.assertNotIn("release/fes2", RELEASE_YML)

    def test_publish_job_covers_both_archive_formats(self) -> None:
        publish = RELEASE_YML[RELEASE_YML.index("\n  publish:") :]
        # Checksums, provenance, the bundle, and both ways of uploading to the release.
        self.assertEqual(publish.count("fes2-*.tar.gz"), 5)
        self.assertEqual(publish.count("fes2-*.tar.xz"), 5)

    def test_publish_job_tells_gh_the_repository(self) -> None:
        publish = RELEASE_YML[RELEASE_YML.index("\n  publish:") :]
        self.assertNotIn("actions/checkout", publish)
        self.assertIn("GH_REPO: ${{ github.repository }}", publish)
        self.assertIn("--verify-tag", publish)

    def test_formula_repo_matches_installer_repo_and_keeps_head_build(self) -> None:
        repo = re.search(r'REPO="([^"]+)"', INSTALL_SH).group(1)
        self.assertIn(f"https://github.com/{repo}", FORMULA)
        self.assertIn("head ", FORMULA)

    def test_action_default_version_matches_installer_default(self) -> None:
        installer = re.search(r'DEFAULT_VERSION="([^"]+)"', INSTALL_SH).group(1)
        m = re.search(r"version:\n\s+description:[^\n]*\n\s+required: false\n\s+default: \"([^\"]+)\"", ACTION_YML)
        self.assertIsNotNone(m)
        self.assertEqual(m.group(1), installer)

    def test_renderer_emits_prebuilt_formula_with_matching_urls_and_checksums(self) -> None:
        mod = load_renderer()
        names = [mod.archive_name("v0.1.0", t, "semantic") for t in mod.TARGETS.values()]
        sums = {name: f"{i:064x}" for i, name in enumerate(names)}
        out = mod.render("v0.1.0", "semantic", sums)
        for name in names:
            self.assertIn(f"releases/download/v0.1.0/{name}", out)
        self.assertIn("fes2-v0.1.0-aarch64-apple-darwin-semantic.tar.gz", out)
        self.assertNotIn("x86_64-apple-darwin", out)
        for digest in sums.values():
            self.assertIn(f'sha256 "{digest}"', out)
        self.assertIn('bin.install "fes"\n', out)
        self.assertIn('bin.install_symlink "fes" => "fes2"', out)
        self.assertIn('version "0.1.0"', out)

    def test_formula_test_block_expects_what_each_command_prints(self) -> None:
        # `--version` starts with the name the program was run as. A `--HEAD` install has no
        # release number in Homebrew's `version`, so the block must not depend on it.
        mod = load_renderer()
        sums = {mod.archive_name("v0.1.0", t, "semantic"): "0" * 64 for t in mod.TARGETS.values()}
        for text in (FORMULA, mod.render("v0.1.0", "semantic", sums)):
            asserts = re.findall(r'assert_match "([^"]+)", shell_output\("#\{bin\}/(\w+) --version"\)', text)
            self.assertEqual([name for _, name in asserts], ["fes", "fes2"])
            for expected, name in asserts:
                self.assertIn(expected, f"{name} 0.1.0 (060227a, api=v2, schema=v2, index=v305)")

    def test_renderer_rejects_missing_checksum_and_bad_tag(self) -> None:
        mod = load_renderer()
        with self.assertRaises(ValueError):
            mod.render("v0.1.0", "semantic", {})
        with self.assertRaises(ValueError):
            mod.render("main", "semantic", {})

    def test_renderer_cli_reads_sums_file(self) -> None:
        mod = load_renderer()
        lines = "".join(
            f"{i:064x}  {mod.archive_name('v0.1.0', t, 'semantic')}\n" for i, t in enumerate(mod.TARGETS.values())
        )
        with tempfile.TemporaryDirectory() as tmp:
            sums = pathlib.Path(tmp) / "SHA256SUMS.txt"
            sums.write_text(lines, encoding="utf-8")
            res = subprocess.run(
                [sys.executable, str(RENDERER), "--tag", "v0.1.0", "--sums", str(sums)],
                text=True,
                capture_output=True,
                check=False,
            )
        self.assertEqual(res.returncode, 0, msg=res.stderr)
        self.assertTrue(res.stdout.startswith("class Fes2 < Formula"))


if __name__ == "__main__":
    unittest.main()
