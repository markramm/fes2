---
name: fes2
description: Operate FeS2 (fes2 / fes) knowledge bases directly via CLI with truth-functional verification, WAL leases, and safe commits. Use when working in a repo with kb/ or .fes2-library.toml, querying or patching Markdown notes and ADRs, claiming backlog tickets, or checking stale claims.
---

# FeS2 CLI Workflow (Pi)

Use `fes` (or `fes2`) directly from the shell. Output defaults to JSON when piped (non-TTY) and concise text on a TTY (`--json`, `--jsonl`, `--ids`, `--format markdown`).

1. **Orient first:** Run `fes orient` (or `fes schema -t <type>`) to inspect KBs, declared types, `orient_profiles`, state machines, and epistemic counts. Use `fes kb list` / `fes kb add` / `fes kb discover` to manage registered KBs.
2. **Pull work atomically:** Run `fes queue ready`, then `fes orient <profile> <id> --claim <worker> --ttl 1800` (or `fes queue claim <id> --worker <worker>`). Exit code `4` (`LEASE_HELD`) means another worker holds the active WAL lease. A plain claim is seen on this machine only: it coordinates agents on one host and is not a guard for work that must happen exactly once. If the reply warns that the KB has a Git remote, claim with `--durable`, then commit and push. Never put the cache on a network filesystem (NFS, SMB).
3. **Outline, inspect sections, and capture disjoint CAS hashes:**
   - For large entries, inspect structure first via `fes get <id> --outline`, read targeted spans via `fes section <id> ^block` (or `#heading`) to obtain `value_hash` and `content_hash`, and patch cleanly with `fes patch <id> --replace-block ^block --content "..."`.
   - Use whole-file `--expect-hash <content_hash>`, or disjoint layer guards `--expect-body-hash <body_hash>` (prose edits) and `--expect-frontmatter-hash <frontmatter_hash>` (metadata edits) so concurrent frontmatter/body work never false-conflicts.
   - Search with `fes query "<terms>" --where status=open` (`--ids | fes get -` for batch hydration).
4. **Surgical writes & scoped commits:** Use `fes patch <id> --expect-hash <hash> ...` (preview with `--dry-run`) rather than rewriting whole files. Commit entry Markdown and `.kb/meta/` atomically with `fes commit <id> -m "..."`.
5. **Lint and inspect findings:** Run `fes lint --summary --json` for a per-KB rollup (including broken-link breakdown), or `fes lint --json || true` to inspect full findings without aborting a shell step (`fes lint` exits `5` when `error_count > 0`, `1` when no KB in scope could be read, and `0` when clean or warning-only).
6. **Truth-functional verification & Proviso handoffs:**
   - Positive verification: pass `--source-tier 1A|1B|2` and an external `--source <primary-ref>` to `fes meta verify <id> --target <anchor> ...` (never cite `kb:*` alone or Tier `3` commentary as `verified`). Inspect stale verification anchors with `fes meta stale-diff <id>`.
   - Lockstep `proviso` sweeps: invoke `proviso` with `--exit-zero` (or `PROVISO_EXIT_ZERO=1`) and `--out <path>`, then import clean `VerifiedAbsence` or `Hit` records with `fes meta sweep <id> --from-proviso <path>` (or `--from-proviso -` from stdin).
   - Operational blockers (`AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`) are rejected as sweeps; record them with `fes meta log <id> --kind work-log --note "..."`.

## Exit Codes

- `0`: Healthy success (including zero-hit `fes query` and warning-only `fes lint`).
- `1`: Domain refusal (`NOT_FOUND`, `CONFLICT`, `PERMISSION_DENIED`, `VALIDATION_FAILED`), including `fes lint` when no KB in scope could be read.
- `2`: Usage or invalid argument error, including a `-C` directory that does not exist.
- `3`: Operational I/O or index error.
- `4`: `LEASE_HELD` (claim race lost; pick another ready item).
- `5`: Lint or artifact integrity findings (`fes lint` or `fes artifact verify` with `error_count > 0`; use `fes lint --json || true` to inspect findings).

## Research & Editorial Role Profiles

- **Research worker:** `fes orient research-worker <id> --claim <worker>` loads the focal target, verification/sweep/challenge/work-log tails, and 1-hop supporting/contradicting evidence within `budget_words`.
- **Editorial reviser:** `fes orient editorial-reviser <id>` loads the draft prose, recent `pass_log`/`review`/`comment`/`challenge` ledger records, and linked sources. Record revision passes via `fes meta log <id> --kind pass-log --verdict <outcome> --note "..."`.
- **Editorial fact-checker:** `fes orient editorial-fact-checker <id>` loads draft anchors alongside verification, challenge, sweep, and pass-log tails. Raise discrepancies with `fes meta challenge <id> --target <anchor> --note "..."` and clear them with `fes meta resolve <id> --challenge <rec-id> --note "..."`.

## `kb.yaml` v2 Tips & Anchors

- **`orient_profiles.<name>.budget_words`:** Cap per-session context words (`fes orient <profile> <id> --budget <N>` overrides at runtime), using `sections[].cap_words` and `meta_tail` to bound noisy ledgers.
- **`protocols.claimable`:** Mark work-item types queue-dispatchable by mapping `state`, `dispatchable_states`, `effective_in_progress_state`, `review_state`, `approved_state`, `priority`, and `blocked_by`.
- **`state_machine`:** Declare `field`, `initial`, `settled`, `states`, and directed `transitions` (with optional `reason_required: true`) so invalid transitions fail with `CONFLICT`/`VALIDATION_FAILED`.
- **`.kb/meta/` anchors:** Anchor verifications and challenges precisely to `entry`, `field:<name>`, `^block-id` (`block:^id`), `#heading` (`heading:slug`), or `quote` (with `--quote "..."`) so edits outside an anchor never false-stale unrelated claims.

## Skill Placement & Binary Setup

- Project-local: `fes skill install --target pi` (writes `.pi/skills/fes2/SKILL.md`).
- User-global: `fes skill install --target pi --global` (writes `~/.pi/agent/skills/fes2/SKILL.md`).
- If `fes` is not on `PATH`, tell the user to install it via `curl -fsSL https://raw.githubusercontent.com/markramm/fes2/main/scripts/install.sh | sh` (or `brew tap markramm/fes2 https://github.com/markramm/fes2 && brew install markramm/fes2/fes2`).
