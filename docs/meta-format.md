# FeS2 Companion Meta-Ledger Format Specification (`meta_format_version: 1`)

This document is the standalone, language-neutral wire specification for companion meta ledgers stored at `<kb>/.kb/meta/<encoded-id>.jsonl`, their declaration in `kb.yaml`, canonical RFC 8785 (JCS) `sha256:` hashing, deterministic field rebuild, inverse `inline` export, and bounded-read writeback safety.

An independent reader (Python, TypeScript, Go, Rust, etc.) can implement filename encoding, parsing, hashing, and field rebuilding using only this specification and the plain-JSON conformance vectors under `tests/conformance/meta/`, without reading FeS2 source code.

---

## 1. `kb.yaml` Declaration & Format Versioning (No `version:` Bump)

Moving declared metadata out of Markdown frontmatter into `.kb/meta/` **does not bump `kb.yaml` `version:`**. A Format-1 KB stays at `version: 1` (or omits `version:`); freshly initialized KBs (`fes init`) also write `version: 1` (with `strict_fields: true`). Legacy Format-2 KBs continue to read at `version: 2`.

Every meta behavior is **strictly opt-in** through `meta_fields` in `kb.yaml`: a KB that declares no `meta_fields` moves zero frontmatter fields and leaves untouched entry bytes identical.

Meta support is signaled strictly through two keys in `kb.yaml`:

```yaml
version: 1
meta_format_version: 1
name: editorial
types:
  draft:
    meta_fields:
      - revision_log
      - editorial_notes
      - sources[].verified
      - sources[].archive_url
      - claims[].outcome
      - claims[].checked
      - provenance.agent_confidence
    fields:
      status: { type: select, options: [draft, review, published] }
```

- **`meta_format_version: <u32>`**: Integer format version of `.kb/meta/*.jsonl`. Current version is `1`.
  - **Graceful degradation for unknown versions:** If `meta_format_version` is `0` or greater than the maximum version understood by the reader (e.g. `meta_format_version: 99`), the reader **MUST** still read all Markdown entry content normally, skip reading `.kb/meta/` records, refuse mutating `.kb/meta/` writes with `SCHEMA_MISMATCH`, and emit a clear diagnostic warning.
- **L0 durability invariant:** Deleting `<kb>/.kb/` completely must **never** make Markdown entries unreadable. Content reads without `--with-meta-fields` return identical entry content whether `.kb/` exists or not.
- **`meta_fields: defaults | [...]`**: Declared at KB top level (`meta_fields:`) and/or per type (`types.<type>.meta_fields:`).
  - **Omitted**: no opt-in; nothing moves out of frontmatter.
  - **`meta_fields: defaults`** (top-level or per-type): opts into the conservative ADR-0055 defaults — `created_at`, `updated_at`, `reviews`, and `qa_assessments` on every type, plus `status_change_log`, `agent_context`, `evidence`, and `checkpoints` on `task` types (no split sub-keys; a KB that wants split sub-keys or other fields declares them explicitly).
  - **Explicit list `[...]`**: replaces defaults for that KB or type. An explicit empty list `types.<type>.meta_fields: []` opts that type back **out** even when top-level `meta_fields: defaults` is set.
  - `fes schema` lists the declarations in effect for each type under `types.<type>.meta_fields`, with `defaults` expanded and refused declarations left out.
  - **Named writer tokens**: Three default tokens name a writer rather than a frontmatter key: `checkpoints` (on tasks/claimable types), `reviews`, and `qa_assessments`.
  - Supported path syntaxes:
    - `<field>` — whole non-never-meta frontmatter field or named writer token (e.g. `revision_log`, `status_change_log`, `checkpoints`, `reviews`, `qa_assessments`).
    - `<field>.<subkey>[.<nested>...]` — dotted sub-key on a non-never-meta object field (e.g. `provenance.agent_confidence`).
    - `<field>[].<subkey>` — split sub-key on items of a field with a closed split-list (`sources[]` or `claims[]` ONLY; exact `[]` with no whitespace inside).
  - Overlapping whole + sub-key declarations on the same root field (e.g. `provenance` + `provenance.agent_confidence`) are refused with `SCHEMA_MISMATCH`.

### 1.1 Canonical Key Folding, Never-Meta List, and Closed Split-Lists

Before checking whether a declaration is legal, parsers **MUST** fold each declaration string:
1. Trim leading/trailing ASCII whitespace.
2. Repeatedly strip leading `metadata.` prefixes case-insensitively (e.g. `Metadata.Sources[].Verified` -> `sources[].verified`).
3. ASCII-lowercase field and sub-key segments.
4. Fold `_schema-version` to `_schema_version`.

#### Never-Meta Whole Fields (MUST REFUSE with `SCHEMA_MISMATCH`)

The following 17 canonical fields hold authoritative entry content or identity and **MUST NEVER** be declared whole (nor with dotted non-list syntax):

`id`, `type`, `title`, `body`, `links`, `tags`, `date`, `status`, `summary`, `sources`, `claims`, `corrections`, `aliases`, `assignee`, `assigned_at`, `lifecycle`, `_schema_version`.

#### Closed Split-Lists on Never-Meta Fields (MUST REFUSE any other sub-key with `SCHEMA_MISMATCH`)

Only the following sub-keys may be declared using `<field>[].<subkey>` on never-meta fields:

| Never-meta field | Permitted closed split-list sub-keys | Must stay in frontmatter (examples) |
| :--- | :--- | :--- |
| `sources[]` | `verified`, `verified_date`, `verified_by`, `archive_url`, `confidence` | `url`, `title`, `publisher`, `date`, `id` |
| `claims[]` | `outcome`, `checked`, `read`, `found_by`, `verified_by` | `id`, `assertion`, `value`, `type`, `span` |
| All other 15 never-meta fields (`id`, `type`, `title`, `body`, `links`, `tags`, `date`, `status`, `summary`, `corrections`, `aliases`, `assignee`, `assigned_at`, `lifecycle`, `_schema_version`) | **NONE** | Everything (e.g. `links[].note`, `tags[]` are refused) |

Non-never-meta fields (e.g. `status_change_log`, `revision_log`, `fact_check_log`, `manuscript_review`, `publish_audit`, `editorial_notes`, `provenance.agent_confidence`, plus named writer tokens `checkpoints`, `reviews`, `qa_assessments`) may be declared whole or by dotted object sub-key (`field.subkey`). List-item `[].<subkey>` syntax is **refused** on any field without a closed split-list (only `sources[]` and `claims[]` allow `[].<subkey>`), preserving the invariant that `value_hash` never depends on `kb.yaml`'s `meta_fields`.

Two `sources[]` items may share a `url`, as when one page is cited twice. Every reader (`meta_fields`, `kb_meta`, `meta list`, `inline`) finds the item by its key and then by `value_hash`, so an explicit `id:` is needed only when the two items are otherwise equal. A record that has `data.item_id` is matched by `id:`, or by `url` or `title` for a source without an `id:`; one that has only `source_ref`, as Pyrite writes, is matched by `url` or `title` even when the item has an `id:`. `fes migrate` and a whole-field `fes patch --set` are stricter: they still refuse items that share a key and hold or have meta values, and ask for an `id:`. `kb_meta_append` with a `data.item_id` that several differing items share records the item at `data.source_index` (0-based), and refuses with `META_ITEM_UNMATCHED` when that is absent or names none of them. It also refuses when `data.source_index` points at a source that has the URL but is named by its own `id:`.

---

## 2. Companion Filename Encoding (`<kb>/.kb/meta/<encoded>.jsonl`)

The entry ID is the text of the file's `id:`. A number or a boolean counts as its text: `id: 2024` is the ID `2024`, with the ledger `2024.jsonl`. A number is written in its plain form, so `id: 0x10` is `16` and `id: 1.50` is `1.5`; quote the ID to keep it as typed. A file with no `id:` takes its ID from its path.

Every entry ID `raw` (UTF-8 string) maps deterministically to a single flat filename directly under `<kb>/.kb/meta/`:

### 2.1 Direct Encoding (`len(utf8(raw)) <= 180` AND `len(utf8(direct)) + 6 <= 240`)

1. Scan `raw` by Unicode scalar value:
   - `'%'` -> `"%25"`
   - `'/'` -> `"%2F"`
   - Any other Unicode scalar value -> emitted verbatim as UTF-8.
2. Let `direct` be the resulting string.
3. If `raw.as_bytes().len() <= 180` **and** `direct.as_bytes().len() + 6 <= 240` (where `6 == ".jsonl".len()`), the filename is:
   ```text
   <direct>.jsonl
   ```
   Examples:
   - `"note-1"` -> `"note-1.jsonl"`
   - `"events/2026-04-12"` -> `"events%2F2026-04-12.jsonl"`
   - `"a%b"` -> `"a%25b.jsonl"`
   - `"foo%2fbar"` (literal `%2f` in ID) -> `"foo%252fbar.jsonl"`
   - `"café/note"` -> `"café%2Fnote.jsonl"`

**Decoding a direct filename:** Strip `.jsonl`, then perform a **single left-to-right pass** replacing `%25` -> `%` and `%2F`/`%2f` -> `/` (so `%252f` decodes back to literal `%2f`, never `/`).

### 2.2 Bounded Hashed Encoding (`len(utf8(raw)) > 180` OR `len(utf8(direct)) + 6 > 240`)

When either UTF-8 byte bound is exceeded (e.g. a 181-byte ID, or an ID with many `/` characters whose encoded filename exceeds 240 bytes):

1. Build `prefix` by iterating over the first `96` Unicode scalar values (`raw.chars().take(96)`):
   - `'/'` -> push `'-'`
   - ASCII alphanumeric (`[A-Za-z0-9]`) or `'.'`, `'_'`, `'-'` -> push character verbatim
   - All other characters (including non-ASCII and `'%'`) -> skip
2. Trim any trailing `'-'` or `'.'` characters from `prefix`.
3. If `prefix` is empty, set `prefix = "entry"`.
4. Compute **128-bit FNV-1a** over the exact UTF-8 bytes of `raw`:
   - `OFFSET_BASIS = 0x6c62272e07bb014262b821756295c58d`
   - `PRIME        = 0x0000000001000000000000000000013b`
   - For each byte `b` in `utf8(raw)`:
     `hash = ((hash ^ b) * PRIME) mod 2^128`
5. Format as lowercase 32-digit zero-padded hex:
   ```text
   <prefix>--h<digest:032x>.jsonl
   ```
   (Maximum length: `96 + 3 + 32 + 6 = 137 <= 180` bytes.)

### 2.3 Case-Insensitive Filesystem Collisions

On case-insensitive filesystems (APFS, NTFS), two distinct IDs `a != b` whose encoded filenames satisfy `encode(a).eq_ignore_ascii_case(encode(b))` (for example `"Foo"` -> `"Foo.jsonl"` and `"foo"` -> `"foo.jsonl"`) collide to the same file on disk. Writers **MUST** enforce case-insensitive entry ID uniqueness (`DUPLICATE_ID`) and lint **MUST** flag case-only ID collisions.

Readers **MUST** compare the stored file name with the encoded ID exactly. Opening `Foo.jsonl` can return `foo.jsonl` on these filesystems, and those records belong to `foo`. Writers **MUST NOT** append to, replace or remove a ledger whose stored name differs in letter case; `fes` refuses with `DUPLICATE_ID`. To carry records over to an ID in another letter case, rename the ledger file.

---

## 3. JSONL Record Envelope, Tolerant Parsing & Delete Boundary

Each non-empty line in `.kb/meta/<encoded>.jsonl` is a compact UTF-8 JSON object with the following fields (pinned to `fes2_model::MetaRecord`):

| Field | Type | Required | Description |
| :--- | :--- | :--- | :--- |
| `id` | `string` | Yes | Record identifier (deterministic `m-mig-<16hex>` for migrated records, `m-<ms>-<seq>` for appended records). |
| `ts` | `string` (RFC 3339 UTC) | Yes | Timestamp of the record. |
| `author` | `string` | Yes | Actor or tool identifier (e.g. `"fes-migrate"`, `"agent:reviewer"`, `"human:alice"`). |
| `kind` | `string` | Yes | One of `"verification"`, `"sweep"`, `"challenge"`, `"work_log"`, `"pass_log"`, `"review"`, `"absorption"`, `"comment"`. |
| `target` | `string` | Yes | Compact target string: `"entry"`, `"field:<name>"`, `"block:^<id>"`, `"heading:<slug>"`, or `"quote"`. |
| `quote` | `string` | No | Exact body quote when `target == "quote"`. |
| `value_hash` | `string` | No | Content hash anchoring the checked value (`sha256:<64-hex>` for every target kind: entry, field/item, block, heading, and quote; legacy `blake3:<64-hex>` records remain verified read-only without rewriting). |
| `anchored_excerpt` | `string` | No | Optional bounded (<= 8 KiB) prior text snapshot for stale diffs. |
| `anchored_excerpt_truncated` | `bool` | No | Omitted when `false`; `true` if `anchored_excerpt` was truncated. |
| `source_ref` | `string` | No | External citation or **`sources[]` item key** (`url`, or `title` when item has no `url`). |
| `scope` | `string` | No | Search/sweep scope for `sweep` records. |
| `verdict` | `string` | No | Record verdict (e.g. `"verified"`, `"unconfirmed"`, `"holds"`, `"deleted"`). |
| `resolved` | `bool` | No | Defaults to `false`; `true` on challenge resolution records. |
| `supersedes` | `string` | No | Record `id` superseded by this record. |
| `data` | `object` | No | Structured payload map (omitted when empty). |
| `note` | `string` | Yes | Human/agent summary line. |

### 3.1 Tolerant Parsing

Readers parsing `.kb/meta/<encoded>.jsonl` for rebuild or display:
- Skip blank/whitespace-only lines silently.
- Skip malformed JSON lines (recording line number and parse error as a diagnostic warning rather than failing entry reads). Strict `lint` (`corrupt_meta`) reports every malformed line as an error.

### 3.2 Delete Boundary (`verdict: "deleted"`)

When an entry is deleted (without `--purge-meta`), `.kb/meta/<encoded>.jsonl` is retained on disk with an appended `work_log` record whose `verdict` is `"deleted"` (and `data.tombstone: true`).

**Mandatory read rule:** Find the **last** record in the file where `kind == "work_log"` and (`verdict` equals `"deleted"` case-insensitively, or `data.tombstone == true`). Only records **strictly after** that index are active. Any entry re-created with the same ID **MUST NEVER** read records from before or including the latest `"deleted"` boundary.

---

## 4. `sha256:` `value_hash`, RFC 8785 (JCS) & YAML 1.2 Core Schema Mapping

Field, list-item, and entry meta records anchor their checked value with:

```text
value_hash = "sha256:" + lowercase_hex(SHA-256(utf8(JCS(normalized_value))))
```

### 4.1 YAML 1.2 Core Schema -> JSON Mapping

1. Parse frontmatter under the YAML 1.2 core schema.
2. **Dates and timestamps stay JSON strings** (e.g. `2026-04-12` -> `"2026-04-12"`). A plain (unquoted) timestamp with an offset becomes that instant in UTC (`2026-01-01T10:00:00+02:00` -> `"2026-01-01T08:00:00Z"`); a quoted one is a string and stays as written. `kb_meta` therefore hashes values from the file's text, not from parsed frontmatter.
3. **Non-finite floats (`NaN`, `.inf`, `-.inf`) MUST be rejected** — never emit `Infinity`, `-Infinity`, or `NaN`.
4. Numbers serialize per RFC 8785 §3.2.2.3 (ECMAScript `Number::toString`: `-0.0` -> `0`, `1.0` -> `1`, `118.50` -> `118.5`, fixed decimal for `[1e-6, 1e21)`, exponential `e+`/`e-` otherwise).
5. Strings serialize per RFC 8785 §3.2.2.2 (`\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`, `< 0x20` as `\u00xx`, all other Unicode scalar values emitted literally without escaping `/`).
6. Object keys are sorted lexicographically by **UTF-16 code units** (RFC 8785 §3.2.3), with zero insignificant whitespace (`{"a":1,"b":2}`).

### 4.2 Closed Split-Key Exclusion Before Hashing

Before canonicalizing a list item for `value_hash`:
- For **`sources[]`** items (JSON objects): strip all closed split-list keys (`verified`, `verified_date`, `verified_by`, `archive_url`, `confidence`) before calling JCS + SHA-256.
- For **`claims[]`** items (JSON objects): strip all closed split-list keys (`outcome`, `checked`, `read`, `found_by`, `verified_by`) before calling JCS + SHA-256.
- For **mappings** with declared sub-keys (e.g. `provenance.agent_confidence`): strip nothing. A mapping has no closed split-list, so the hash covers every key the file holds, declared or not.

Because the hash depends only on the file and the closed split-lists, editing `kb.yaml`'s `meta_fields` to add or remove a split sub-key **never turns existing meta records stale**.

### 4.3 Passage Anchor Hashing (`entry`, `block:^<id>`, `heading:<slug>`, `quote`)

Every new meta record carrying a `value_hash` writes `sha256:<64-hex>` regardless of target kind. The exact bytes hashed for each passage target are:

- **`entry`:** `sha256:` over the canonical RFC 8785 JCS entry-content object `{"fields": {...}, "body": "..."}` containing only the content-bearing `NEVER_META_FIELDS` (excluding `status`, `assignee`, `assigned_at`, `lifecycle`, `_schema_version`, and all non-never-meta fields, with closed split-keys stripped from `sources[]` and `claims[]`) and the entry body with leading/trailing contract whitespace trimmed (not collapsed); see `tests/conformance/pyrite/meta/hash/entry-*.json`.
- **`block:^<id>`:** Take the enclosing Markdown block span (`start_line..=end_line`), strip the trailing or standalone `^<id>` marker (and any empty blockquote prefix line left behind by a standalone marker), trim trailing whitespace, collapse every run of ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`, `'\x0C'`) to a single ASCII space (`0x20`) and trim leading/trailing ASCII whitespace, then hash the resulting UTF-8 bytes with SHA-256.
- **`heading:<slug>`:** Take the heading line through the end of its section subtree (stopping before the next heading of equal or higher level outside code fences), collapse every run of ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`, `'\x0C'`) to a single ASCII space (`0x20`) and trim leading/trailing ASCII whitespace, then hash the resulting UTF-8 bytes with SHA-256.
- **`quote`:** Collapse every run of ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`, `'\x0C'`) in the `--quote` string to a single ASCII space (`0x20`) and trim leading/trailing ASCII whitespace (verifying it occurs as a substring of the ASCII-whitespace-collapsed entry body), then hash the resulting UTF-8 bytes of the collapsed quote with SHA-256.

**Legacy `blake3:` compatibility (read-only):** Historical meta records whose `value_hash` begins with `blake3:` continue to be verified read-only with BLAKE3 (against the exact same normalized bytes for `block`/`heading`/`quote`, the raw entry bytes for `entry`, and legacy UTF-8-sorted canonical JSON for `field:<name>`). Unchanged passages stay fresh; changed passages turn stale; existing ledgers are never rewritten.

**Non-meta hashes unchanged:** Optimistic concurrency hashes (`content_hash`, `frontmatter_hash`, `body_hash`) and cache keys are not meta records and remain `blake3:`.

---

## 5. Record Keys, Public vs. Internal `data` Keys, and Rebuild Rules

### 5.1 Public vs. Internal `data` Keys

- **Public envelope keys in `data`:**
  - `source_key`: top-level frontmatter field name (e.g. `"revision_log"`, `"sources"`, `"claims"`) or, for a mapping sub-key in the older shape (§5.2, step 5), its dotted path (`"provenance.agent_confidence"`).
  - `pass_index` / `source_index`: 0-based integer ordering index for list elements.
  - `item_id`: explicit item `id:` for `claims[]` and any non-source list item (replaces legacy `v1_claim_id`).
  - `subkey`: sub-key path, only beside a dotted `source_key`.
  - `raw_text`: original string scalar payload for string-valued whole fields/items.
  - `value`: original scalar payload (`bool`/`number`) or the sub-key's value beside a dotted `source_key`.
  - `items`: nested array element payload.
- **Record key rules for list items:**
  - `sources[]`: keyed by top-level `source_ref` = item's trimmed `url`, or trimmed `title` when no `url` is present.
  - `claims[]` and any other list: keyed by `data.item_id` = item's trimmed `id`.
  - An item with no key (`url`/`title` for sources, `id` for claims/other lists) cannot receive meta records until a key is added explicitly.
- **Internal keys (MUST be ignored by `rebuild_meta_fields`):**
  - Any record where `data.source_key == "v1_snapshot"` or `data.source_key` begins with `"_"`.
  - Delete boundary records (`kind == "work_log"` and `verdict == "deleted"`).
  - Superseded records (any record whose `id` is referenced by a later active record's `supersedes`).
  - Inlined records and `inlined` markers: a `work_log` record with `verdict == "inlined"` names plain string record IDs in `data.inlined` (non-string elements are ignored). Every named earlier record reads as `history` (never attached, never stale/orphaned/duplicate, never under `both`, supplies no value), and the `inlined` marker itself reads as `history`. `fes meta list` and `verification.state` give a named verification as `superseded` (by the marker's `id`), and it counts neither as a passed nor as a stale check in the epistemic state or `fes lint`. Named records are retired first, and the newest check left for an anchor then counts: a check that a named one had replaced only by being newer is in force again, and can be fresh or stale. One retired by an explicit `supersedes` stays retired.

#### Which check replaces which

A newer passed verification replaces an older one of the same anchor, also without `supersedes`. Every item of a list has the same `target` (`field:sources`), so for a record about one item the anchor includes that item. A check of one item **MUST NOT** retire a check of another, or a check of the whole list.

- The item is found as in §5.2, step 4: by its key, then by `value_hash`. A `sources` record is about one item only when its `data` has `item_id`, `source_key` or `source_index`; otherwise its `source_ref` is evidence for a check of the whole list.
- If only one item has the key, a record with that key is about that item, whatever its hash. A check made after an edit therefore replaces the one made before it. Sources can share a URL, so readers keep two records apart when they name a source by URL and give different `source_index` values: one may be about a source that has another URL now, or is gone.
- If several items share the key and none has the recorded hash, it is not certain which one the record is about. Readers keep it in force, and it is stale. `fes` writes `supersedes` for one such record with each new check, but only while as many stay as there are items with the key that have no check of what they say now. The entry is therefore stale until each of them is checked. `source_index` only picks which of them goes first.
- If no item has the key any more, as after an edit of the URL of a source without an `id:`, the record stays in force and is stale. Name it in `supersedes` to retire it. `fes` does so itself when a source with that URL, and no other, has an `id:` now and is checked again.

#### A moved record is not a check

A record written only to move values out of the entry file holds those values and nothing more. It supplies them to `meta_fields` and `kb_meta` like any other record, but it is not a check: a reader **MUST NOT** count it as a passed, stale or failed verification, so the entry's epistemic state is the same before the move, after it, and after `inline`. Its `value_hash` still decides whether its values attach (§5.2), and its `supersedes` still retires the record it restates.

- `fes` treats a record as moved when its `author` is `"fes-migrate"` or `"pyrite kb meta"`, or its `id` starts with `m-mig-`, and its `data` has a `source_key` (or a `v1_*` key, from early `fes migrate` releases).
- Whoever wrote it, a `verification` record with `data.verified: false` never counts as a passed check.
- A check made after the move is a new record by the person or agent who made it, for example with `fes meta verify`.

### 5.2 Deterministic `rebuild_meta_fields(frontmatter, records, declared)` and `kb_meta`

1. Slice `records` to only records strictly after the latest `"deleted"` boundary.
2. Skip internal records (`v1_snapshot`, `_`-prefixed, delete boundaries); retire `inlined` markers, earlier records named by a plain string ID in an `inlined` marker's `data.inlined`, and superseded records as `history`.
3. **Whole declared fields (`<field>`):**
   - Select active records with `data.source_key == field` (or `target == "field:<field>"` when `source_key` absent).
   - **File wins (`both` + `history`):** When the entry file carries `<field>` (including an explicit `null`), the file's value wins, `<field>` is reported under `both`, and the overridden ledger record is reported as `history` (never `current`).
   - **Whole-value shape (`data.shape == "value"`):** A whole-field record with `data.shape == "value"` holds the field's whole value (replacing any earlier value). A record without `data.shape` is a list-item record that appends to a list in line order; if an item record follows a `data.shape == "value"` record whose value is **not** a list, the item record reads as `history` and the whole value stands unchanged.
   - If the field also exists in `frontmatter` and the record carries a `value_hash` that differs from `jcs_sha256(frontmatter[field])`, report it as **stale** and exclude it.
   - Strip envelope keys (`source_key`, `pass_index`, `source_index`, `item_id`, `v1_claim_id`, `claim_index`, `item_index`) from `data` (restoring `v1_*` backup keys if present).
   - Reconstruct item value:
     - Single key `raw_text` (string) with `verdict == null` -> JSON string.
     - Single key `value` with `verdict == null` -> JSON scalar.
     - Single key `items` (array) with `verdict == null` -> JSON array.
     - Otherwise -> JSON object; if top-level `verdict` is non-null and `verdict` is not already in the object (and neither `decision` nor `outcome` already equals `verdict`), restore `"verdict": rec.verdict`.
   - If any matching record has `pass_index` or `source_index`, sort by `(index, line_order)` (latest wins on duplicate index) and emit a JSON array; otherwise emit the latest record's reconstructed value (mapping or scalar).
4. **Split list-item sub-keys (`<field>[].<subkey>`):**
   - Look up `frontmatter[field]`. If missing or not an array, every matching record is reported once as **orphaned** and excluded.
   - Clone the frontmatter array as the rebuilt view.
   - For each active record matching `field`:
     - Extract item key (`source_ref` for `sources`, `data.item_id` for `claims`/others). If missing, or no item in the current frontmatter list has it, report once as **orphaned** and exclude.
     - Compute `expected = compute_item_value_hash(field, item)` for each item with that key.
     - If `record.value_hash` equals none of them, report as **stale** and exclude (NEVER apply stale sub-keys as current!).
     - If it equals more than one, the items are **duplicates**: exclude the record, and report it under `duplicates` in `kb_meta` and as orphaned in `rebuild_meta_fields`. `source_index` never decides between them.
     - If it equals exactly one, merge each declared `subkey` present in `record.data` into the corresponding rebuilt item (`rebuild_meta_fields` omits explicit `null` sub-key values; `kb_meta` preserves them). Whenever the file item already carries `subkey` (including explicit `null`), the file's value wins: `<field>[<idx>].<subkey>` is reported under `both`, the record is reported under `history`, and any other non-overridden sub-keys on the same record still attach.
   - **Unknown != `false`:** If a declared split sub-key has no fresh meta record (and is absent in frontmatter), **omit the key completely**. Never fabricate `false` or `"unverified"`.
5. **Dotted object sub-keys (`<field>.<subkey>`):**
   - A record gives a mapping sub-key in one of two shapes, and every reader **MUST** give the same value for both:
     - `{"source_key": "provenance", "agent_confidence": 0.92}`: names the mapping and holds each value under its sub-key (a nested one under its dotted path, `"b.c"`). One record may hold several. `fes migrate` and Pyrite write this shape. `source_key` and `restore` are never read as sub-keys.
     - `{"source_key": "provenance.agent_confidence", "subkey": "agent_confidence", "value": 0.92}`: names one sub-key. Earlier `fes migrate` releases wrote it. `fes migrate` still does for a sub-key named `source_key`, `restore`, `item_id`, `source_hash`, `layer_hash`, `durable_claim` or `transition`, because those names mean something else directly in `data`, and for a mapping named `v1_snapshot`, because an undotted `source_key` of that name marks an internal record.
     - `subkey` and `value` beside an undotted `source_key` are ordinary sub-keys with those names.
   - A record without `value_hash` is **history** and gives no value. A record without `data.source_key` is a verdict on its target and gives no value.
   - Compute `expected` over the whole of `frontmatter[field]`, including any declared sub-key still in the file. If the field is absent or not a mapping, the record is **stale**.
   - Check `record.value_hash == expected` (report stale and exclude on mismatch), then merge fresh sub-key values into a cloned view of `frontmatter[field]`. Whenever the file object already carries a declared sub-key (including explicit `null`), the file's value wins, the path is reported under `both`, and the record is reported under `history`. A hash mismatch is reported as stale whether or not the file carries the sub-key.

---

## 6. Move-Only-Declared Conversion, Inverse (`inline`), and Bounded Writeback

- **Move-only-declared (`fes migrate`):**
  - Moves **only** fields/sub-keys declared in `kb.yaml` `meta_fields:`.
  - Leaves a mapping in the file, with a warning, when moving its declared sub-keys would empty it: the records would have no value to be checked against.
  - Leaves a whole field in the file, with a warning, when the records already in force would make it read as another value: a list that lost, changed or reordered items, or a list that replaces a text value or a mapping. List-item records do not say which list they came from, so moving it would mix the two. The file's value is the one read, and the field is reported under `both`.
  - Reuses a record already in the ledger only while it is in force and is the one that gives the value. Any other move is a new record with its own `id`, so a value that returns after an inline is recorded again. With `--out` into a directory used before, a value that only a migrate or an inline in the output copy retired is in force again, in a new record, because its entry files are replaced. When the source retires a value later, that record is retired too.
  - Only appends to a ledger. A line already there keeps its bytes, also one that cannot be read, and a damaged deletion marker still ends the records before it. A value that moves again under another hash gets a new record whose `supersedes` names the old one. So does a value of a list item that is recorded again because a later record of that item follows the old one. With `--out` into a directory used before, a damaged line in either copy of a ledger stops the run, because its place in the other copy is not known.
  - When a move changes a mapping's hash, restates the records that give its other sub-keys under the new hash, with `supersedes`.
  - A KB with no `meta_fields:` moves zero frontmatter fields, keeps `version:` unchanged (`1` stays `1`), and leaves untouched entry bytes identical.
  - Preserves numeric `priority` (e.g. `1..=10`) as `type: number` and declares every observed field on every type (reporting fields seen on `< 3` entries as `rare_fields`).
- **Inverse (`fes meta inline` / `fes migrate --inline`):**
  - Runs `rebuild_meta_fields` and byte-preservingly patches rebuilt declared fields/sub-keys back into entry frontmatter.
  - Also restores a mapping that an earlier `fes migrate` removed after moving out its last key. Those records hold the hash of `{}`, and every other reader reports them as **stale**.
  - Writes the entry file first, then appends to the ledger one `work_log` record with `verdict: "inlined"` whose `data.inlined` names every record that gave a value now in the file. Those records are history from then on (§5.1).
  - Restates what a named record still gives (a sub-key that is no longer declared) in a new record whose `supersedes` names the old one. When writing a sub-key changes a mapping's hash, restates every record that gives another sub-key of that mapping under the new hash.
  - Also marks records whose values the file already holds unchanged, as an earlier release or an interrupted run left them. A record whose value differs from the file's is left alone.
  - A second run appends nothing.
  - Leaves entries that share an `id` alone, with a warning, as `fes migrate` does: they share one ledger.
  - Extract followed by `inline` round-trips every entry (split `sources[]`/`claims[]`, list/mapping/string pass logs, dotted object sub-keys, and entries with no declared fields) to an equal parsed YAML/JSON value.
- **Safe bounded-read writeback (`fes patch` whole-field `Set`):**
  - When replacing a list field that has declared split sub-keys or active item meta records:
    - **Same key, same JCS `sha256:` hash:** preserve existing in-file split sub-keys omitted from the incoming payload.
    - **Same key, different JCS `sha256:` hash:** strip old in-file check keys from the file, write them to `.kb/meta/` anchored to the old hash (making them stale), and report a warning in `WriteOutcome.warnings`.
    - **A check value copied from an earlier record:** when the file has no value for a check key of that item, and the payload gives one that a record not in force for the item also gave, leave it out and report a warning. A caller that patches twice from one `meta_fields` read would otherwise write the old check onto the edited item. This is decided for the item as a whole: if the payload gives it any check value that no record of the item gave and the file does not hold, such as another `verified_by`, it is a new check and all its values are written. A new `archive_url` or `found_by` does not count, because neither says that someone checked the item. Numbers are compared by value, so `1` is a copy of `1.0`. If it is not a new check, the patch does not edit the item, and either a record in force gives another value for a key that would be left out or the file has another value for one of the other check keys, refuse with **`META_ITEM_UNMATCHED`**. The patch would otherwise succeed and keep the other value, or write only half of the check. The order of the records does not matter. No reader takes a value from a record without `data.source_key`, so such a record is not an earlier check here. A record that names only a URL and matches no item may be about any source with an `id:`, unless the source at its `source_index` has that URL. An item that was removed and added back under another key is not recognised.
    - **Missing existing item with meta, or ambiguous same-key duplicate without explicit `id:`:** refuse with **`META_ITEM_UNMATCHED`** instructing the caller to use item-level `PatchOp::Remove` (`--remove <field>=<source_ref|item_id>`) or add explicit `id:`.
  - Item-level `PatchOp::Remove` matches object list items by explicit `id:` or `source_ref` (not only whole-object equality).
