"""Unit tests for Pyrite single-copy conformance vector sync and FeS2's L0 adapter."""

from __future__ import annotations

import importlib.util
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
SYNC_SCRIPT = REPO_ROOT / "scripts" / "sync-pyrite-conformance.py"
ADAPTER_SCRIPT = REPO_ROOT / "scripts" / "conformance-adapter.py"
LEGACY_TOOLS = REPO_ROOT / "scripts" / "fes2-legacy-tools.py"
META_LISTS = REPO_ROOT / "tests" / "conformance" / "pyrite" / "meta-lists.json"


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


if __name__ == "__main__":
    unittest.main()
