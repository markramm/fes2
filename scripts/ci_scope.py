#!/usr/bin/env python3
"""Decide whether a CI run needs the full build matrix.

Prints `code=false` when every changed file is prose or a KB record that no Rust test reads,
and `code=true` otherwise. Anything unrecognised, an empty diff, or a failed `git diff` counts
as code, so a mistake here costs CI time rather than coverage.

Usage: scripts/ci_scope.py <base> <head>
"""

from __future__ import annotations

import re
import subprocess
import sys

DOCS_ONLY = re.compile(
    r"""
      [^/]+\.md                       # README.md, CONTRIBUTING.md, ...
    | docs/[^/]+\.md
    | changelog\.d/[^/]+\.md
    | feedback/.+\.md
    | kb/.+\.md                       # kb/kb.yaml is compiled into a fes2-model test
    | kb/\.kb/meta/[^/]+\.jsonl
    """,
    re.VERBOSE,
)


def needs_full_build(paths: list[str]) -> bool:
    return not paths or not all(DOCS_ONLY.fullmatch(p) for p in paths)


def changed_paths(base: str, head: str) -> list[str]:
    # --no-renames lists both sides of a move, so moving a source file still counts as code.
    out = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", base, head],
        check=True,
        capture_output=True,
    ).stdout
    return [p.decode("utf-8", "surrogateescape") for p in out.split(b"\0") if p]


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        code = needs_full_build(changed_paths(argv[0], argv[1]))
    except subprocess.CalledProcessError as err:
        print(err.stderr.decode("utf-8", "replace"), file=sys.stderr)
        code = True
    print(f"code={'true' if code else 'false'}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
