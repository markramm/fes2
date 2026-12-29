#!/usr/bin/env python3
"""Sync or verify FeS2's verbatim mirror of Pyrite's shared ADR-0055 conformance suite.

Pyrite's ``conformance/`` directory is the single authoritative copy (ADR-0055 decision
8.7). FeS2 never hand-edits these files: this script mirrors the vectors, the fixture KBs,
their expected answers, the known gaps, the stub adapter and the Python runner verbatim
into ``tests/conformance/pyrite/`` alongside a SHA-256 manifest (``SOURCE.json``) pinned to
the Pyrite commit, and ``--check`` fails on any local edit or drift against a Pyrite
checkout. ``run.py`` and ``fes2-conformance`` both run on the
mirror. It leaves out ``meta/convert`` and ``meta/inline``, which FeS2 does not test against yet
(kb/backlog/mirror-the-convert-and-inline-vectors.md), and Pyrite's own adapter.

Usage:
    python3 scripts/sync-pyrite-conformance.py --sync --pyrite-dir /path/to/pyrite
    python3 scripts/sync-pyrite-conformance.py --check [--pyrite-dir /path/to/pyrite]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEST_ROOT = REPO_ROOT / "tests" / "conformance" / "pyrite"
MANIFEST_PATH = DEST_ROOT / "SOURCE.json"


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


VECTOR_CLASSES = ("hash", "filename", "parse", "rebuild")
# `.gitattributes` keeps the CRLF fixtures CRLF in every checkout.
SINGLE_FILES = (".gitattributes", "adapters/stub", "meta-lists.json", "run.py")
TREES = ("expected", "fixtures", "known-gaps")
MIRRORED = (
    *(f"conformance/{name}" for name in SINGLE_FILES),
    *(f"conformance/{name}/**" for name in TREES),
    *(f"conformance/meta/{cls}/*.json" for cls in VECTOR_CLASSES),
)


def is_junk(path: Path) -> bool:
    """A file an editor or the OS left behind. `.kb/` is a folder name, so ledgers are kept."""
    return path.name.startswith(".") and path.name != ".gitattributes" or "__pycache__" in path.parts


def collect_pyrite_files(pyrite_dir: Path) -> dict[str, Path]:
    conf = pyrite_dir / "conformance"
    if not (conf / "meta-lists.json").is_file() or not (conf / "meta" / "hash").is_dir():
        raise SystemExit(
            f"error: '{pyrite_dir}' does not contain conformance/meta-lists.json and conformance/meta/hash/"
        )
    files = {name: conf / name for name in SINGLE_FILES}
    missing = [name for name, path in files.items() if not path.is_file()]
    if missing:
        raise SystemExit(f"error: '{conf}' has no {', '.join(missing)}")
    for tree in TREES:
        for p in sorted((conf / tree).rglob("*")):
            if p.is_file() and not is_junk(p):
                files[p.relative_to(conf).as_posix()] = p
    for cls in VECTOR_CLASSES:
        for p in sorted((conf / "meta" / cls).glob("*.json")):
            if p.is_file() and not is_junk(p):
                files[f"meta/{cls}/{p.name}"] = p
    return files


def pyrite_git_commit(pyrite_dir: Path) -> str:
    proc = subprocess.run(
        ["git", "-C", str(pyrite_dir), "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    if proc.returncode != 0:
        raise SystemExit(f"error: could not read git HEAD of '{pyrite_dir}': {proc.stderr.strip()}")
    return proc.stdout.strip()


def cmd_sync(pyrite_dir: Path) -> int:
    src_files = collect_pyrite_files(pyrite_dir)
    commit = pyrite_git_commit(pyrite_dir)

    if DEST_ROOT.exists():
        shutil.rmtree(DEST_ROOT)

    digests: dict[str, str] = {}
    for rel, src in src_files.items():
        dst = DEST_ROOT / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)
        digests[rel] = sha256_file(dst)

    manifest = {
        "source_repo": "pyrite-wiki/pyrite",
        "source_commit": commit,
        "paths": list(MIRRORED),
        "files": digests,
    }
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2, sort_keys=False) + "\n", encoding="utf-8")
    print(f"synced {len(digests)} files from pyrite-wiki/pyrite@{commit[:12]} -> {DEST_ROOT.relative_to(REPO_ROOT)}")
    return 0


def cmd_check(pyrite_dir: Path | None) -> int:
    if not MANIFEST_PATH.is_file():
        print(f"FAIL: missing {MANIFEST_PATH}", file=sys.stderr)
        return 1
    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    expected: dict[str, str] = manifest.get("files", {})
    errors: list[str] = []

    actual_paths: set[str] = set()
    for p in sorted(DEST_ROOT.rglob("*")):
        if not p.is_file() or p == MANIFEST_PATH or is_junk(p.relative_to(DEST_ROOT)):
            continue
        actual_paths.add(p.relative_to(DEST_ROOT).as_posix())

    for rel in sorted(actual_paths - set(expected)):
        errors.append(f"unexpected local file not in SOURCE.json: {rel}")
    for rel, want_sha in sorted(expected.items()):
        p = DEST_ROOT / rel
        if not p.is_file():
            errors.append(f"missing vendored file: {rel}")
        else:
            got_sha = sha256_file(p)
            if got_sha != want_sha:
                errors.append(f"local edit detected in {rel}: sha256 {got_sha[:12]} != manifest {want_sha[:12]}")

    if pyrite_dir is not None:
        src_files = collect_pyrite_files(pyrite_dir)
        for rel in sorted(set(src_files) - set(expected)):
            errors.append(f"drift vs pyrite: new upstream file {rel}")
        for rel in sorted(set(expected) - set(src_files)):
            errors.append(f"drift vs pyrite: removed upstream file {rel}")
        for rel in sorted(set(src_files) & set(expected)):
            src_sha = sha256_file(src_files[rel])
            if src_sha != expected[rel]:
                errors.append(f"drift vs pyrite: {rel} changed upstream ({src_sha[:12]} != {expected[rel][:12]})")

    if errors:
        for e in errors:
            print(f"FAIL: {e}", file=sys.stderr)
        return 1
    commit = manifest.get("source_commit", "?")[:12]
    print(f"sync-pyrite-conformance: OK ({len(expected)} files verbatim from pyrite@{commit})")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--sync", action="store_true", help="Copy vectors verbatim from --pyrite-dir")
    mode.add_argument("--check", action="store_true", help="Fail on local edits or drift")
    parser.add_argument("--pyrite-dir", type=Path, help="Path to a Pyrite checkout containing conformance/")
    args = parser.parse_args(argv)
    if args.sync:
        if not args.pyrite_dir:
            parser.error("--sync requires --pyrite-dir")
        return cmd_sync(args.pyrite_dir)
    return cmd_check(args.pyrite_dir)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
