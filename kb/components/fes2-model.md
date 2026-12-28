---
id: fes2-model
title: "fes2-model: the types every FeS2 crate shares"
type: component
summary: "Requests and outcomes on the wire, the kb.yaml schema, meta records, ids, errors, and YAML and JSON canonicalisation; depends on no other FeS2 crate."
kind: crate
repo_path: "crates/fes2-model"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
  - adr-0007
tags:
  - crate
  - model
  - contracts
---

# `fes2-model`

The types every other FeS2 crate shares: requests and outcomes on the wire, the `kb.yaml` schema, meta records, entry ids, errors, and the YAML and JSON canonicalisation used for hashing. It is the bottom of the dependency order: it depends on no other FeS2 crate, and every other crate depends on it.

## What it promises

- It does no SQLite, Git or network I/O. The only place it touches the filesystem is `safe_fs`, which opens files without following symlinks.
- Every surface gets the same error type, `FesError`: a code, a message, whether a retry can help, and optional recovery details.
- The JSON schema published for the HTTP API is generated from these types, so a doc comment on a wire type is part of the published contract.
- Hashes of field values and entry content are `sha256:` over canonical JSON (RFC 8785). YAML is read by the YAML 1.2 Core Schema.

## Layout

- `request/`, `outcome/`, `queue/`, `claims.rs`, `artifact.rs`, `registry.rs`: what a surface can ask and what it gets back.
- `schema/`, `protocol_bindings/`, `templates/`: the `kb.yaml` schema, its validation, and the starter files `fes init` writes.
- `meta/`: meta records, `meta_fields` declarations, ledger parsing, and rebuilding field values from a ledger.
- `id.rs`, `entry_key.rs`, `epistemic.rs`, `lease.rs`, `authz.rs`: entry ids and the state attached to an entry or a KB.
- `where_clause.rs`, `glob.rs`, `param_bounds.rs`, `param_validate.rs`: query filters, path globs and parameter limits.
- `yaml.rs`, `yaml12/`, `jcs.rs`, `sha256.rs`, `json_schema.rs`, `version.rs`: text formats, hashing and version numbers.
- `error.rs`, `safe_fs.rs`: the error type and symlink-refusing file opens.

## Where to start reading

1. `crates/fes2-model/src/lib.rs`: the module list, grouped by what each module describes.
2. `crates/fes2-model/src/request/mod.rs`, then `crates/fes2-model/src/outcome/mod.rs`: one `Request` variant per command and the `Outcome` it returns.
3. `crates/fes2-model/src/schema/mod.rs`: `KbSchema`, the parsed `kb.yaml`.
