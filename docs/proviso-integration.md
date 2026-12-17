# Composing FeS2 with Proviso

FeS2 and [**Proviso**](https://github.com/pyrite-wiki/proviso) are designed as decoupled peers communicating across a narrow JSON + cryptographic digest contract (`ADR-0008`, `ADR-0009`):

- **Proviso (below)** talks to volatile public-records APIs, dockets, and websites; archives immutable raw files (`sha256`) alongside extracted text/OCR layers; and emits structured JSON with explicit epistemic outcomes and coverage accounting.
- **FeS2 (in the middle)** stays free of Python scrapers and OCR runtimes, storing curated Markdown claims, hash-anchored `.kb/meta/<encoded-id>.jsonl` ledgers, and truth-functional epistemic rollups (`refuted > contested > stale > compromised > verified > supported > unverified`).

---

## 1. Typed Epistemic Outcomes & Mapping

Proviso distinguishes *positive hits*, *clean verified absences*, and *incomplete/blocked runs* via both its JSON `outcome` field and its process exit code. FeS2 enforces that distinction so blocked or rate-limited runs can **never** launder into negative evidence (`supported` / `verified`):

| Proviso Outcome | Proviso Exit Code | FeS2 Action Today | Epistemic Effect in FeS2 |
| :--- | :---: | :--- | :--- |
| **`Hit`** | `10` | Record primary-source verification with `fes meta verify` (passing `--source-tier 1A\|1B\|2`, `--source`, `--source-hash`, `--layer-hash`, `--locator`, `--as-of`, `--note`), or pass to `fes meta sweep --from-proviso` (records `corroborates` -> `supported`) | `verified` (via `meta verify` with Tier `1A`/`1B`/`2`) or `supported` (via `meta sweep`) |
| **`VerifiedAbsence`** (`coverage.is_clean == true`) | `11` | `fes meta sweep <id> --from-proviso <file\|->` | Records `verdict: "supports_absence"` + `is_clean`, `asked`, `not_searched`, `caveats` in `.kb/meta/` -> `supported` |
| **`VerifiedAbsence`** (`coverage.is_clean != true`) | `11` | **Refused** by `fes meta sweep --from-proviso` (`VALIDATION_FAILED`, exit `1`) | Use `fes meta log <id> --kind work-log` instead; stays `unverified` |
| **`AccessBlocker`** | `12` | **Refused** by `fes meta sweep --from-proviso` (`VALIDATION_FAILED`, exit `1`) | Operational log only (`fes meta log <id> --kind work-log`); stays `unverified` |
| **`RateLimited`** | `13` | **Refused** by `fes meta sweep --from-proviso` (`VALIDATION_FAILED`, exit `1`) | Operational log only (`fes meta log <id> --kind work-log`); stays `unverified` |
| **`AwaitingHuman`** | `14` | **Refused** by `fes meta sweep --from-proviso` (`VALIDATION_FAILED`, exit `1`) | Operational log only (`fes meta log <id> --kind work-log`); stays `unverified` |
| **`Held`** | `15` | **Refused** by `fes meta sweep --from-proviso` (`VALIDATION_FAILED`, exit `1`) | Operational log only (`fes meta log <id> --kind work-log`); stays `unverified` |

---

## 2. CRITICAL: Capturing Proviso Output Safely Under `set -o pipefail`

Because Proviso uses **non-zero exit codes `10` (`Hit`) and `11` (`VerifiedAbsence`)** for normal evidentiary results, a naive shell pipeline under `set -euo pipefail`:

```bash
# DO NOT DO THIS under `set -euo pipefail` — exit 10 or 11 fails the pipeline!
proviso search ... --json | fes meta sweep my-claim --from-proviso -
```

will either abort your script on exit `10`/`11` or silently mask which epistemic outcome Proviso returned.

Instead, **capture stdout and exit status explicitly**, then dispatch on the exit code:

```bash
set -euo pipefail

TMP_JSON="$(mktemp)"
trap 'rm -f "$TMP_JSON"' EXIT

# Capture Proviso's exit code without triggering `set -e`
rc=0
proviso search --source example-registry --query "Acme Holdings" --json >"$TMP_JSON" || rc=$?

case "$rc" in
  11)
    # VerifiedAbsence: FeS2 enforces coverage.is_clean == true and preserves asked/not_searched/caveats
    fes meta sweep absence-claim-1 --from-proviso "$TMP_JSON"
    ;;
  10)
    # Hit: extract archive digests/locators and record a primary-source verification
    fes meta verify positive-claim-1 \
      --target ^b1 \
      --source-tier 1B \
      --source "$(jq -r '.results[0].url // "proviso:search"' "$TMP_JSON")" \
      --as-of "$(date -u +%Y-%m-%d)" \
      --note "Confirmed against live registry record via Proviso"
    ;;
  12|13|14|15)
    # Operational blocker / rate-limit / human-gate / hold: log operationally, NEVER as negative evidence
    fes meta log absence-claim-1 \
      --kind work-log \
      --note "Proviso incomplete run (exit $rc): $(jq -r '.outcome // .status // "blocked"' "$TMP_JSON")"
    ;;
  *)
    echo "Unexpected Proviso failure (exit $rc)" >&2
    exit "$rc"
    ;;
esac
```

---

## 3. Recording Clean Negative Sweeps (`fes meta sweep --from-proviso`)

`fes meta sweep <id> --from-proviso <PATH|->` accepts a Proviso JSON file (or `-` for stdin) and enforces `ADR-0008` cleanliness rules before appending to `.kb/meta/<encoded-id>.jsonl`:

```bash
# Example clean VerifiedAbsence JSON payload
cat <<'EOF' | fes meta sweep absence-claim-1 --from-proviso -
{
  "outcome": "VerifiedAbsence",
  "scope": "federal-registry-2026",
  "note": "No matching filing for entity between 2020-01-01 and 2026-12-01",
  "coverage": {
    "is_clean": true,
    "asked": ["federal-registry-2026"],
    "not_searched": [],
    "caveats": []
  }
}
EOF
```

- If `coverage.is_clean` is `false` (or missing), FeS2 refuses the sweep with `VALIDATION_FAILED` (exit code `1`) and prints an actionable suggestion to record an operational `work-log` instead.
- If `outcome` is `AccessBlocker`, `RateLimited`, `AwaitingHuman`, or `Held`, FeS2 likewise refuses the sweep with `VALIDATION_FAILED`.
- Optional `--scope` and `--note` flags override the scope/summary extracted from the JSON payload.

---

## 4. Double-Ended Archive Digests (`source_hash` & `layer_hash`)

Every primary-source verification in FeS2 can anchor **both** the claim inside Markdown (`--target entry|field:<name>|^block-id|#heading|quote` -> `blake3` `value_hash`) **and** the immutable primary source archived by Proviso outside Git:

```bash
fes meta verify contract-ceiling-claim \
  --target ^b1 \
  --source-tier 1A \
  --source "proviso:record:filing-2026-0042" \
  --source-hash "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" \
  --layer-hash "sha256:2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae" \
  --locator "page:12,table:2,row:4" \
  --excerpt 'Total contract ceiling shall not exceed $4,250,000.' \
  --as-of "2026-12-01" \
  --note "Verified ceiling figure directly against archived PDF text layer"
```

- **`--source-tier`**: `1A` (archived primary document), `1B` (live system of record with `--as-of`), `2` (established original reporting), or `3` (background/leads — never promotes an entry to `verified` alone).
- **`--source-hash`**: `sha256:<hex>` (or `blake3:<hex>`) of the immutable raw artifact stored in `$PROVISO_ARCHIVE` — keeping large PDFs, TIFFs, and HTML captures out of Git while preserving tamper-evident provenance.
- **`--layer-hash`**: digest of the extracted text, OCR output, or table CSV layer read during verification so re-OCRing a scan surfaces claims anchored to superseded layers.
- **Anti-laundering guard:** Citing another KB handle (`kb:<id>`) or Tier `3` source never promotes an entry to `verified` (unless `epistemic.allow_kb_self_citation: true` is explicitly enabled in `kb.yaml`).

---

## 5. Planned Next Steps (M2b-4 & Proviso Contract Alignment)

The core `.kb/meta/` schema (`source_tier`, `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`) and `fes meta sweep --from-proviso` ship today. The remaining automation items tracked in [`kb/backlog/`](../kb/backlog/) are:

- **`fes meta verify --from-proviso`** (`proviso-verify-from-proviso-and-tier-guard`): auto-populate `source_ref`, `source_hash`, `layer_hash`, `source_locator`, `as_of`, and `verbatim_text_layer` directly from Proviso `Hit` JSON while enforcing conservative primary-source tiering.
- **Extended `proviso.rs` schema & legacy fallback** (`proviso-sweep-schema-alignment-and-fallback`): accept `proviso extract --grep --json` and `proviso investigate --json` bundles directly and add fallback cleanliness computation for legacy Proviso v0.2.0 captures missing `coverage.is_clean`.
- **Read-only `$PROVISO_ARCHIVE` / `MANIFEST-proviso.txt` resolver & `fes artifact` verbs** (`m2b-4-layered-artifacts-and-proviso-ingest`, `proviso-manifest-archive-resolver-for-m2b4`): resolve `sha256` hashes and `#cap=<id>` capture triples directly inside `$PROVISO_ARCHIVE` without copying blobs, plus `fes artifact attach|attach-layer|ingest|verify` wired into `fes lint`.
