# AGENTS.md

Entry point for any AI agent working on **FeS2** (`fes2`, interactive CLI alias `fes`).

## Project structure (two sibling Git repositories)

The parent workspace contains two independent Git repositories:

1. **`../fes2-kb/`** — Project knowledge base: design principles, ADRs, prior-art synthesis, and milestone backlog.
2. **`./` (`fes2/`)** — Rust implementation repository.

Keep KB updates committed in `../fes2-kb/` and code/test changes committed in `fes2/`. Never stage files with `git add -A`, `git add -u`, or `git add .`—always stage explicit file paths (`git add <path>`).

## Start here before writing code

1. Read [`../fes2-kb/design.md`](../fes2-kb/design.md) — `fes2`'s eleven design principles, non-goals, and architecture map.
2. Read the four governing ADRs in [`../fes2-kb/adrs/`](../fes2-kb/adrs/):
   - [`0001-three-tier-storage-and-companion-meta.md`](../fes2-kb/adrs/0001-three-tier-storage-and-companion-meta.md) — `.md` entries, `.kb/meta/<id>.jsonl` hash-anchored companion ledger, SQLite WAL derived index & TTL leases, and byte-preserving YAML 1.1/1.2 patch rules.
   - [`0002-declarative-schemas-and-extensible-protocols.md`](../fes2-kb/adrs/0002-declarative-schemas-and-extensible-protocols.md) — 100% declarative `kb.yaml` v2 schemas and the 5-seam Protocol architecture (`temporal`, `locatable`, `claimable`, `verifiable`, `connective`, `identifiable`, `financial`, `synthesizing` + YAML protocol packs).
   - [`0003-surfaces-verb-algebra-and-contracts.md`](../fes2-kb/adrs/0003-surfaces-verb-algebra-and-contracts.md) — CLI, localhost REST+SSE, lean MCP, Phase-2 LSP, role-profiled `orient`, index-free `commit`, and named library profiles.
   - [`0004-search-seam-epistemic-verdicts-and-spike.md`](../fes2-kb/adrs/0004-search-seam-epistemic-verdicts-and-spike.md) — `SearchBackend` trait, epistemic `match`/`searched`/`not_searched` verdicts, and the 28k-file benchmark spike.
3. Check the active milestone in [`../fes2-kb/backlog/`](../fes2-kb/backlog/).

## Non-negotiable engineering rules

- **Respect user bytes:** Never parse an existing `.md` file into a struct and re-serialize its frontmatter. Every edit goes through the span-preserving patch writer with `blake3` `content_hash` CAS.
- **One rule, one enforcement point:** Services accept a resolved `KbHandle`, never raw KB name strings. Every transport translates into the single `Engine` request/outcome/`FesError` algebra.
- **Protocol conformance:** Every compiled `Protocol` module must pass the shared protocol conformance test suite (zero byte mutation on index, rebuild equivalence, scope isolation, typed refusals).
- **Local library isolation:** `.fes2-library.toml` scopes commands run inside `fes2/` to `../fes2-kb` so development and tests never touch production KBs.
