---
id: adr-0009
title: "Service daemon topology, pluggable per-KB storage backends, and layered artifacts"
type: adr
summary: "Establishes a persistent fes2 serve daemon as the shared local/remote service layer, per-KB pluggable CollectionStore backends (beyond Markdown-in-Git), and layered primary-source artifacts (OCR/transcripts/tables) plus log sources auto-created with Proviso."
adr_number: "0009"
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0003
  - adr-0007
  - adr-0008
status: accepted
tags:
  - architecture
  - daemon
  - storage
  - artifacts
  - logs
  - proviso
---

# ADR-0009: Service daemon topology, pluggable per-KB storage backends, and layered artifacts

## Context

Three architectural needs clarify how FeS2 sits underneath applications and upstream ingest tools:

1. **Always-on service topology:** On both a single workstation and a shared team server, humans, editors, downstream apps, CLI calls, and multiple agents work concurrently against the same knowledge library. Having one long-running daemon process own the warm SQLite WAL, OS filesystem watcher, write serialization, and event stream avoids repeated cold disk walks and gives note-takers, custom UIs, and team workflows a real reactive service layer—while still letting scripts and offline CI fall back cleanly to direct local WAL access when no daemon is running.
2. **Collections that outgrow `.md` + Git:** A KB is a bounded, typed collection of documents. While Markdown-in-Git (`[[adr-0001]]`) is ideal for prose, claims, ADRs, and drafts, high-volume event streams, application-owned records, and primary-source logs do not benefit from loose `.md` files or Git working-tree churn.
3. **Rich sources rather than opaque blobs (`[[adr-0008]]`):** Scanned PDFs, multi-page TIFFs, audio/video files, and multi-megabyte CSV/JSONL logs are not flat text. Agents and fact-checkers need OCR text, transcripts, extracted tables, and line/row slices anchored cleanly to immutable raw sources—and ingest tools such as Proviso need to materialize those layers automatically at acquisition time.

## Decision

### 1. Persistent Service Daemon Topology (`fes2 serve`)

- **Shared service runtime:** `fes2 serve` runs as an optional long-running daemon (laptop loopback/Unix socket, or TLS/Tailscale on a shared server) holding:
  - One warm `EngineSession` + SQLite WAL index and OS `notify` watcher;
  - A serialized per-KB write coordinator and WAL runtime lease manager;
  - A typed event stream (SSE / WebSocket) notifying connected apps and UIs on entry, `.kb/meta/`, or lease changes;
  - Both Streamable HTTP `/mcp` (alongside stdio `fes2 mcp`) and `/api/v2/*` REST routes over the single `Engine::execute` chokepoint.
- **Zero-ceremony CLI fallback & remote mode:**
  - When a matching local daemon socket is active, CLI invocations (`fes` / `fes2`) route through it with zero directory stat-walks; when stopped (CI, fresh clone, offline sandbox), CLI opens the local SQLite WAL directly using the identical request/outcome semantics. ^daemon-cli-fallback
  - When `FES2_URL` (or `--remote`) is set, CLI operates purely as a thin client over HTTPS/Tailscale with zero local disk access.
- **Wire-serializable contract & explicit `Principal` context:**
  - `Request` implements `Serialize + Deserialize` and daemon/RPC responses wrap `Outcome` in a tagged envelope (`kind` + payload).
  - `Engine::execute` accepts an explicit `Principal` context: derived from local actor flags/env (`FES2_ACTOR` / `USER`) in standalone CLI mode, and from authenticated bearer tokens or Tailscale/mTLS identity with per-KB read/write scopes when served over a network.

### 2. Per-KB Pluggable Storage Backends (`CollectionStore` Seam)

- A library may compose heterogeneous KBs sharing one cross-KB query, relation (`idx_edge`), protocol (`[[adr-0007]]`), and epistemic (`[[adr-0008]]`) engine:
  - **`markdown_dir` (default, shipped in M1):** Plain `.md` entries + `.kb/meta/<encoded-id>.jsonl`, Git-optional.
  - **`sqlite` (planned M2b):** Structured entries and `.kb/meta/` records stored directly inside SQLite tables with full `blake3` CAS semantics—for application-owned collections, high-volume datasets, or server deployments avoiding loose working-tree files.
  - **`log_stream` (planned M2b):** Append-only or immutable JSONL / CSV / text log collections addressed by line/row slices rather than splitting events into individual `.md` files.
  - **`artifact_store` (planned M2b):** Content-addressed primary sources plus immutable derived layers.
- **No premature abstraction:** Keep filesystem coupling out of query, protocol, and epistemic modules now, and extract the narrow `CollectionStore` trait when implementing the second concrete backend so the trait reflects real storage invariants.

### 3. Layered Source Artifacts & Log Sources (Proviso Auto-Creation)

- **Raw blob + immutable derived layers:**
  - Every non-Markdown primary source (`Tier 1A`: PDF, TIFF, image, audio, HTML, raw log) stays immutable under its `raw_sha256` digest inside configured archive roots (outside Git).
  - External processors attach one or more immutable **derived layers** keyed by `(source_hash, layer_hash)`:
    - `kind`: `extracted_text` | `ocr_text` | `transcript` | `table_csv` | `structured_json`
    - `processor`: tool/model/version metadata (`tesseract-5`, `surya`, `whisper`, `proviso-pdf`)
    - `verbatim_text_layer: bool` (`true` for native PDF text streams, `false` for OCR/ASR) and locator mapping (`page`, `timestamp`, `row`, `bbox`).
- **Double-ended anchoring across layers:**
  - Claims and `.kb/meta/` verifications anchor to `(source_hash, layer_hash, source_locator)`. Re-running a scanned TIFF through a newer OCR model adds a new layer without mutating raw bytes and surfaces claims anchored to superseded `layer_hash`es for re-verification.
- **Optional `source_artifact` FTS5 search:** Derived text layers can be indexed into FTS5 with explicit `source_artifact` attribution and `verbatim_text_layer` caveats—never conflated with curated KB prose.
- **First-class log addressing:** Both archival primary logs (e.g., transfer logs, spreadsheets) and operational/agent run logs support deterministic slice locators (`line:1420`, `lines:1420-1435`, or keyed row ranges paired with slice `sha256`), plus optional protocol projections (`temporal`, `identifiable`, `quantifiable`) into SQLite.
- **Proviso auto-creation handshake:**
  - `fes2 artifact attach <file>` stores the immutable raw blob and returns `raw_sha256`.
  - `fes2 artifact attach-layer <sha256> --kind <kind> --file <path> [--verbatim-text-layer=bool]` attaches an OCR/transcript/extracted-text layer and emits `layer_hash`.
  - `fes2 artifact ingest --from-proviso -` reads a structured Proviso bundle manifest in one shot—automatically registering the raw source blob, attaching any OCR/text/JSON layers Proviso already produced, and emitting ready-to-verify `(source_hash, layer_hash)` handles cleanly decoupled from Proviso's Python/OCR runtime.

## Consequences

- **Positive:** One coherent architecture supports zero-daemon local Git workflows, reactive single-machine desktop apps/UIs, shared team servers, and OCR/log-heavy evidentiary pipelines without forcing every dataset into loose `.md` files or pulling Python/OCR into Rust.
- **Tradeoffs:** Wire-serializing `Request`/tagged `Outcome` and introducing `Principal` auth must happen before exposing non-loopback `fes2 serve` sockets; `sqlite`/`log_stream` backends require clear backup/export stories alongside Git-backed `markdown_dir` KBs.

## Implementation Status

- **Shipped (`M2a`, Wave D):** Persistent loopback `fes2 serve` daemon holding a warm `EngineSession` + SQLite WAL, `/api/v2/*` RPC, `/api/v2/events?kb=` SSE, Streamable HTTP `/mcp`, Unix socket CLI fast-path (`FES2_DAEMON_SOCKET`) with direct-WAL fallback when stopped, wire-serializable `Request` + tagged `RpcEnvelope`, explicit `Principal` context, hardened loopback `Host`/`Origin`/JSON/ephemeral-cookie/local-admin security guards (`[[m3-security-path-containment-rpc-authz-and-csrf]]`), and the `markdown_dir` backend.
- **Still planned:** Debounced OS `notify` watcher + concurrent read-only WAL connections replacing periodic `sync_watch_loop` polling (`[[m3-daemon-notify-watcher-and-concurrent-wal-readers]]`), remote `FES2_URL` / `--remote` HTTPS/Tailscale client mode (`[[m2b-6-remote-daemon-client-and-retention-lint]]`), `CollectionStore` trait extraction + `sqlite`/`log_stream` backends (`[[m2b-5-collection-store-backends]]`), and layered primary-source artifacts (`artifact_store`, `fes artifact attach|attach-layer|ingest|verify`, log slices, `source_artifact` FTS5 indexing; `[[m2b-4-layered-artifacts-and-proviso-ingest]]`).
