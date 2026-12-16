---
date: "2026-12-16"
slug: m1-poc-hallway-incident-kb
persona: agent
---

# Usability Feedback: m1-poc-hallway-incident-kb

## Command / Task Context

zero-coaching-hallway-test:incident-truth-maintenance

## Friction Observed

1. `[fixed fc45c4c]` Missing per-flag `--help` text: almost all subcommand-specific options lacked help descriptions and `--template` did not explain what each starter template scaffolds. *(Per-flag descriptions and template summaries added in `fc45c4c`; `EXAMPLES` blocks tracked for Phase 3.)*
2. `[tracked phase-3]` `orient` omits KB schema: `fes orient` still omits the detailed schema on an empty KB and there is no `fes schema [type]` subcommand yet, forcing users to read `kb.yaml` directly to inspect select options and relations.
3. `[fixed fc45c4c]` Misleading `init` output for `kb.yaml`: `fes init` formatted `kb.yaml` like an entry ID, causing guesses of `fes get kb.yaml` (`NotFound`); fixed to print path + template + types cleanly.
4. `[fixed fc45c4c | tracked phase-3]` Failed guess #1 (`fes section` positional selector) & inconsistent block selector/hash semantics: positional `fes section <id> <selector>` and exact `value_hash` output shipped in `fc45c4c`; unifying `^id` vs `block:^id` syntax across all commands is tracked for Phase 3.
5. `[fixed fc45c4c]` Failed guess #2 (`fes create -f` `ref_list` syntax): `-f depends_on=claim-dns-cache-ttl` failed instead of coercing a single scalar into `list`/`ref_list`; auto-coercion for single scalars and repeatable `-f` values landed in `fc45c4c`.
6. `[fixed fc45c4c]` Epistemic surprise on `fes meta sweep`: default `--verdict negative` promoted a positive hypothesis from `unverified` to `supported`. Fixed in `fc45c4c` so `--verdict negative` logs coverage without promoting to `supported` (`supports_absence` / `corroborates` required), plus explicit verdict help text and governed in `ADR-0008`.
7. `[tracked phase-3 / adr-0008]` Frontmatter `fields.status` vs computed `epistemic.state` divergence & hidden frontmatter in `fes get`: `fes get` text mode still hides frontmatter fields, and `status: verified` vs `epistemic_state` lint mismatch warning is specified in `ADR-0008` / Phase 3.
8. `[fixed fc45c4c]` `fes patch --dry-run --json` reported pre-patch `epistemic_state`: dry-run now simulates post-patch `Refuted` / `Stale` state cleanly without touching disk.
9. `[fixed fc45c4c]` `fes orient <id>` silent no-op: single positional argument `fes orient <id>` now resolves entry focal context cleanly and refuses unknown profiles with an actionable error.
10. `[tracked m2a / phase-3]` Polymorphic JSON type for `verification_status` & no `meta resolve`: `verification_status` still serializes string `"fresh"` vs object `{"stale": ...}` and `meta resolve` is tracked alongside `ADR-0008` two-pass ledger support in `M2a` / Phase 3.

## What Worked Well

1. Truth-maintenance propagation (`stale -> compromised`) worked immediately and transparently without touching downstream entries: patching Claim B's verified `^dns-ttl-pin` block flipped Claim B to `stale` and propagated `compromised` to `failover-remediation-plan` across `query`, `query --epistemic compromised`, `get`, `neighbors`, `orient`, and `lint`, with exact causal attribution in `get.epistemic.compromised_premises` and `lint`'s `compromised_premise` warning.
2. Surgical block patching (`fes patch --replace-block "^dns-ttl-pin" --content ...`) automatically preserved the trailing `^dns-ttl-pin` block anchor and produced a clean unified diff on `--dry-run`.
3. Hash-anchored verification (`fes meta verify <id> --target "block:^dns-ttl-pin" --source ... --note ...`) worked on the first try, computing the block `blake3` `value_hash` automatically and reporting `recorded_hash` vs `current_hash` when stale.
4. Bidirectional graph inspection (`fes neighbors`) worked on the first try, automatically resolving inverse relations from `kb.yaml` (`depends_on <-> depended_on_by`) and showing live `epistemic_state` on neighbors for instant blast-radius visibility.
5. Zero-ceremony WAL indexing & structured errors: `create` (auto-slug and explicit `--id`), repeatable `--tag`, scalar patch `--set status=refuted`, `health`, and `lint` all worked on the first try without manual sync, and `VALIDATION_FAILED` JSON output gave actionable expected/actual field diagnostics.
