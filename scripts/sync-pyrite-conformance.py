#!/usr/bin/env python3
"""Sync or verify FeS2's verbatim mirror of Pyrite's shared ADR-0055 conformance vectors.

Pyrite's ``conformance/meta-lists.json`` and ``conformance/meta/hash/*.json`` are the
single authoritative copies (ADR-0055 decision 8.7). FeS2 never hand-edits these
files: this script mirrors them verbatim into ``tests/conformance/pyrite/`` alongside
a SHA-256 manifest (``SOURCE.json``) pinned to the Pyrite commit, and ``--check``
fails on any local edit or drift against a Pyrite checkout.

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


def collect_pyrite_files(pyrite_dir: Path) -> dict[str, Path]:
    conf = pyrite_dir / "conformance"
    meta_lists = conf / "meta-lists.json"
    hash_dir = conf / "meta" / "hash"
    if not meta_lists.is_file() or not hash_dir.is_dir():
        raise SystemExit(
            f"error: '{pyrite_dir}' does not contain conformance/meta-lists.json and conformance/meta/hash/"
        )
    files: dict[str, Path] = {"meta-lists.json": meta_lists}
    for cls in VECTOR_CLASSES:
        cls_dir = conf / "meta" / cls
        if not cls_dir.is_dir():
            continue
        for p in sorted(cls_dir.iterdir()):
            if p.name.startswith("."):
                continue
            if p.is_file() and p.suffix == ".json":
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
    for cls in VECTOR_CLASSES:
        (DEST_ROOT / "meta" / cls).mkdir(parents=True, exist_ok=True)

    digests: dict[str, str] = {}
    for rel, src in src_files.items():
        dst = DEST_ROOT / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)
        digests[rel] = sha256_file(dst)

    manifest = {
        "source_repo": "pyrite-wiki/pyrite",
        "source_commit": commit,
        "paths": [
            "conformance/meta-lists.json",
            "conformance/meta/hash/*.json",
            "conformance/meta/filename/*.json",
            "conformance/meta/parse/*.json",
            "conformance/meta/rebuild/*.json",
        ],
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
        if not p.is_file() or p.name == "SOURCE.json" or p.name.startswith("."):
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
