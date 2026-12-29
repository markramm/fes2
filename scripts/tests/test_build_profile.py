"""The development build profile keeps debug output small without losing backtrace lines."""

from __future__ import annotations

import pathlib
import tomllib
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent


class TestBuildProfile(unittest.TestCase):
    def test_dev_profile_keeps_line_tables_only(self) -> None:
        manifest = tomllib.loads((REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        dev = manifest["profile"]["dev"]
        # Full debug info costs disk; `false` or 0 would drop file and line from backtraces.
        self.assertEqual(dev.get("debug"), "line-tables-only")
        self.assertIs(dev["package"]["*"]["debug"], False)


if __name__ == "__main__":
    unittest.main()
