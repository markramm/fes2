---
id: a-host-sends-its-callers-grants-with-a-request
title: "A host sends its caller's grants with a request"
type: backlog_item
summary: "A program with many users cannot tell FeS2 what each caller may do, and neighbors cannot be limited to some KBs."
effort: M
kind: feature
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# A host sends its caller's grants with a request

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. A program with many users decides who may do what, then calls FeS2. It cannot pass that decision on with a request. `query` can be limited with `kbs`, but `neighbors` cannot: it returns a backlink from a KB the user may not read. Over HTTP the host cannot name the user either: the change log records every write as `http-token`.

Today's way round is a trusted library file per set of rights that lists only the allowed KBs, some `read_only`, with a daemon for each. It is enforced, but does not suit rights that differ per user, and knows only read and write.

Pyrite's proposed ADR-0059 sends four things on each call: where it came from, who is acting, which verbs are allowed on which KBs, and where writes land.

## Proposal

For the maintainer to decide:

- Accept optional grants on a request, a set of verbs per KB, that can only narrow what the connection already may do. The engine has the parts: `Authorizer`, `Capability` and `ReadScope` ([[adr-0010]]).
- Whether HTTP may name the acting user, and for which tokens.
- How this fits with scoped tokens in [[authz-collection-acls-scoped-tokens-and-retention]]. Tokens suit callers that connect themselves; grants on a request suit one trusted host that speaks for many.

## Acceptance Criteria

- A request with `read` on `alpha` only gets nothing from `beta` through `query`, `get`, `neighbors` or an error message.
- The same request is refused a write to `alpha`.
- Grants never widen what the connection may do.
