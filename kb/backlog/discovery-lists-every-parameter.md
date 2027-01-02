---
id: discovery-lists-every-parameter
title: Discovery lists every parameter an operation takes
type: backlog_item
summary: "GET /api/v2 leaves out parameters that 21 of its 46 operations accept, such as kb on patch and offset on query."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# Discovery lists every parameter an operation takes

## Problem

Found in a run through the HTTP API at `e7b8a15`. `GET /api/v2` lists the parameters of each RPC operation under `rpc_ops`, but 23 of its 46 operations leave some out. `GET /api/v2/schema.json` has them, and the daemon accepts most of them. `delete` and `move` lack only `force`, which HTTP always refuses, so 21 operations leave out something a client could use. Examples:

- **`query`:** `kbs`, `tag`, `tags`, `entry_types`, `since`, `until`, `offset`, `fields`, `include_fields`, `epistemic_filter`, `facets_only`.
- **`kb`:** missing from 11 operations, among them `patch`, `commit`, `meta_append`, `queue_claim` and `queue_submit`.
- **`create`:** `id`, `summary`.
- **`meta_append`:** `source_ref`, `quote`, `verdict`, `data`, `author`, `scope`, `resolved`.
- **`queue_transition`:** `expect_hash`.

A client that builds requests from discovery does not learn that it can page through results, limit a query to some KBs, or guard a transition with a hash. The RPC refuses unknown fields, so a client has reason to trust the list. Discovery does name `schema_endpoint`, but says nothing about its own list being partial.

The list is written by hand, and the test on it compares only the operation names.

## Acceptance Criteria

- Test: for every operation in `rpc_ops`, the parameter names equal those in the request schema, except any named in the test with a reason (such as one refused over HTTP).
- The hints that discovery gives now, such as defaults and `required`, are kept.

## Notes

Code: `build_rpc_ops_discovery` in `crates/fes2/src/daemon/http/discovery.rs`; the name check is in `crates/fes2/tests/daemon_rpc_meta_batch.rs`. Deriving the list from the schema would stop it from falling behind again.
