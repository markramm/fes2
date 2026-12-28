---
id: review-claims-git-span-pinning-and-meta-compaction
title: Git-span freshness for review claims and .kb/meta/ review-ledger compaction/hiding
type: backlog_item
summary: "Support git:<sha>:<path> + L<start>-L<end> freshness checks in fes meta verify/stale-diff and compact/hide settled review claims from active orient budgets while preserving full history in Git."
effort: M
kind: feature
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0008
tags:
  - epistemics
  - review
  - git
  - compaction
  - meta
---

# Git-Span Pinning for Review Claims & `.kb/meta/` Compaction

## Motivation
`fes meta verify` already accepts `--source`, `--locator`, `--excerpt`, and `--source-tier 1A`, which allows code-review claims to cite a specific Git commit and source span (e.g., `--source git:0d0ad64:src/core/conduct.ts --locator L191-L242`).

Two missing capabilities would make review claims first-class and keep long-lived entries clean:
1. **Git-span freshness:** Detect when later commits modify the pinned source span so review claims (and spec invariants backed by code) automatically go `stale` with a before/after diff.
2. **Compaction / hiding of settled review claims:** Once a review round is superseded or approved, hide or compact old review claims and noisy ledger tails out of active `orient` / default views—with zero provenance loss, because the full uncompacted `.kb/meta/<id>.jsonl` ledger and its pinned commits remain permanently in Git history.

## Scope
1. **Git-span source convention & staleness check:**
   - Recognize `git:<rev>:<rel-path>` (with optional `--locator L<start>-L<end>` or `--source-hash`) in `fes meta stale-diff` / `fes lint`.
   - Flag a claim `stale` when the current working tree / `HEAD` content of that span diverges from the pinned commit/excerpt, showing the git diff for that span.
2. **Review-claim hiding & `.kb/meta/` compaction:**
   - Add a `fes meta compact <id>` (or `hidden`/`superseded` folding) command that folds resolved/old review claims and `work_log` records into a compact summary checkpoint while keeping active/open claims and unresolved challenges intact.
   - Ensure `fes orient` and default `fes meta list` omit hidden/compacted review claims unless `--all` / `--include-compacted` is passed, relying on Git history for full auditability.

## Acceptance Criteria
- `fes meta verify <id> --target ^claim --source-tier 1A --source git:<sha>:<path> --locator L10-L25` records a git-pinned claim and `fes meta stale-diff` flags it `stale` if `HEAD` modifies those lines.
- `fes meta compact <id>` reduces settled review-ledger bloat cleanly while preserving open challenges/active verifications and keeping pre-compaction history recoverable via Git.
- Automated unit and CLI integration tests cover git-span drift detection and compaction round-trips.
