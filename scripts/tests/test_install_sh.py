"""Unit tests for scripts/install.sh CLI flags and release archive URL resolution."""

from __future__ import annotations

import os
import pathlib
import platform
import subprocess
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
INSTALL_SH = REPO_ROOT / "scripts" / "install.sh"


class TestInstallScript(unittest.TestCase):
    def test_print_url_matches_release_archive_naming(self) -> None:
        system = platform.system()
        if system not in ("Darwin", "Linux"):
            self.skipTest(f"unsupported test OS: {system}")

        res = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, msg=res.stderr)
        url = res.stdout.strip()
        self.assertTrue(
            url.startswith("https://github.com/markramm/fes2/releases/download/v0.1.0/fes2-v0.1.0-"),
            msg=url,
        )
        self.assertTrue(url.endswith("-semantic.tar.gz"), msg=url)

        lex = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0", "--variant", "lexical", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(lex.returncode, 0, msg=lex.stderr)
        self.assertTrue(lex.stdout.strip().endswith("-lexical.tar.gz"), msg=lex.stdout)

    def test_piped_sh_invocation_and_unset_home_handling(self) -> None:
        system = platform.system()
        if system not in ("Darwin", "Linux"):
            self.skipTest(f"unsupported test OS: {system}")

        env = os.environ.copy()
        env.pop("HOME", None)

        # Piped `sh -s -- --variant lexical --prefix /tmp/fes2-test --print-url` works with unset HOME
        piped = subprocess.run(
            ["sh", "-s", "--", "--variant", "lexical", "--prefix", "/tmp/fes2-test", "--print-url"],
            input=INSTALL_SH.read_text(encoding="utf-8"),
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(piped.returncode, 0, msg=piped.stderr)
        self.assertTrue(piped.stdout.strip().endswith("-lexical.tar.gz"), msg=piped.stdout)

        # Live install with unset HOME and no --prefix fails cleanly (exit 2) rather than `set -u` crash
        no_home = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0"],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(no_home.returncode, 2, msg=no_home.stderr)
        self.assertIn("HOME is unset", no_home.stderr)

    def test_rejects_invalid_variant_and_version(self) -> None:
        res = subprocess.run(
            ["sh", str(INSTALL_SH), "--variant", "bogus", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(res.returncode, 2)
        self.assertIn("--variant", res.stderr)

        for bad_ver in ("../evil", "v0.1.0/bad", "v0.1.0 bad", "-bad"):
            ver_res = subprocess.run(
                ["sh", str(INSTALL_SH), "--version", bad_ver, "--print-url"],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(ver_res.returncode, 2, msg=f"bad_ver={bad_ver}: {ver_res.stderr}")
            self.assertIn("invalid --version", ver_res.stderr)
