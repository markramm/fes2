---
id: lint-reports-links-to-unconfigured-kbs
title: "Lint reports links to a KB that is not configured, and suggests the likely entry"
type: backlog_item
effort: S
kind: bug
milestone: M4
priority: medium
rank: 0
status: proposed
tags:
  - lint
  - links
---

# Lint reports links to a KB that is not configured, and suggests the likely entry

## Problem

`fes` reads `[[foo:bar]]` as entry `bar` in KB `foo`. When no KB called `foo` is configured, two commands give too little help:

1. **`fes lint` says nothing.** This is true of every link to a KB that is not configured, not only this typo. In a KB named `main`, `[[main:missing]]` is reported as `broken_link`, but `[[foo:bar]]` and `[[nokb:thing]]` are not.
2. **`fes get foo:bar` returns `KB_NOT_FOUND`** with the configured KBs, but does not suggest `foo-bar` when an entry with that id exists.

Found on 2026-12-22 while checking the v0.1.0 release candidate. It does not block v0.1.0.

## Cause

`check_links_and_epistemic` in `crates/fes2-engine/src/ops_lint.rs` reads links with `outgoing_links_in_scope`, which leaves out every link whose KB the caller cannot read. A KB that does not exist is left out the same way.

`outgoing_links_including_external` in `crates/fes2-index/src/read_ops.rs` keeps links to unknown KBs. Its comment limits it to callers who can read every configured KB, so that nobody learns the name of a KB they may not read.

## Proposal

- Report a link to a KB that is not configured, once per link, naming the KB.
- When `<kb>-<id>` is an entry in the linking KB, add the hint "did you mean `foo-bar`?" to the finding, and to the `KB_NOT_FOUND` error of `get`.
- Use a warning, not an error. A KB may link on purpose to one that is not configured on this machine, and an error would fail its CI.
- When the caller cannot read every configured KB, do not reveal which of the two cases applies. Either stay silent, as now, or use one wording for both.

## Acceptance Criteria

- `fes lint` reports `[[nokb:thing]]` when `nokb` is not configured, in the CLI, MCP and HTTP.
- With an entry `foo-bar`, both `fes lint` on a file with `[[foo:bar]]` and `fes get foo:bar` suggest `foo-bar`. Without one, neither does.
- A test shows that a caller without read access to a configured KB cannot tell it from one that does not exist.
- Links to configured KBs are reported as before.
