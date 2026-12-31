---
id: the-socket-refuses-unknown-envelope-fields
title: The Unix socket refuses envelope fields it does not know
type: backlog_item
summary: "A host that sends limits on its caller has them ignored, and the write is done."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# The Unix socket refuses envelope fields it does not know

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. A line sent to the daemon's socket may carry any extra field, at the top level or inside `principal`, and it is ignored. A host that sends `"principal": {"actor": "x", "auth_mode": "local", "grants": ["read"]}` with a `patch` gets the write done. A misspelt `principal` is ignored too, so the change is recorded under the default name. `auth_mode: "remote"` is accepted and treated as `local`.

Fields inside `params` are already refused, and HTTP refuses extra top-level fields.

## Acceptance Criteria

- Test: an unknown field at the top level or in `principal` fails with `INVALID_ARGUMENT`, names the field and changes nothing.
- Test: an `auth_mode` other than `local` is refused.
- The FeS2 CLI still works through the socket.
- A request whose `cwd` is outside the library, now answered with a bare `{"library_mismatch": true}`, is described in `docs/json-contracts.md`.
