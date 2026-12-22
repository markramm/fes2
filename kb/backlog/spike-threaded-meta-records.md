---
id: spike-threaded-meta-records
title: "Spike (exploratory): threaded meta records as a core .kb/meta/ capability, after Allura's materialized-path threads"
type: backlog_item
kind: spike
status: proposed
priority: low
effort: S
tracks:
  - adr-0001
touches:
  - fes2-model
  - fes2-engine
  - fes2-index
tags:
  - spike
  - exploratory
  - meta
  - threads
  - fact-check
  - editorial
  - prior-art-allura
---

# Spike (exploratory): threaded meta records as a core `.kb/meta/` capability

> **This is an exploration, not a decision.** The point is to learn whether the idea holds up. A spike that ends in "don't do this" or "not yet" is a successful outcome. Nothing here changes `docs/meta-format.md`, the conformance vectors, or any ADR. Any change to the format goes through its own ticket and ADR amendment afterwards.

## Background and prior art

In Apache Allura, comments were artifacts like everything else, all stored in Mongo. Threading came from a materialized path: each post had a slash-delimited `slug` and a `full_slug` built from a timestamp and slug at each level. One prefix query returned a whole subthread, and sorting by `full_slug` put it in threaded display order with minimal queries. (Prior art from the maintainer, who led Allura's design at SourceForge.)

In FeS2 today, `comment` and `review` records sit in `.kb/meta/<encoded-id>.jsonl`. They have an `id` (`m-<ms>-<seq>`) and an optional `supersedes`, but no reply structure. They can't be searched (FTS covers entry columns only) or addressed from a link.

The ledger already contains threads that aren't modeled as threads: a `challenge` and its resolution record (`resolved: true`), a verification that `supersedes` an earlier one, a review and the author's response, a fact-checker's query and the editor's answer. Each is connected today by a one-off field, or not at all.

The idea worth testing has two parts:

- **Threading is a core primitive for every record kind, not a comment feature.** Fact checkers, editors, reviewers and agents all need "this record answers that one." A thread can mix kinds: a `challenge` answered by a `verification`, a `review` answered by a `pass_log`.
- **It may be nearly free in FeS2.** All of an entry's meta already sits in one file, so the Allura trick becomes: read the file, sort by path, and you have every thread on the entry, with no index query.

In keeping with FeS2 as a toolkit (Werkzeug, not Allura), the core would own thread *structure, ordering, addressing and open/closed state*. Threaded display, notifications and digests stay in the apps built on top.

## Questions to explore

0. **Generality.** Can one threading mechanism cover every kind (`challenge`, `verification`, `review`, `comment`, `pass_log`, `work_log`, `sweep`) and mixed-kind threads? Walk real workflows end to end: fact-check query → editor answer → re-verification; challenge → counter-evidence → resolution; review → revision `pass_log` → re-review. Could the existing `supersedes` and `resolved` fields become special cases of the thread structure, or must they stay separate?
1. **Threading.** Does an optional path key on meta records (Allura-style: a random slug at each level, plus a timestamped sort key) give correct threaded order from one file read and a lexical sort? How does it compare with a plain `reply_to` record id that is resolved in memory?
2. **Concurrent appends and merging.** One file per entry avoids conflicts *between* entries. But two branches appending comments to the *same* entry both add lines at the end of the file, and git flags that as a conflict. If display order comes from the sort key and not from line order, is a `merge=union` driver for `.kb/meta/*.jsonl` safe? Look specifically at the delete-boundary rule (the last `work_log` with `verdict: deleted`), which *does* depend on line order today, and at `supersedes`. (No merge driver turned up in `crates/` or `docs/` on a quick search; confirm.)
3. **Sub-entry addressing.** Could a comment get a stable address such as `<entry-id>#c/<path>` that `[[links]]` and citations resolve, while staying meta (not an entry, not in the author's file, consistent with ADR-0001 / Pyrite ADR-0055)?
4. **Findability.** Is an opt-in FTS leg over meta `note` text, keyed by entry id plus record path and clearly labeled as meta (like the planned `source_artifact` layer), worth its cost? Does it pollute ranked entry search?
5. **Format cost.** Records already have `id`. Would the path need a new optional envelope key, or can it live in `data` under the current `meta_format_version: 1`? What would the conformance vectors in `[[meta-format-spec-and-conformance-vectors]]` need?
6. **Is it worth it?** Do real KBs (desk, drafts, cascade-research, daily-capture/canon-validate fact-check records) actually have back-and-forth exchanges, including ones now buried in frontmatter logs like `fact_check_log` and `editorial_notes`? Check before building anything.
7. **Thread state and the epistemic lattice.** Should a thread have a computed state (open / answered / resolved)? How does that interact with `EpistemicState`: does an open challenge thread mean `contested` and a resolved one clear it, and is that already what the `resolved` flag does? Does resolution need a capability distinct from `meta:append` (who is allowed to close a thread)?

## Method (suggested, adjust freely)

- Measure how many records per entry exist by kind in shadow-migrated KBs, and how many are implicitly replies (resolutions, superseding verifications, responses to reviews). Include exchanges still embedded in frontmatter logs in drafts and editorial KBs.
- In a scratch KB only, prototype path keys plus a reader-side sort. Simulate two branches appending to one entry's meta file and merge them with and without `merge=union`.
- Sketch, without implementing, how `#c/<path>` would resolve in the link parser and lint.

## Out of scope

- Any change to the meta-format spec, conformance vectors, ADRs, or shipped CLI/MCP surface.
- Per-entry subscriptions and notifications (a separate idea from the same Allura comparison).

## Acceptance Criteria

- A short findings note in `notes/` answers the questions above, including the evidence from real KBs and at least one end-to-end editorial or fact-check workflow.
- A recommendation that is explicitly one of: pursue (with a proposed follow-up ticket and the ADR touchpoints), pursue a smaller piece (e.g., union merge only), or drop/defer, with reasons.
- No changes to production KBs, the meta format, or shipped behavior.
