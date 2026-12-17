#!/usr/bin/env python3
"""Execute fenced bash/sh doc-test blocks in Markdown docs inside isolated temp workspaces."""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIRECTIVE_RE = re.compile(r"^\s*<!--\s*doc-test:\s*(.*?)\s*-->\s*$")
FENCE_OPEN_RE = re.compile(r"^\s*(`{3,})(bash|sh)\s*$")
FENCE_CLOSE_RE = re.compile(r"^\s*`{3,}\s*$")


@dataclasses.dataclass
class DocBlock:
    path: pathlib.Path
    line_no: int
    raw_directive: str
    code: str
    skip: bool = False
    expect_exit: int = 0
    expect_texts: list[str] = dataclasses.field(default_factory=list)
    output_keys: list[str] = dataclasses.field(default_factory=list)
    reset_env: bool = False
    repo_root: bool = False
    cwd_rel: str | None = None


def parse_directive(path: pathlib.Path, line_no: int, raw: str, code: str) -> DocBlock:
    block = DocBlock(path=path, line_no=line_no, raw_directive=raw, code=code)
    tokens = shlex.split(raw)
    for tok in tokens:
        if tok == "skip":
            block.skip = True
        elif tok == "run":
            continue
        elif tok == "reset-env":
            block.reset_env = True
        elif tok == "repo-root":
            block.repo_root = True
        elif tok.startswith("expect-exit="):
            block.expect_exit = int(tok.split("=", 1)[1])
        elif tok.startswith("expect-text="):
            block.expect_texts.append(tok.split("=", 1)[1])
        elif tok.startswith("output-keys="):
            keys = [k.strip() for k in tok.split("=", 1)[1].split(",") if k.strip()]
            block.output_keys.extend(keys)
        elif tok.startswith("cwd="):
            block.cwd_rel = tok.split("=", 1)[1]
        else:
            raise ValueError(f"{path}:{line_no}: unknown doc-test directive token '{tok}'")
    return block


def extract_doc_blocks(path: pathlib.Path) -> list[DocBlock]:
    lines = path.read_text(encoding="utf-8").splitlines()
    blocks: list[DocBlock] = []
    pending_directive: tuple[int, str] | None = None
    i = 0
    while i < len(lines):
        line = lines[i]
        m_dir = DIRECTIVE_RE.match(line)
        if m_dir:
            pending_directive = (i + 1, m_dir.group(1))
            i += 1
            continue
        if pending_directive is not None and not line.strip():
            i += 1
            continue
        m_open = FENCE_OPEN_RE.match(line)
        if m_open and pending_directive is not None:
            fence_ticks = m_open.group(1)
            dir_line, raw_dir = pending_directive
            pending_directive = None
            code_lines: list[str] = []
            i += 1
            while i < len(lines):
                if FENCE_CLOSE_RE.match(lines[i]) and lines[i].strip().startswith(fence_ticks):
                    break
                code_lines.append(lines[i])
                i += 1
            blocks.append(parse_directive(path, dir_line, raw_dir, "\n".join(code_lines) + "\n"))
            i += 1
            continue
        if pending_directive is not None:
            dir_line, raw_dir = pending_directive
            raise ValueError(
                f"{path}:{dir_line}: orphaned doc-test directive '{raw_dir}' not followed by a bash/sh fenced block"
            )
        i += 1
    if pending_directive is not None:
        dir_line, raw_dir = pending_directive
        raise ValueError(
            f"{path}:{dir_line}: orphaned doc-test directive '{raw_dir}' at EOF"
        )
    return blocks


def prepare_bin_dir(fes_bin: pathlib.Path, target_dir: pathlib.Path) -> pathlib.Path:
    bin_dir = target_dir / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    resolved_fes = fes_bin.resolve()
    sibling_fes2 = resolved_fes.with_name("fes2" + resolved_fes.suffix)
    resolved_fes2 = sibling_fes2 if sibling_fes2.exists() else resolved_fes
    for alias, src in (("fes", resolved_fes), ("fes2", resolved_fes2)):
        link = bin_dir / (alias + resolved_fes.suffix)
        if link.exists() or link.is_symlink():
            link.unlink()
        try:
            link.symlink_to(src)
        except OSError:
            shutil.copy2(src, link)
    return bin_dir


def make_isolated_env(ws_root: pathlib.Path, bin_dir: pathlib.Path) -> dict[str, str]:
    home = ws_root / "home"
    xdg_cfg = ws_root / "xdg_config"
    xdg_state = ws_root / "xdg_state"
    xdg_cache = ws_root / "xdg_cache"
    fes_cache = ws_root / "fes2_cache"
    for d in (home, xdg_cfg, xdg_state, xdg_cache, fes_cache):
        d.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(
        {
            "HOME": str(home),
            "USERPROFILE": str(home),
            "XDG_CONFIG_HOME": str(xdg_cfg),
            "XDG_STATE_HOME": str(xdg_state),
            "XDG_CACHE_HOME": str(xdg_cache),
            "FES2_CACHE_DIR": str(fes_cache),
            "PATH": f"{bin_dir}{os.pathsep}{env.get('PATH', '')}",
            "NO_COLOR": "1",
        }
    )
    for var in (
        "FES2_CONFIG",
        "FES2_LIBRARY",
        "FES2_FORMAT",
        "FES2_DAEMON_SOCKET",
        "FES2_URL",
        "FES2_TOKEN",
        "FES2_TRUSTED_LIBRARY_FILES",
        "FES2_ACTOR",
        "FES2_AUTHOR",
        "FES2_MODEL_CACHE_DIR",
        "FES2_NO_DAEMON",
    ):
        env.pop(var, None)
    return env


def parse_last_json_object(stdout: str) -> dict[str, object]:
    text = stdout.strip()
    if not text:
        raise ValueError("stdout was empty; expected JSON object for output-keys assertion")
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    last_obj: dict[str, object] | None = None
    idx = 0
    while idx < len(text):
        ch = text[idx]
        if ch == "{":
            try:
                obj, end = decoder.raw_decode(text, idx)
                if isinstance(obj, dict):
                    last_obj = obj
                idx = end
                continue
            except json.JSONDecodeError:
                pass
        idx += 1
    if last_obj is None:
        raise ValueError(f"no JSON object found in stdout:\n{stdout}")
    return last_obj


def has_key_path(obj: dict[str, object], key_path: str) -> bool:
    cur: object = obj
    for part in key_path.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return False
        cur = cur[part]
    return True


def run_doc_file(
    doc_path: pathlib.Path,
    bin_dir: pathlib.Path,
    verbose: bool,
) -> tuple[int, int, list[str]]:
    blocks = extract_doc_blocks(doc_path)
    passed = 0
    skipped = 0
    failures: list[str] = []
    if not blocks:
        return passed, skipped, failures

    rel = doc_path.relative_to(ROOT) if doc_path.is_relative_to(ROOT) else doc_path
    with tempfile.TemporaryDirectory(prefix="fes2-doctest-doc-") as base_tmp:
        ws_idx = 0

        def new_workspace() -> tuple[pathlib.Path, pathlib.Path, dict[str, str]]:
            nonlocal ws_idx
            ws_root = pathlib.Path(base_tmp) / f"ws-{ws_idx}"
            ws_idx += 1
            work_dir = ws_root / "work"
            work_dir.mkdir(parents=True, exist_ok=True)
            return ws_root, work_dir, make_isolated_env(ws_root, bin_dir)

        _ws_root, work_dir, env = new_workspace()

        for block in blocks:
            if block.skip:
                skipped += 1
                if verbose:
                    print(f"SKIP {rel}:{block.line_no}")
                continue
            if block.reset_env:
                _ws_root, work_dir, env = new_workspace()
            if block.repo_root:
                run_cwd = ROOT
            elif block.cwd_rel:
                run_cwd = work_dir / block.cwd_rel
                run_cwd.mkdir(parents=True, exist_ok=True)
            else:
                run_cwd = work_dir

            proc = subprocess.run(
                ["bash", "-euo", "pipefail"],
                input=block.code,
                text=True,
                capture_output=True,
                cwd=str(run_cwd),
                env=env,
                check=False,
            )
            combined = proc.stdout + "\n" + proc.stderr
            errs: list[str] = []
            if proc.returncode != block.expect_exit:
                errs.append(f"expected exit {block.expect_exit}, got {proc.returncode}")
            for expected in block.expect_texts:
                if expected not in combined:
                    errs.append(f"missing expected text {expected!r}")
            if block.output_keys:
                try:
                    payload = parse_last_json_object(proc.stdout)
                    for key in block.output_keys:
                        if not has_key_path(payload, key):
                            errs.append(f"missing expected JSON key {key!r}")
                except ValueError as exc:
                    errs.append(str(exc))

            if errs:
                detail = "; ".join(errs)
                failures.append(
                    f"FAIL {rel}:{block.line_no}: {detail}\n--- stdout ---\n{proc.stdout}\n--- stderr ---\n{proc.stderr}"
                )
            else:
                passed += 1
                if verbose:
                    print(f"PASS {rel}:{block.line_no} ({block.raw_directive})")
    return passed, skipped, failures


def default_doc_files() -> list[pathlib.Path]:
    files: list[pathlib.Path] = []
    readme = ROOT / "README.md"
    if readme.exists():
        files.append(readme)
    docs_dir = ROOT / "docs"
    if docs_dir.exists():
        files.extend(sorted(docs_dir.glob("*.md")))
    return files


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    default_bin = ROOT / "target" / "debug" / ("fes.exe" if os.name == "nt" else "fes")
    parser.add_argument(
        "--fes-bin",
        type=pathlib.Path,
        default=default_bin,
        help="Path to the built `fes` (or `fes2`) executable.",
    )
    parser.add_argument("--verbose", action="store_true", help="Print each executed block.")
    parser.add_argument("files", nargs="*", type=pathlib.Path, help="Markdown files to test.")
    args = parser.parse_args()

    fes_bin = args.fes_bin
    if not fes_bin.is_absolute():
        fes_bin = (pathlib.Path.cwd() / fes_bin).resolve()
    if not fes_bin.exists():
        print(f"ERROR: --fes-bin does not exist: {fes_bin}", file=sys.stderr)
        return 2

    targets = [p.resolve() for p in args.files] if args.files else default_doc_files()
    total_passed = 0
    total_skipped = 0
    all_failures: list[str] = []

    with tempfile.TemporaryDirectory(prefix="fes2-doctest-bin-") as bin_tmp:
        bin_dir = prepare_bin_dir(fes_bin, pathlib.Path(bin_tmp))
        for doc_path in targets:
            passed, skipped, failures = run_doc_file(doc_path, bin_dir, args.verbose)
            total_passed += passed
            total_skipped += skipped
            all_failures.extend(failures)

    for fail in all_failures:
        print(fail, file=sys.stderr)

    print(
        f"doc-tests: {total_passed} passed, {total_skipped} skipped, {len(all_failures)} failed"
    )
    if all_failures:
        return 1
    if total_passed == 0:
        print("ERROR: zero runnable doc-test blocks found", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
