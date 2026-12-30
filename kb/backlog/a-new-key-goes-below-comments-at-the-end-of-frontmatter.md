---
id: a-new-key-goes-below-comments-at-the-end-of-frontmatter
title: A new key goes below comments at the end of the frontmatter
type: backlog_item
summary: "`fes patch --set` puts a new key after the last key, above a comment that follows it; the shared format's `pin` wants it last."
effort: S
kind: bug
milestone: M5
priority: low
rank: 0
status: proposed
touches:
  - fes2-patch
tags:
  - conformance
  - interop
---

# A new key goes below comments at the end of the frontmatter

## Problem

Given

```yaml
lifecycle: active
# Keep this comment above the new key.
```

`fes patch Mixed-Case.md --set id=Mixed-Case` writes the new line between the two, because `insert_new_key` in `crates/fes2-patch/src/patcher/mod.rs` inserts at the end of the last key's value. The shared format's `pin` adds "one last line before the closing `---`". No byte is lost, but the comment now follows another key.

Cases at L0+: `hand-written/pin/Mixed-Case.md:line` and `:value`. See [[conformance-adapter-answers-pin]].

## Scope

Insert a new key at the end of the frontmatter. Check what this does to a comment that belongs to the key above it, and to keys set together in one patch.

## Acceptance Criteria

- Both cases pass at L0+.
- The patcher's property tests still pass.
