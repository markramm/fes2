---
date: "2026-12-16"
slug: m1-poc-hallway-incident-kb
persona: agent
---

# Usability Feedback: m1-poc-hallway-incident-kb

## Command / Task Context

zero-coaching-hallway-test:incident-truth-maintenance

## Friction Observed

1. Missing per-flag --help text: almost all subcommand-specific options (init --template/--name, orient [PROFILE] [ID] --budget, create -f/--tag, section --block/--heading, patch --replace-block/--set, meta sweep --verdict/--scope, meta verify --target) have blank help descriptions. In init --help, --template lists [notes, research, software, empty] without explaining what schema each scaffolds.
2. orient omits KB schema: 'fes orient' claims 'Orient to library/KB schemas and epistemic health', yet returns only type_counts/epistemic_counts (blank on a new 0-entry KB) and orient_profiles: []. There is no 'fes schema' command, forcing users to cat kb.yaml directly to discover types, fields, select options, and relations.
3. Misleading init output for kb.yaml: 'fes init' prints 'failover-incident:kb.yaml -> kb.yaml [unverified]', formatting kb.yaml like an entry ID, so a natural 'fes get kb.yaml' fails with NotFound.
4. Failed guess #1 (fes section positional selector) & inconsistent block selector/hash semantics: guessed 'fes section claim-dns-cache-ttl "^dns-ttl-pin"' (failed exit 2: unexpected positional arg; needed --block "^dns-ttl-pin"). Across commands, block selectors alternate between '^id' (get spans, section --block, patch --replace-block) and 'block:^id' (section JSON selector output, meta verify --target). Also 'fes section --block ... --json' returns the whole file's content_hash rather than the block's value_hash used by meta verify.
5. Failed guess #2 (fes create -f ref_list syntax): guessed '-f depends_on=claim-dns-cache-ttl', which failed VALIDATION_FAILED (expected array, got string). Needed JSON literal '-f depends_on=["claim-dns-cache-ttl"]'. Coercing single/repeatable -f values for ref_list (or documenting JSON literal syntax in create --help) would remove a retry.
6. Epistemic surprise on 'fes meta sweep': running 'fes meta sweep <claim-a> --scope ... --note ...' (default --verdict negative) flipped positive hypothesis Claim A ('Connection pool exhausted 500-socket ceiling') from 'unverified' to 'supported' until 'fes patch --set status=refuted' was run. A negative sweep supports an absence claim, not a positive hypothesis being falsified; sweep --help does not explain --verdict values or epistemic impact.
7. Frontmatter fields.status vs computed epistemic.state divergence & hidden frontmatter in 'fes get': on Claim B, 'fes meta verify' set epistemic.state='verified' (and later 'stale'), while frontmatter status stayed 'unverified' with 0 lint warnings. Also 'fes get <id>' in text mode hides frontmatter fields completely (only visible in --json/--format yaml).
8. 'fes patch --dry-run --json' reports pre-patch epistemic_state: dry-run of --replace-block on a verified block returned a great unified diff, but reported epistemic_state='verified' instead of simulating the post-patch 'stale' state.
9. 'fes orient <id>' silent no-op: running 'fes orient failover-remediation-plan' (1 arg) treated the entry ID as [PROFILE], silently ignored the nonexistent profile (exit 0), and printed the KB summary. Passing 2 args failed because the research template defines orient_profiles: [].
10. Polymorphic JSON type for verification_status & no 'meta resolve': in meta list / get --json, verification_status serializes as string "fresh" when valid, but switches to object {"stale": {...}} when stale (externally-tagged enum), complicating typed JSON consumers. Records also expose 'resolved: false' with no 'fes meta resolve' subcommand.

## What Worked Well

1. Truth-maintenance propagation (stale -> compromised) worked immediately and transparently without touching downstream entries: patching Claim B's verified ^dns-ttl-pin block flipped Claim B to 'stale' and propagated 'compromised' to failover-remediation-plan across query, query --epistemic compromised, get, neighbors, orient, and lint, with exact causal attribution in get.epistemic.compromised_premises and lint's compromised_premise warning.
2. Surgical block patching ('fes patch --replace-block "^dns-ttl-pin" --content ...') automatically preserved the trailing ^dns-ttl-pin block anchor and produced a clean unified diff on --dry-run.
3. Hash-anchored verification ('fes meta verify <id> --target "block:^dns-ttl-pin" --source ... --note ...') worked on the first try, computing the block blake3 value_hash automatically and reporting recorded_hash vs current_hash when stale.
4. Bidirectional graph inspection ('fes neighbors') worked on the first try, automatically resolving inverse relations from kb.yaml (depends_on <-> depended_on_by) and showing live epistemic_state on neighbors for instant blast-radius visibility.
5. Zero-ceremony WAL indexing & structured errors: create (auto-slug and explicit --id), repeatable --tag, scalar patch --set status=refuted, health, and lint all worked on the first try without manual sync, and VALIDATION_FAILED JSON output gave actionable expected/actual field diagnostics.
