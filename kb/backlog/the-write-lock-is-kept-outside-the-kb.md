---
id: the-write-lock-is-kept-outside-the-kb
title: "Decide where the per-KB write lock lives, since the shared format reserves `.kb/`"
type: backlog_item
summary: "Every FeS2 write leaves `.kb/.write.lock` in the KB; Pyrite ADR-0055 3.1 says a tool keeps nothing but `meta/` there."
effort: S
kind: spike
milestone: M5
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - conformance
  - interop
---

# Decide where the per-KB write lock lives, since the shared format reserves `.kb/`

## Problem

The first write to a KB creates `.kb/.write.lock` and leaves it (`crates/fes2-engine/src/files/lock.rs`), as [[adr-0001]] says. Pyrite's ADR-0055 3.1 reserves the rest of `.kb/`: "a conforming tool keeps nothing else there". Its 3.8 wants lock files "preferably outside the KB's tree". The file also shows as untracked in a repository that does not ignore it.

Case at L0+: `hand-written/pin/files` names `.kb/.write.lock`. See [[conformance-adapter-answers-pin]].

## Scope

The maintainer decides. Things to weigh:

- Every process that writes one KB must find the same lock, including those with another `FES2_CACHE_DIR` or another user.
- FeS2 versions that use the old place and the new one must not write at the same time.
- A KB need not be in a git repository, so Pyrite's place, under the git directory, is not always there.
- Deleting the file after each write is not safe: a waiting process would hold a lock on a file no one else can find.

## Acceptance Criteria

- The place is recorded in ADR-0001, or the difference is reported to Pyrite as intended.
- `hand-written/pin/files` no longer names the lock, or the reason it does is written down.
