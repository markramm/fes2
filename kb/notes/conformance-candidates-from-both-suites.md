---
id: conformance-candidates-from-both-suites
title: "Conformance candidates from the Pyrite and FeS2 test suites"
type: note
summary: "Which behaviours tested privately in Pyrite and FeS2 could become shared vectors, which first need a decision because the tools differ, and which should stay private."
tags:
  - research
  - conformance
  - interop
---

# Conformance candidates from the Pyrite and FeS2 test suites

Input for the levels after L0+: Pyrite issues #2580 to #2582 and #2725, and its proposed ADR-0061. The runner itself is [[conformance-runner-as-a-rust-library]].

**How this was made (2026-12-29).** Pyrite `dev` at `06f7beff` (904 Python files under `tests/`) and FeS2 `main` at `223b051`. Candidates were picked from file names, module descriptions and test names; most test bodies were not read. Treat a row as a place to look, not as proof of what a test checks. Rows marked *ran* were tried on the FeS2 program.

## The rule for choosing

A behaviour belongs in the shared suite if all four hold:

1. It can be seen from outside: files before, a request, then the answer and the files after.
2. A user with two tools on one KB would be hurt if they differed.
3. A written format or decision says what is right. Otherwise the vector turns an accident into a contract.
4. It does not depend on speed, ranking, message wording or one tool's internals.

## Ready to become vectors

Both tools aim for these, and a written rule exists.

| Behaviour | Level | Pyrite source | FeS2 source |
|---|---|---|---|
| Setting one field changes only that field's lines: comments, key order, quoting and CRLF stay | L2 | `test_update_preserves_frontmatter`, `test_roundtrip_identity`, `fixtures/roundtrip/` | `patch_oracle`, `patcher_edge_cases`, `user_kb_compat_corpus` |
| Setting a field to the value it has writes nothing | L2 | `test_roundtrip_identity` | *ran*: exit 0, `changed: false` |
| Append and remove touch one list item | L2 | `test_link_writers_append_one_item` | `patcher_hardening` |
| Replacing the body leaves the frontmatter bytes alone | L2 | `test_update_preserves_frontmatter` | `replace_body_proptest` |
| Text a YAML 1.1 reader would misread is quoted when written | L2 | `test_frontmatter_yaml11_safe` | `patcher_regressions` |
| Keys the tool does not know survive a write | L2 | `test_frontmatter_round_trip_all_types` | `patch_oracle` |
| Opening, indexing and searching change no file | L1 | `test_kb_meta_read_invariant` | `format1_compat` |
| A deleted entry's ledger is kept, and its records do not apply to a new entry with the same id | L2 | `rebuild/` deletion vectors | `meta_tolerant_and_delete_boundary`, `commit_move_delete` |
| No write leaves the KB folder, including through symlinks | O3 | `test_kb_writes_stay_inside_the_root` | `security_containment_and_authz` |
| Create never replaces an existing entry | O3 | `test_create_does_not_overwrite` | *ran*: refused, `DUPLICATE_ID` |
| YAML that cannot be edited safely (duplicate key, tag) is refused and the file is unchanged | O3 | `test_unmodellable_frontmatter_grid` | `patch_oracle` |

## Needs a decision first

The tools differ, or the rule is not written down. A vector now would pick a winner by accident.

| Question | Pyrite | FeS2 |
|---|---|---|
| What does reading an entry with broken frontmatter answer? | `ENTRY_UNREADABLE`: the file is there but cannot be read | *ran*: `NOT_FOUND`, exit 1; see [[an-unreadable-entry-is-not-a-missing-one]] |
| Shape of an error | flat: `error` is text, beside `error_code` | nested: `error.code`, `error.message` |
| Name for "id already exists" | `ENTRY_EXISTS` | `DUPLICATE_ID` |
| Name for "this KB is read-only" | `KB_READ_ONLY` | *ran*: `PERMISSION_DENIED` |
| Exit code 3 | done only in part | input/output or index failure |
| Is a hash needed to delete or move? | a hash is optional on an update; delete was not checked | *ran* for delete: required, or `--force` |
| Hash that guards a write | 64 hex characters | BLAKE3 of the file |
| What is a rename? | changes an entry's id | changes its path; the id changes only if the file does not state one |
| References in frontmatter after a rename | rewritten | reported, not rewritten (PR #63) |

Two ways to keep these from blocking everything:
- **Grade the kind of refusal, not its name.** The adapter maps its tool's code to a small shared list (`not_found`, `unreadable`, `exists`, `conflict`, `read_only`, `invalid`, `outside_kb`), and the runner checks that and the unchanged files. Native names can be graded later if the maintainer wants one spelling.
- **Treat the guard hash as opaque.** A vector says "the hash you just returned" or "an old one", never a value.

## Keep private

- **Search ranking and scores.** ADR-0061 excludes them.
- **Index layout and incremental sync** (`rebuild_oracle`, `sync_safety`). The outside form is "a fresh index and an updated one give the same answers", which could be an L1 case later.
- **Crash and lock behaviour** (`sigkill_crash`, `write_lock_and_truncated_cas`, `test_file_lock`). It matters, but needs timing the adapter cannot control.
- **MCP, HTTP and daemon behaviour, permissions between users, and web UI.** Permissions become a level when Pyrite's ADR-0059 is settled.
- **Queues, leases, claims and orientation.** FeS2 and Pyrite model these differently; ADR-0061 leaves them out for now.
- **Protocol queries.** Good candidates later (`protocol_projections`, `query_algebra`), but Pyrite's spike is still working out the shapes.

## Suggested order

1. L1, opening changes nothing: small, and nothing to decide.
2. L2 set, unset, append, remove, replace body and no-op, starting from the round-trip fixtures.
3. Refusals by kind, once the shared list is agreed.
4. Rename and delete, after the rename question is answered.

Write each expected file from the format, not by saving what either tool printed.
