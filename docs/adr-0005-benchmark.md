# ADR-0005 Coding-Agent Loop Benchmark

Reproducible comparison of raw `grep` / full-file-read agent loops against `fes orient`, `fes query` + `fes links`, and `fes meta stale-diff` on token spend, CLI wall-clock latency, and stale-claim catch rate.

## Reproduce

```bash
python3 benches/adr0005_loop_benchmark.py --runs 5
# Or emit machine-readable JSON:
python3 benches/adr0005_loop_benchmark.py --runs 5 --json
```

The script (`benches/adr0005_loop_benchmark.py`) uses only the Python standard library and runs `fes` with `FES2_NO_DAEMON=1` (cold CLI process per call). The stale-claim probe runs in an isolated temporary directory with a separate `XDG_CACHE_HOME` so it never mutates `kb/` or the default cache.

## Measured Results (2026-12-22, Apple silicon macOS)

Corpus: `kb` (167 entries) | Binary: `fes 0.1.0 (ca600c8, api=v2, schema=v2, index=v305)` | Runs per cell: 5

| Workflow | Approach | Bytes | Est. Tokens (chars/4) | Median Latency (ms) | Stale Catch |
| :--- | :--- | ---: | ---: | ---: | :--- |
| Orient KB | raw (`kb.yaml` + listing) | 19,280 | 4,820 | 1.4 | n/a |
| Orient KB | `fes orient --format json` | 9,282 | 2,321 | 10.4 | n/a |
| Orient KB | `fes orient --format text` | 1,377 | 345 | 9.9 | n/a |
| Find `stale` + links | raw (grep + read all matching `.md` files) | 193,290 | 48,282 | 4.4 | n/a |
| Find `stale` + links | `fes query --limit 5` + `fes links` (JSON) | 7,748 | 1,937 | 19.4 | n/a |
| Stale-claim check | raw (grep + read matched `.md`) | 67 | 17 | 0.2 | n/a (no verification ledger) |
| Stale-claim check | `fes meta stale-diff runbook` (JSON) | 1,064 | 266 | 7.6 | 1/1 (exact before/after diff) |

## Key Takeaways

- **Orientation:** Compared to reading `kb.yaml` and the `.md` entry listing (what `fes orient` summarizes; prose such as `design.md` is excluded because `orient` does not return it), `fes orient --format json` cuts context by **2.1×** (4,820 → 2,321 est. tokens), and `--format text` cuts it by **14.0×** (4,820 → 345 est. tokens).
- **Search + backlinks:** Ranked `fes query --limit 5` + `fes links` cuts context by **24.9×** (48,282 → 1,937 est. tokens) compared to reading every `.md` file matching `stale`.
- **Stale-claim detection:** Plain text search has no verification ledger to compare hashes against (`n/a`); `fes meta stale-diff` catches the mutated claim (`1/1`) with the exact before/after line diff in 266 est. tokens.
- **Latency tradeoff:** Local raw file reads run in 0.2–4.4 ms in-process; cold `fes` CLI invocations (`FES2_NO_DAEMON=1`) add 7.6–19.4 ms of subprocess startup and index check — negligible compared to a single LLM turn.

## Methodology & Limitations

- Token counts use the deterministic `ceil(len(chars) / 4)` heuristic so anyone can reproduce exact numbers without an external tokenizer dependency.
- The raw `orient` baseline reads `kb.yaml` and the `.md` file listing only; prose docs like `design.md` are excluded because `fes orient` does not replace reading them.
- The raw search baseline reads every matching file in full (upper bound if an agent does not manually cap reads or slice excerpts).
- Latency cells reflect cold CLI invocations on local SSD (macOS arm64); daemon mode (`fes2 serve`) and MCP sessions avoid per-call subprocess startup.
- Stale-claim probe tests a single-line post-verification edit on a 10-entry scratch KB anchored with `^sla`. The raw baseline is marked `n/a` rather than a catch rate because plain grep has no ledger to inspect.
