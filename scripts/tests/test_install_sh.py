"""Unit tests for scripts/install.sh CLI flags and release archive URL resolution."""

from __future__ import annotations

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

    def test_rejects_invalid_variant(self) -> None:
        res = subprocess.run(
            ["sh", str(INSTALL_SH), "--variant", "bogus", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(res.returncode, 2)
        self.assertIn("--variant", res.stderr)
