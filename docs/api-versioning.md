# FeS2 API Versioning, Schema Compatibility, and Upgrade Policy

This document defines the stability guarantees, capability negotiation metadata, schema compatibility contracts, and release upgrade workflow for FeS2 (`fes2` / `fes`).

---

## 1. HTTP REST & SSE API (`/api/v2`)

### Additive Evolution vs. Breaking Changes

- **Within `/api/v2` (non-breaking):** FeS2 may add new routes, optional request parameters, optional response fields, new RPC operations, and new feature flags while keeping existing wire envelopes, field names, types, and `ErrorCode` semantics intact. Clients should ignore unknown JSON object fields.
- **Across major versions (`/api/v3`):** Breaking changes (removing routes/fields, narrowing accepted types, or changing error envelope structure) require a new URL prefix (`/api/v3`).
- **Response header:** Every `/api/v2/*` JSON and schema response includes:
  ```http
  X-Fes2-Api-Version: v2
  ```

### Capability Discovery (`GET /api/v2`)

Authenticated clients can inspect `GET /api/v2` at startup to verify compatibility and available capabilities programmatically:

```json
{
  "ok": true,
  "api_version": "v2",
  "supported_api_versions": ["v2"],
  "binary_version": "0.1.0",
  "kb_schema_version_range": { "min": 1, "max": 2 },
  "index_schema_version": 307,
  "mcp_protocol_version": "2025-11-25",
  "mcp_tool_contract_version": "2",
  "mcp_tool_count": 15,
  "features": {
    "semantic": true,
    "assets": true,
    "batch_rpc": true,
    "sse_replay": true,
    "layered_artifacts": true
  },
  "deprecation_policy": {
    "additive_within_major": true,
    "breaking_uses_new_prefix": "/api/v3",
    "headers": ["Deprecation", "Sunset", "Link"]
  }
}
```

### Deprecation Headers

When a route, RPC operation, or field is scheduled for removal in a future major version, responses carry standard HTTP deprecation headers:

- `Deprecation`: RFC 9745 deprecation timestamp or `true`.
- `Sunset`: RFC 8594 HTTP-date after which the deprecated surface may be removed.
- `Link`: `rel="deprecation"` or `rel="successor-version"` pointer to migration docs or the replacement endpoint.

---

## 2. MCP Protocol & Static 15-Tool Contract (`ADR-0003`)

- **Protocol revision:** `initialize` agrees to the version the client asks for: `2024-11-05`, `2025-03-26`, `2025-06-18` or `2025-11-25` (`MCP_PROTOCOL_VERSIONS`). For any other version it answers the newest, `2025-11-25` (`MCP_PROTOCOL_VERSION`, also reported as `mcp_protocol_version`); a client that names none gets `2024-11-05`. It also returns `serverInfo: { "name": "fes2", "version": "<binary_version>" }`.
- **Static 15-tool contract:** Per `ADR-0003`, FeS2 exposes a fixed surface of **15 static MCP tools** (`mcp_tool_count: 15`, `mcp_tool_contract_version: "2"`). New capabilities are added through optional parameters on existing tools rather than proliferating tool names.
- Breaking MCP tool input/output changes increment `mcp_tool_contract_version` and are documented in release notes before cutover.
- **Contract 2:** batch `kb_get` (`ids`) returns `{ "entries": [...], "skipped": [...] }` instead of a bare array, which the MCP specification does not allow in `structuredContent`; `kb_lint` returns at most 50 findings unless `limit` is passed.

---

## 3. `kb.yaml` & Derived SQLite Index Schema Compatibility

### `kb.yaml` Schema Versions (`1..=2`)

- **Supported versions (`1..=2`):** FeS2 opens both `version: 1` (Format-1, including schemas omitting `version:`) and `version: 2` knowledge bases natively in place. Freshly initialized KBs (`fes init`) emit `version: 1` with `strict_fields: true` for seamless Format-1 interoperability.
- **Declared `meta_fields:` extraction:** Move declared frontmatter metadata fields out of `.md` files into `.kb/meta/` via `fes migrate <source> --out <dest>` without bumping `kb.yaml` `version:` (see [`docs/shadow-trial.md`](shadow-trial.md) and [`docs/meta-format.md`](meta-format.md)).
- **Meta `value_hash` algorithm unification (`meta_format_version: 1`):** New meta records and `section` (`kb_section`) `value_hash` outputs emit `sha256:<64-hex>` for every target kind (`entry`, `field:<name>`, `block:^<id>`, `heading:<slug>`, `quote`) per ADR-0055 §3a without bumping `/api/v2` or `meta_format_version`; historical `blake3:` records remain verified read-only without rewriting ledgers, and CAS hashes (`content_hash`, `frontmatter_hash`, `body_hash`) stay `blake3:`.
- **Future versions (`> 2`):** Opening a `kb.yaml` declaring `version` or `schema_version` greater than `2` fails closed with `SCHEMA_MISMATCH`, stating the detected version, supported range (`1..=2`), current binary version, and upgrade/downgrade guidance.

### Derived SQLite Index (`PRAGMA user_version`)

- The SQLite index cache is strictly derived from Markdown + `.kb/meta/*.jsonl` and tracked via `PRAGMA user_version` (`INDEX_SCHEMA_VERSION = 307` with R-Tree enabled; `306` without R-Tree).
- **Older cache DBs (`< current`):** Upgraded in place automatically on open without touching source Markdown files.
- **Future cache DBs (`> current`):** Fails closed with `SCHEMA_MISMATCH` instead of silently truncating or emitting raw SQL errors. Resolve by upgrading `fes2` or deleting the derived SQLite cache file (or pointing `FES2_CACHE_DIR` to a fresh directory) and running `fes sync`.

---

## 4. CLI Version Inspection & Release Upgrades

### Inspecting Installed Binaries

- Short banner (`fes --version` / `fes -V`):
  ```text
  fes2 0.1.0 (<git_sha>, api=v2, schema=v2, index=v307)
  ```
- Machine-readable metadata (`fes version --format json|yaml|text|markdown`):
  Returns `binary_version`, `git_sha`, `build_target`, `api_version`, `supported_api_versions`, `mcp_protocol_version`, `mcp_tool_contract_version`, `mcp_tool_count`, `kb_schema_version_min`, `kb_schema_version_max`, `index_schema_version`, and compiled `features`.

### Upgrading `fes2` / `fes`

1. **GitHub Releases (checksum-verified binaries):**
   Download the platform archive and `SHA256SUMS.txt` from the GitHub Release, verify before extracting:
   ```bash
   shasum -a 256 -c SHA256SUMS.txt --ignore-missing
   ```
2. **Cargo (from source; FeS2 is not on crates.io):**
   ```bash
   cargo install --locked --git https://github.com/markramm/fes2 fes2
   ```
3. **Post-upgrade verification:**
   Run `fes version --format text`, `fes health`, and `fes lint --summary` against your workspace. If a persistent `fes serve` daemon is running, restart it so clients receive the upgraded binary version and `/api/v2` capabilities.
