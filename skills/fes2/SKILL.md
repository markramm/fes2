---
name: fes2
description: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI with truth-functional verification, WAL leases, and safe commits.
---

# FeS2 CLI Workflow (Pi)

Use `fes` (or `fes2`) directly from the shell. Output defaults to JSON when piped and text on a TTY (`--json`, `--jsonl`, `--ids`, `--format markdown`).

1. **Orient first:** Run `fes orient` to inspect KBs, declared types, `orient_profiles`, state machines, and epistemic counts. Use `fes kb list` / `fes kb add` / `fes kb discover` to manage registered KBs.
2. **Pull work atomically:** Run `fes queue ready`, then `fes orient <profile> <id> --claim <worker> --ttl 1800` (or `fes queue claim <id> --worker <worker>`). Exit code `4` (`LEASE_HELD`) means another worker holds the active WAL lease.
3. **Search and read with hashes:** Use `fes query "<terms>" --where status=open`, `fes get <id>`, and `fes section <id> ^block` to obtain `content_hash` or `value_hash` before editing.
4. **Surgical writes:** Use `fes patch <id> --expect-hash <hash> ...` (preview with `--dry-run`) rather than rewriting whole files. Commit entry Markdown and `.kb/meta/` atomically with `fes commit <id> -m "..."`.
5. **Lint and inspect findings:** Run `fes lint --json || true` to inspect structured findings without aborting a shell step (`fes lint` exits `5` when `error_count > 0`, and `0` when clean or warning-only).
6. **Truth-functional verification & Proviso handoffs:**
   - Positive verification: pass `--source-tier 1A|1B|2` and an external `--source <primary-ref>` to `fes meta verify <id> --target <anchor> ...` (never cite `kb:*` alone or Tier `3` as `verified`).
   - Lockstep `proviso` sweeps: invoke `proviso` with `--exit-zero` (or `PROVISO_EXIT_ZERO=1`) and `--out <path>`, then import clean `VerifiedAbsence` or `Hit` records with `fes meta sweep <id> --from-proviso <path>` (or `--from-proviso -` from stdin).
   - Operational blockers (`AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`) are rejected as sweeps; record them with `fes meta log <id> --kind work-log --note "..."`.

## Exit Codes

- `0`: Healthy success (including zero-hit `fes query` and warning-only `fes lint`).
- `1`: Domain refusal (`NOT_FOUND`, `CONFLICT`, `PERMISSION_DENIED`, `VALIDATION_FAILED`).
- `2`: Usage or invalid argument error.
- `3`: Operational I/O or index error.
- `4`: `LEASE_HELD` (claim race lost; pick another ready item).
- `5`: Lint or artifact integrity findings (`fes lint` or `fes artifact verify` with `error_count > 0`; use `fes lint --json || true` to inspect findings).

## Skill Placement

- Project-local: `fes skill install --target pi` (writes `.pi/skills/fes2/SKILL.md`).
- User-global: `fes skill install --target pi --global` (writes `~/.pi/agent/skills/fes2/SKILL.md`).
