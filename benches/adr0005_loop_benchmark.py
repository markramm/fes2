#!/usr/bin/env python3
"""Reproducible ADR-0005 benchmark: raw grep/read loops vs. `fes` CLI loops.

Measures emitted bytes, estimated tokens (chars / 4), median wall-clock latency
across repeated runs, and stale-claim catch rate on the dogfooded `kb/` corpus
and an isolated temporary copy for the single-line stale-edit probe.

Usage:
    python3 benches/adr0005_loop_benchmark.py
    python3 benches/adr0005_loop_benchmark.py --runs 7 --fes-bin fes --json
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Callable


def estimate_tokens(text: str) -> int:
    """Deterministic chars/4 heuristic so runs reproduce without a tokenizer."""
    return max(1, (len(text) + 3) // 4) if text else 0


def median_ms(fn: Callable[[], str], runs: int) -> tuple[float, str]:
    out = ""
    samples = []
    for _ in range(runs):
        t0 = time.perf_counter()
        out = fn()
        samples.append((time.perf_counter() - t0) * 1000.0)
    return statistics.median(samples), out


def run_cmd(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> str:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    return proc.stdout


def raw_orient(kb_dir: Path) -> str:
    """Schema + entry listing only (matching what `fes orient` summarizes)."""
    parts = [(kb_dir / "kb.yaml").read_text(encoding="utf-8")]
    listing = sorted(
        str(p.relative_to(kb_dir))
        for p in kb_dir.rglob("*.md")
        if ".kb" not in p.parts
    )
    parts.append("\n".join(listing))
    return "\n".join(parts)


def raw_grep_and_read(kb_dir: Path, term: str) -> str:
    matches: list[Path] = []
    needle = term.lower()
    for p in sorted(kb_dir.rglob("*.md")):
        if ".kb" in p.parts:
            continue
        text = p.read_text(encoding="utf-8")
        if needle in text.lower():
            matches.append(p)
    return "\n".join(p.read_text(encoding="utf-8") for p in matches)


def setup_stale_probe(tmp: Path, fes_bin: str, env: dict[str, str]) -> tuple[Path, str]:
    kb = tmp / "notes"
    kb.mkdir(parents=True, exist_ok=True)
    for i in range(9):
        (kb / f"service-{i}.md").write_text(
            f"# Service {i}\n\nKeep p99 latency under {100 + i * 10}ms. ^sla\n",
            encoding="utf-8",
        )
    target = kb / "runbook.md"
    target.write_text(
        "# Production Runbook\n\nKeep rollback latency under 60 seconds. ^sla\n",
        encoding="utf-8",
    )
    run_cmd(
        [
            fes_bin,
            "-C",
            str(kb),
            "meta",
            "verify",
            "runbook",
            "--target",
            "^sla",
            "--source-tier",
            "1A",
            "--source",
            "load-test-2026-12",
            "--note",
            "Measured p99 41s",
        ],
        cwd=tmp,
        env=env,
    )
    # Single-line human edit after verification.
    target.write_text(
        "# Production Runbook\n\nKeep rollback latency under 90 seconds. ^sla\n",
        encoding="utf-8",
    )
    return kb, "rollback latency"


def format_markdown(rows: list[dict[str, object]], meta: dict[str, object]) -> str:
    lines = [
        f"Corpus: `{meta['kb_path']}` ({meta['entry_count']} entries) | "
        f"Binary: `{meta['fes_version']}` | Runs per cell: {meta['runs']}",
        "",
        "| Workflow | Approach | Bytes | Est. Tokens (chars/4) | Median Latency (ms) | Stale Catch |",
        "| :--- | :--- | ---: | ---: | ---: | :--- |",
    ]
    for r in rows:
        lines.append(
            f"| {r['workflow']} | {r['approach']} | {r['bytes']:,} | "
            f"{r['est_tokens']:,} | {r['median_ms']:.1f} | {r['stale_catch']} |"
        )
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kb", default="kb", help="Path to KB directory (default: kb)")
    parser.add_argument("--fes-bin", default="fes", help="Path to fes binary (default: fes)")
    parser.add_argument("--term", default="stale", help="Query term for workflow B")
    parser.add_argument("--runs", type=int, default=5, help="Timed runs per cell (default: 5)")
    parser.add_argument("--json", action="store_true", help="Emit JSON instead of Markdown")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    kb_dir = (repo_root / args.kb).resolve()
    # Resolve relative paths (e.g. target/release/fes) before subprocess calls run in temp dirs.
    fes_bin = (
        str(Path(args.fes_bin).resolve())
        if os.sep in args.fes_bin or (os.altsep and os.altsep in args.fes_bin)
        else args.fes_bin
    )
    base_env = {**os.environ, "FES2_NO_DAEMON": "1"}

    entry_count = sum(1 for p in kb_dir.rglob("*.md") if ".kb" not in p.parts)
    fes_version = run_cmd([fes_bin, "--version"], cwd=repo_root, env=base_env).strip()

    rows: list[dict[str, object]] = []

    def record(workflow: str, approach: str, fn: Callable[[], str], stale_catch: str) -> str:
        ms, out = median_ms(fn, args.runs)
        b = len(out.encode("utf-8"))
        rows.append(
            {
                "workflow": workflow,
                "approach": approach,
                "bytes": b,
                "est_tokens": estimate_tokens(out),
                "median_ms": round(ms, 2),
                "stale_catch": stale_catch,
            }
        )
        return out

    # Workflow A: Agent orientation
    record("Orient KB", "raw (`kb.yaml` + listing)", lambda: raw_orient(kb_dir), "n/a")
    record(
        "Orient KB",
        "`fes orient --format json`",
        lambda: run_cmd([fes_bin, "-C", str(kb_dir), "orient", "--format", "json"], repo_root, base_env),
        "n/a",
    )
    record(
        "Orient KB",
        "`fes orient --format text`",
        lambda: run_cmd([fes_bin, "-C", str(kb_dir), "orient", "--format", "text"], repo_root, base_env),
        "n/a",
    )

    # Workflow B: Ranked search + backlinks
    record(
        f"Find `{args.term}` + links",
        "raw (grep + read all matching `.md` files)",
        lambda: raw_grep_and_read(kb_dir, args.term),
        "n/a",
    )
    q_out = record(
        f"Find `{args.term}` + links",
        "`fes query --limit 5` + `fes links` (JSON)",
        lambda: (
            (q := run_cmd(
                [fes_bin, "-C", str(kb_dir), "query", args.term, "--limit", "5", "--format", "json"],
                repo_root,
                base_env,
            ))
            + run_cmd(
                [
                    fes_bin,
                    "-C",
                    str(kb_dir),
                    "links",
                    json.loads(q)["hits"][0]["id"],
                    "--format",
                    "json",
                ],
                repo_root,
                base_env,
            )
        ),
        "n/a",
    )
    del q_out

    # Workflow C: Detect stale verified claim after a single-line edit
    with tempfile.TemporaryDirectory() as tmp_str:
        tmp = Path(tmp_str)
        probe_env = {**base_env, "XDG_CACHE_HOME": str(tmp / "cache")}
        probe_kb, needle = setup_stale_probe(tmp, fes_bin, probe_env)
        record(
            "Stale-claim check",
            "raw (grep + read matched `.md`)",
            lambda: raw_grep_and_read(probe_kb, needle),
            "n/a (no verification ledger)",
        )
        stale_out = record(
            "Stale-claim check",
            "`fes meta stale-diff runbook` (JSON)",
            lambda: run_cmd(
                [fes_bin, "-C", str(probe_kb), "meta", "stale-diff", "runbook", "--format", "json"],
                tmp,
                probe_env,
            ),
            "0/1",
        )
        parsed = json.loads(stale_out)
        if parsed.get("stale_count", 0) >= 1:
            rows[-1]["stale_catch"] = "1/1 (exact before/after diff)"

    meta = {
        "kb_path": args.kb,
        "entry_count": entry_count,
        "fes_version": fes_version,
        "runs": args.runs,
        "term": args.term,
    }
    if args.json:
        print(json.dumps({"meta": meta, "results": rows}, indent=2))
    else:
        print(format_markdown(rows, meta))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
