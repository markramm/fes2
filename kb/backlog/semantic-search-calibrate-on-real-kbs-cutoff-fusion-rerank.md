---
id: semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank
title: "Calibrate semantic search on real KBs: hybrid fusion, rerank value and default mode"
type: backlog_item
effort: M
kind: feature
milestone: M5
priority: medium
rank: 0
status: deferred
touches:
  - fes2-index
  - fes2-surfaces
tags:
  - search
subtask_of: m4-editor-lsp-and-polish
---

# Calibrate semantic search on real KBs: hybrid fusion, rerank value and default mode

## Decision (2026-12-22)

Split. The configurable cutoff is accepted for M4 as [[semantic-cutoff-configurable-per-kb-and-query]]. The rest is deferred to M5. The two open questions below stay open.

## Problem

[[spike-search-backend-benchmark]] chose `tau_cos=0.38`, RRF hybrid fusion and opt-in `--rerank` on a deterministic synthetic corpus. Measured on real migrated KBs, semantic search helps a lot on one kind of KB and hurts on another, and three of those settings do not hold up.

## Measurement (main @ 3369a86, default features)

Hand-written plain-language questions that avoid the target entry's own wording, one labelled target each, plus a few keyword queries. Rank of the target in the top 10, cold CLI.

**Timeline KB (7.8k short single-event entries), 14 questions + 4 keyword queries**

| Mode | Question hit@1 | hit@5 | MRR | Keyword hit@1 | ms/query |
|---|---|---|---|---|---|
| lexical | 6/14 | 10/14 | 0.54 | 3/4 | 131 |
| semantic | 10/14 | 13/14 | 0.77 | 4/4 | 350 |
| hybrid | 10/14 | 13/14 | 0.79 | 3/4 | 369 |
| hybrid --rerank | 8/14 | 13/14 | 0.75 | 3/4 | 624 |

**Project/dev KB (1k entries: long multi-topic ADRs, many backlog items sharing vocabulary), 16 questions + 6 keyword queries**

| Mode | Question hit@1 | hit@5 | MRR | Keyword hit@1 | ms/query |
|---|---|---|---|---|---|
| lexical | 6/16 | 8/16 | 0.42 | 4/6 | 31 |
| semantic | 2/16 | 7/16 | 0.25 | 5/6 | 176 |
| hybrid | 2/16 | 8/16 | 0.27 | 6/6 | 187 |
| hybrid --rerank | 3/16 | 9/16 | 0.34 | 6/6 | 721 |

Small hand-labelled sets with one target each; treat as directional.

## Findings

1. **The fixed cutoff hides real answers.** On the dev KB, two reasonable questions returned `match=None total=0` (for example "what checklist must a ticket meet before work starts and before it counts as finished", whose answer is the Definition of Ready/Done ADR). Another returned one hit. `DEFAULT_TAU_COS` (`crates/fes2-index/src/semantic_embed.rs:13`) cannot be changed from the CLI, `kb.yaml` or MCP.
2. **Hybrid never beats the better single mode.** On the timeline it equals semantic; on the dev KB it falls to semantic's level (hit@1 2/16) instead of keeping lexical's 6/16. RRF over legs of very different quality drags the result toward the weak leg.
3. **`--rerank` did not help on either KB** and adds 250 to 530 ms per cold query.
4. **Long entries embed poorly.** Dev-KB hits carry `body_truncated_by_model`; the ADRs that should answer are outranked by backlog items that discuss the same topic in a single passage.

## Proposal

- When semantic returns nothing above the cutoff, say how many hits fell just below it and how to see them, instead of only `match=None`.
- Revisit fusion: weight legs, or fall back to the better leg when one leg's top scores are weak; decide with a real-KB eval rather than the synthetic one.
- Add a real-corpus eval harness (redacted query sets plus labelled targets from at least a timeline KB and a dev KB) next to `benches/search-spike/`, and re-run the spike's calibration on it.
- Document in `--help` and the agent skill: semantic/hybrid for plain-language questions on research and timeline KBs; lexical for exact names, identifiers and dev KBs; `--rerank` only when measured to help.

## Open questions for the maintainer

- Should the default `--mode` stay `lexical`, or become per-KB (`kb.yaml` `search.default_mode`)?
- Keep `--rerank` and its model, or drop it until a real corpus shows a gain?

## Acceptance Criteria

- An eval harness with at least two real-shaped corpora shows hybrid at least matching the better single leg on hit@1 and MRR.
- `--help` and the skill state when to use each mode.
