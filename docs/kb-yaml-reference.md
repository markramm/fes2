# `kb.yaml` Schema Reference (`version: 1` & `2`)

Cold-start reference for FeS2 declarative knowledge base schemas (`version: 1` and `version: 2`, supported range `1..=2`). Every KB directory contains one `kb.yaml` at its root; `fes init` writes `version: 1` with `strict_fields: true`, Format-1 KBs open in place with zero migration, and `version: 2` is equally supported. Run `fes schema` to inspect the resolved schema and `fes lint` to validate entries against it.

---

## 1. Top-Level Structure

```yaml
version: 2                      # Optional (defaults to 1; supported: 1..=2; `fes init` writes 1).
name: my-kb                     # Required. Safe KB identifier (no '/', '\', '..', or control chars).
description: "Research KB."     # Optional human/agent summary shown by `fes orient` and `fes schema`.
read_only: false                # Optional (default: false). Refuses all mutating writes with PERMISSION_DENIED.

ignore_globs:                   # Optional. Relative glob patterns skipped by sync, query, and lint.
  - "**/README*.md"
  - "scratch/**"

epistemic:                      # Optional truth-functional verification policy.
  require_primary_tier: false   # Default: false. When true, positive verifications require source_tier 1A|1B|2 + --source.
  allow_kb_self_citation: false # Default: false. When false, kb:<id> / <known-kb>:<id> sources cannot verify entries.

context:                        # Optional directory-scoped guidance surfaced by `fes orient`.
  /: "Root guidance for humans and agents."
  claims/: "Atomic, falsifiable claims backed by primary sources."

relations: { ... }              # Optional typed graph relation declarations (inverse, epistemic_role, topology).
types: { ... }                  # Entry type definitions (fields, state_machine, protocols, paths).
orient_profiles: { ... }        # Optional budgeted role profiles for `fes orient <profile> [<id>]`.

pack:                           # Optional reference-pack provenance (never an `unknown_schema_key` warning).
  name: seam-reference          # Optional non-empty string/number: pack identifier.
  version: 1.4.0                # Optional: the pack's own version (read as text; quote "1.10" so YAML keeps the zero).
  covers_version: "2.1"         # Optional: version of the upstream thing the pack documents.
  freshness_days: 90            # Optional positive integer: how long the pack is considered current.
                                # Other sub-keys are preserved untouched.

search:                         # Optional retrieval defaults (never an `unknown_schema_key` warning).
  semantic:
    min_score: 0.30             # Optional cosine cutoff in [-1.0, 1.0] (default 0.38; overridden by query `min_score` / `--min-score`).
```

`pack:` must be a mapping; a scalar/list `pack`, a non-positive or non-integer `freshness_days`, or a
non-scalar `name`/`version`/`covers_version` fails `kb.yaml` validation with `SCHEMA_MISMATCH`.

`search:` must be a mapping; `search.semantic.min_score` must be a finite number in `[-1.0, 1.0]`
(`SCHEMA_MISMATCH` otherwise). When omitted, semantic and hybrid queries default to `0.38` unless
overridden per query (`--min-score` / `min_score`).

---

## 2. Universal Base Fields

Every Markdown entry across all types automatically supports six universal frontmatter fields. **Do not redeclare them** inside `types.<name>.fields` (`SCHEMA_MISMATCH`):

| Field | Required | Type | Notes |
| :--- | :---: | :--- | :--- |
| `id` | Yes | string | Unique within the KB; may be auto-generated from `id_template` or slugified `title`. `fes patch` does not change it. |
| `title` | Yes | string | Human-readable entry title. |
| `type` | Yes | string | Must match a key declared under `types:` on `fes create`. |
| `summary` | No | string | Short one-line summary indexed by lexical/semantic search. |
| `tags` | No | list of strings | Free-form facets queried via `fes tags` and `--tag`. |
| `aliases` | No | list of strings | Alternate names indexed for lookup and search. |

---

## 3. Types & Field Definitions (`types:`)

Each key under `types:` declares an entry type:

```yaml
types:
  experiment:
    description: "Structured benchmark or ablation run"
    id_template: "exp-{seq}"           # Optional ID pattern using field placeholders or `{slug}`.
    default_path: "experiments/{id}.md" # Optional relative path template for `fes create`.
    enforce_path: true                 # Optional (default: false). When true, `fes lint` flags mismatched paths.
    unique_while_open:                 # Optional deduplication guard across non-settled entries.
      path: schedule.dedupe_key        # Dotted path to scalar field.
      settled_states: [done, retired]  # Optional; defaults to `state_machine.settled`.
    protocols: { ... }                 # Optional compiled protocol bindings (§6).
    state_machine: { ... }             # Optional lifecycle & transition rules (§5).
    fields:
      seq:        { type: sequence, format: "{:04}" }
      kind:       { type: select, options: [benchmark, ablation, survey], required: true }
      status:     { type: select, options: [draft, running, done, retired], default: draft, required: true }
      score:      { type: number }
      published:  { type: boolean, default: false }
      run_date:   { type: date, required: true }
      updated_at: { type: timestamp }
      owner:      { type: text }
      parent:     { type: ref, target_types: [experiment], inverse: has_child }
      depends_on: { type: ref_list, target_types: [experiment, "shared:dataset"], inverse: depended_on_by }
      metrics:
        type: list
        items:
          type: object
          properties:
            name:  { type: text, required: true }
            value: { type: number, required: true }
      schedule:
        type: object
        properties:
          due_date:   { type: date }
          dedupe_key: { type: text }
```

### Supported Field Types

| `type` | Validated Shape | Extra Attributes |
| :--- | :--- | :--- |
| `text` | String | `required`, `default` |
| `number` | Integer or float | `required`, `default` |
| `boolean` | `true` / `false` | `required`, `default` |
| `date` | ISO-8601 `YYYY-MM-DD` or RFC 3339 date-time string | `required`, `default` (supports `"today"` on top-level `date` fields) |
| `timestamp` | RFC 3339 / ISO-8601 date-time string | `required`, `default` |
| `select` | String matching one of `options` | `options` (required, non-empty), `required`, `default` |
| `sequence` | Auto-incrementing formatted string counter (e.g. `"0001"`) | `format` (e.g. `"{:04}"`), `required` |
| `list` | YAML array | `items` (`{ type, options, target_types, properties, items }`) or `options` (multi-select), `required`, `default` |
| `object` | YAML mapping | `properties` (nested map of `FieldSpec`), `required`, `default` |
| `ref` | Single entry ID or `<kb>:<id>` handle | `target_types` (local type or `"<kb>:<type>"`), `inverse` (must match `relations:` on top-level fields), `required` |
| `ref_list` | List of entry IDs or `<kb>:<id>` handles | `target_types`, `inverse`, `required` |
| `any` | Any valid JSON/YAML value | `required`, `default` |

Every field type above also accepts `detail: true` (default `false`) to mark heavy frontmatter fields as opt-in on default reads.

### Opt-In Detail Fields (`detail: true`)

Any declared field on a type can set `detail: true` (default `false`) to mark heavy structured frontmatter (such as `claims`, `sources`, `updates`, or large audit tables) as opt-in on default reads:

```yaml
types:
  event:
    fields:
      claims:  { type: list, detail: true }
      sources: { type: list, detail: true }
      updates: { type: list, detail: true }
```

- **Storage & indexing unchanged:** `detail: true` fields stay in Markdown frontmatter, remain indexed in SQLite, and continue to work in `fes query --where` and `fes query --fields`.
- **Default `get`:** Omits `detail: true` fields (and `claims` by default) as well as `meta_tail` when `.kb/meta/` records exist, listing omitted names in `EntryProjection.omitted` (JSON) and an `omitted: ...` summary line (Text/Markdown). Pass `--include <field|claims|meta|all>` or `--fields <a,b>` to opt in.
- **Default `orient`:** Omits `detail: true` fields (and `claims`) from focal frontmatter before budgeting and records them in `left_out`, unless explicitly listed in the orient profile's `fields:` (or the focal section's `keep:` / `fields:`).

### Nested `object.properties` & `list.items` Sub-Schemas

FeS2 validates nested `object` and `list` structures recursively on `fes create`, `fes patch` (for touched root fields), and `fes lint`:

- **Closed vs. open `object` fields:**
  - When `properties:` is omitted or empty (e.g., `extra_meta: { type: object }`), the object is **open**—any YAML mapping is accepted while non-mapping values fail validation.
  - When `properties:` is declared, the object is **closed** by default: undeclared nested keys fail validation (unless `fes lint --permissive`), nested `required: true` properties are enforced whenever the parent object is present, and every nested property is validated recursively using the same `FieldSpec` rules.
  - `properties:` is valid **only** on `type: object` (`SCHEMA_MISMATCH` otherwise).
- **Typed `list.items` and multi-select lists:**
  - `items:` is valid **only** on `type: list` (`SCHEMA_MISMATCH` on `ref_list` or scalar types).
  - `items:` accepts `{ type, options, target_types, properties, items }`, enabling typed scalar lists, `select` lists, `list`-of-`ref`, `list`-of-`object` (`items: { type: object, properties: { ... } }`), and arbitrarily nested `object -> list -> object` structures.
  - A `list` field without `items:` that declares `options: [...]` validates as a multi-select list of strings drawn from `options`.
- **Nested `ref` & `ref_list` graph indexing and linting:**
  - Nested `ref` and `ref_list` subfields inside `object.properties` and `list.items` validate `target_types` during `fes lint --rule schema_validation` (supporting both local types and cross-KB `"<kb>:<type>"` constraints).
  - During `fes sync`, nested `ref` and `ref_list` values are recursively indexed into SQLite `idx_edge` (`source_kind = 'ref'`) under their dotted schema path without array indices—for example `owner_ref.lead`, `verdicts.reviewer`, `verdicts.evidence`, or `audit.passes.approver` (and the top-level field name for a `list` of bare `ref` items).
  - Because they live in `idx_edge`, `fes lint --rule broken_link` (including `UnqualifiedCrossKb` hints), `fes lint --rule relation_topology` (when the dotted relation name is declared under top-level `relations:`), and `fes neighbors` (incoming, outgoing, `--relation`, and custom `inverse` names) traverse nested references seamlessly.

### Open-Entry Deduplication (`unique_while_open:`)

Attach `unique_while_open` to a `TypeSpec` to prevent duplicate active entries sharing the same key while allowing reuse once prior entries settle:

```yaml
types:
  ask:
    unique_while_open:
      path: ask.dedupe              # Required: top-level field or dotted path into an object
      settled_states: [done, closed] # Optional: overrides `state_machine.settled`
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, waiting, done, closed]
    fields:
      status: { type: select, options: [open, waiting, done, closed], default: open, required: true }
      ask:
        type: object
        required: true
        properties:
          dedupe: { type: text, required: true }
```

- **`path`** (required): Top-level field name or dotted path through declared `object` properties (or into an open `object`).
- **`settled_states`** (optional): Defaults to `state_machine.settled` when omitted. Every explicitly listed state must be declared in `state_machine.states` (or `fields.status.options` when no `state_machine` exists). State matching is ASCII case-insensitive against `state_machine.field` (or `status`).
- **Scope & enforcement:** Entries in a settled state—or whose key is missing, `null`, whitespace-only, `[]`, or `{}`—are excluded. On `fes create` and `fes patch` (including reopening a settled entry), FeS2 checks uniqueness under the KB write lock and returns `CONFLICT` (`retryable: false`) with a `FieldViolation` on `path` and a suggestion naming the conflicting entry. On disk, `fes lint --rule duplicate_dedupe_key` flags any pre-existing collisions (including across type aliases).

### Authoring Nested Values via CLI / MCP & Design Decisions

Pass structured `object` and `list`-of-`object` values as JSON strings on CLI `-f` / `--field`, `--set`, `--append`, and `--remove` (MCP `kb_create`/`kb_patch` and HTTP `/api/v2/rpc` take native JSON objects/arrays directly):

```bash
# Create an entry with nested object and list-of-object fields
fes create -t experiment --title "Ablation 4" \
  -f kind=ablation -f run_date=2026-12-20 \
  -f 'schedule={"due_date":"2026-12-22","dedupe_key":"exp:ablation-4"}' \
  -f 'metrics=[{"name":"f1","value":0.91}]'

# Replace a nested object or append an object item to a list
fes patch exp-0004 \
  --set 'schedule={"due_date":"2026-12-23","dedupe_key":"exp:ablation-4"}' \
  --append 'metrics={"name":"recall","value":0.89}'
```

#### Evaluated Design Decisions: Nested Defaults, Coercion, and Dotted CLI Flags

1. **Nested property defaults and coercion — kept explicit (not materialized recursively):**
   - `default:` (including `default: today` on `date` fields), `sequence` allocation, and single-scalar CLI coercions (`-f tags=x` -> `["x"]`, integer/boolean -> string for text/select/date) apply **only to top-level fields**.
   - *Why:* Automatically materializing nested `default:` values inside an absent optional `object` would fabricate the parent mapping unexpectedly and defeat optionality and `state_requirements` presence checks; materializing them only when the parent object exists creates asymmetry between absent vs. `{}` objects and between `create` vs. `patch`. Likewise, silent scalar coercion inside structured JSON payloads obscures schema mistakes that are better surfaced as exact `FieldViolation` paths (`verdicts[0].evidence`). Callers wanting a default nested payload can declare a top-level `default:` on the `object`/`list` field itself or pass explicit typed JSON values.
2. **Dotted `-f obj.prop=val` / `--set obj.prop=val` CLI shorthands — deferred in favor of JSON values:**
   - Canonical CLI syntax remains `-f 'obj={"prop":"val"}'`, `--set 'obj={"prop":"val"}'`, and `--append 'items={"k":"v"}'`.
   - *Why:* FeS2's byte-preserving YAML patcher (`fes2-patch`) operates at top-level frontmatter key boundaries so untouched keys, comments, and formatting stay intact byte-for-byte. Dotted partial-key writes would require a deep YAML AST merge engine to avoid clobbering sibling nested comments/anchors, would be ambiguous with literal dots in Format-1 keys and list element indices (`verdicts[0].verdict`), and would introduce a CLI-only mini-DSL that diverges from MCP and HTTP JSON contracts.

---

## 4. Relations, Inverses & Topologies (`relations:`)

Declare directed relations at the top level so graph traversal (`fes neighbors`), epistemic propagation, and `fes lint` topology checks know their inverse names, epistemic polarity, and structural invariants:

```yaml
relations:
  supports:    { inverse: supported_by,   epistemic_role: supports }
  contradicts: { inverse: contradicted_by, epistemic_role: contradicts }
  depends_on:  { inverse: depended_on_by, epistemic_role: depends_on, topology: dag }
  supersedes:  { inverse: superseded_by,  epistemic_role: supersedes }
  subtask_of:  { inverse: has_subtask,    topology: tree, parent: dst }
  related:     { inverse: related } # `inverse == relation_name` defaults to `topology: symmetric`
```

- **`inverse`** (required): Name emitted on incoming edges in `fes neighbors`. Any top-level `ref` / `ref_list` field declaring `inverse:` must match the top-level `relations:` entry for that field name. Nested `ref`/`ref_list` relations may also be declared under `relations:` using their dotted path (e.g. `schedule.parent: { inverse: child_schedules, topology: tree, parent: dst }`) to attach custom inverse names, epistemic roles, or topology enforcement.
- **Undeclared relations:** `fes neighbors` labels their incoming edges with a built-in inverse for common names, in either direction (`amends`/`amended_by`, `supports`/`supported_by`, `contradicts`/`contradicted_by`, `supersedes`/`superseded_by`, `depends_on`/`depended_on_by`, `blocked_by`/`blocks`, `subtask_of`/`has_subtask`, `implements`/`implemented_by`, `tracks`/`tracked_by`, `touches`/`touched_by`, `validates`/`validated_by`, `governs`/`governed_by`, `documents`/`documented_by`). Other names ending in `_by` keep their stored name; the rest get `<name>_from` (e.g. `wikilink_from`, `markdown_link_from`). A declared `inverse` always wins.
- **`epistemic_role`** (optional): `supports`, `contradicts`, `depends_on`, or `supersedes`. Standard names (`supports`/`corroborates`/`evidences`, `contradicts`/`refutes`/`challenges`, `depends_on`/`rests_on`/`premises`, `supersedes`) infer their role automatically when omitted.
- **`topology`** (optional):
  - `tree`: Strict rooted forest with zero cycles; **requires `parent: dst`** (child points to parent, out-degree `<= 1`, e.g. `subtask_of`) or **`parent: src`** (parent points to children, in-degree `<= 1`).
  - `dag`: Directed acyclic graph (diamonds allowed, zero cycles).
  - `network`: General directed graph (cycles allowed; default when `inverse != name`).
  - `symmetric`: Undirected/symmetric relation (cycles allowed; default when `inverse == name`).

---

## 5. State Machines & Transitions (`state_machine:`)

Attach a declarative lifecycle to any declared field (typically a `select` field named `status`):

```yaml
state_machine:
  field: status
  initial: proposed
  settled: [done, wont_do, retired]
  states: [proposed, accepted, in_progress, review, done, wont_do, retired]
  transitions:
    - { from: proposed,    to: [accepted] }
    - { from: proposed,    to: [wont_do],             reason_required: true }
    - { from: accepted,    to: [in_progress, review, done] }
    - { from: in_progress, to: [review, done] }
    - { from: review,      to: [done] }
    - { from: review,      to: [in_progress, accepted], reason_required: true }
  state_requirements:
    review:
      - path: verification_notes
        message: "Add verification notes before entering review"
      - path: schedule.due_date
      - path: checks
        non_empty: false
      - path: checks
        any_item_matches: { pass: fact_check, verdict: holds }
```

- **`transitions`**: When non-empty, `fes patch` and `fes queue transition` reject unlisted `(from -> to)` edges with `TRANSITION_DENIED` and enforce `--reason` when `reason_required: true`. Both append the reason to `.kb/meta/<encoded-id>.jsonl` as a `work_log` record with `data.transition` (`from`, `to`) and `data.reason`; `fes patch` appends one only when a reason is given and the status changes.
- **`settled`**: Terminal states excluded from open-work queues, blocker checks, and `unique_while_open` collisions.
- **`state_requirements`**: Per-state field assertions keyed by declared state names and enforced on `fes create`, `fes patch` (evaluated when the state field changes, the entry is retyped, or a requirement's root field is touched), `fes queue transition`, and `fes lint`. Each rule accepts only four keys (`deny_unknown_fields`):
  - `path` (required): Top-level field or dotted path through declared `object` properties (or into an open `object`; cannot descend into non-object or universal fields).
  - `non_empty` (optional, default `true`): When `true`, rejects missing, `null`, whitespace-only strings, empty lists `[]`, and empty objects `{}` (booleans including `false` and numbers including `0` count as non-empty). When `false`, requires only that the key be present and non-`null` (e.g. `checks: []` passes).
  - `message` (optional): Custom error message emitted in `FieldViolation` and `fes lint`.
  - `any_item_matches` (optional): Non-empty mapping of `{ property: expected_json_value }` exact-equality criteria evaluated against object elements in the list at `path`. Passes if **at least one** list item satisfies **all** listed key-value pairs simultaneously (rejected at schema parse time if empty, if `path` is not a list of objects / open object, or if any key is undeclared in `items.properties`).

---

## 6. Protocols (`protocols:`)

Protocols bind declared fields on a `TypeSpec` to compiled index projections, query operators, queue commands, and lint gates. Supported protocol names:

### `claimable` (Pull-Kanban Queues, WAL & Write-Through Leases, Dispatch Rules & Gates)

```yaml
protocols:
  claimable:
    state: status
    dispatchable_states: [accepted]
    claimed_state: in_progress         # Alias/override for effective_in_progress_state (default: in_progress)
    release_state: accepted            # State restored on release/park (defaults to first allowed dispatchable state)
    write_through: false               # Default: false (ephemeral WAL lease). When true, claims persist to disk under KbWriteLock CAS
    default_ttl_secs: 3600             # Optional per-KB default lease TTL when --ttl / ttl_secs is omitted (default: 1800)
    claimable_states: [accepted]       # Optional additional claimable states (e.g. [open, in_progress] for v1 reclaim)
    allow_reclaim_in_progress: false   # When true, allows claiming in_progress entries with empty assignee or expired lease
    review_state: review
    approved_state: done
    assignee: assignee
    priority: priority
    rank: rank
    blocked_by: blocked_by
    parked_awaiting: parked_awaiting
    retest_after: retest_after
    exclude_id_prefixes: ["epic-"]     # Exclude entries whose ID starts with any prefix (case-insensitive)
    exclude_types: ["epic"]            # Exclude entries matching type: or kind: (case-insensitive)
    exclude_assignees: ["alice", "conductor:*", "*-conductor:*"] # Exact or */? wildcard assignee patterns
    exclude_if_present: ["parked_awaiting", "human_step"]        # Exclude when field is non-null, non-empty, and not false
    exclude_blocked: true              # Default: true; exclude unresolved blocked_by / depends_on (work items only) on ready & retest-due
    exclude_fields:                    # Optional scalar/list value exclusions (supports dotted paths)
      human_only: true
    board:
      wip_policy: warn        # Optional WIP limit behavior (`warn` | `strict`)
      lanes:
        - { name: Backlog,     states: [proposed] }
        - { name: Ready,       states: [accepted] }
        - { name: In Progress, states: [in_progress], include_active_leases: true, wip_limit: 5 }
        - { name: Review,      states: [review],      wip_limit: 3 }
        - { name: Done,        states: [done] }
      gates:
        ready: [no_unresolved_blockers, "has_section:Acceptance Criteria"]
        done:  ["has_meta:work_log", lint_clean]
```

- **Ephemeral vs. write-through claims:** Ephemeral WAL leases (`write_through: false`) are stored only in `<cache_dir>/leases.db` and are **single-host / single-`FES2_CACHE_DIR` only**. Enable `write_through: true` (or pass `--durable`) for dual-running with v1 tools or multi-sandbox workers with distinct `FES2_CACHE_DIR` directories: claims serialize through `.kb/.write.lock`, CAS-patch `status` and `assignee` directly into the entry's frontmatter, and record TTL expiry in `.kb/meta/`.
- **What a claim is for:** An ephemeral lease coordinates agents on **one machine**. A second machine with a clone of the KB has its own lease store, so both can claim the same entry. `queue claim`, `queue pull-next`, `queue board`, and `orient --claim` say where each lease is recorded, and warn when the KB has a Git remote. Durable claims reach other machines only after a commit, push, and pull; two made before that show up as a merge conflict. Claims suit work that is safe to do twice. For anything that must happen exactly once, use a dedicated queue or a person's approval.
- **Never put the cache on a network filesystem** (NFS, SMB, or a synced folder). SQLite WAL is not safe there: the lease store can be corrupted, or two workers can get the same claim. Give each machine its own `FES2_CACHE_DIR` on a local disk.
- **Declarative dispatch rules:** `exclude_id_prefixes`, `exclude_types`, `exclude_assignees` (supporting `*`/`?` globs), `exclude_if_present` (treating `false`, `null`, `""`, and `[]` as absent), `exclude_fields`, and `exclude_blocked` are evaluated consistently across `queue ready`, `queue pull-next`, `queue retest-due`, `queue check-ready`, `queue claim`, and `orient --claim`.
- **What counts as a blocker:** `blocked_by` waits for every target to reach a settled state, whatever its type. `depends_on` waits only for targets whose own type is `claimable`; a target with a lifecycle but no `claimable` protocol (a product, ADR, or component) never keeps an item out of the queue, and neither does a missing target. To wait for such an entry, link it with `blocked_by`.
- **`unclearable_blocker`** (`fes lint` warning): an open item has a blocking link whose target can never settle, because its type has no settled state or no transition path leads from its current state to one.
- `board.lanes` defines columns returned by `fes queue board` (`include_active_leases: true` projects active WAL-leased items into that lane without mutating disk status).
- `board.gates.ready` is checked by `fes queue ready`, `fes queue check-ready`, `fes queue claim`, `fes orient --claim`, and `fes lint` (`no_unresolved_blockers`, `has_section:<Heading>`).
- `board.gates.done` declares completion gates (e.g., `has_meta:<kind>`, `lint_clean`).

### `temporal` (Timeline & Date-Range Indexing)

Bind a single point field (`point: date`) or an interval (`start: start_date`, optional `end: end_date` for open-ended ranges):

```yaml
protocols:
  temporal:
    point: date
    # or interval:
    # start: effective_from
    # end: effective_until
```

To index the dates in a list-of-objects field, use `each:` ([below](#each-one-row-per-item-of-a-list-field)).

### `locatable` (Geographic & Jurisdiction Indexing)

Bind any subset of `lat`, `lon`, `place`, `address`, `country`, `region` (alias `state`), `subregion`, and `code` (alias `fips`), plus optional `slot`:

```yaml
protocols:
  locatable:
    country: country
    region: state
    address: street_address
    lat: latitude
    lon: longitude
```

- **Quoting comma-containing values in `IN` predicates:** For any field or protocol target (such as `locatable.address`), wrap list items containing commas in double or single quotes and escape embedded quotes with `\`, e.g. `--where 'locatable.address IN "washington, dc","washington d.c"'`. Unbalanced quotes fail with `INVALID_ARGUMENT`.

### `quantifiable` & `financial` (Fixed-Point Numeric Projections & Aggregations)

Bind a single figure, or write a fixed list of bindings under `entries` / `figures` / `slots`. Each binding supports `value` (or `amount`), `unit` (or `currency`), `kind` (or `kind_literal`), `summable` (defaults to `false` for `rate`/`ratio`/`percent`/`pct`/`per_diem`, otherwise `true`), `as_of`, `period` (or `fiscal_year`), `denominator`, and `slot`:

```yaml
protocols:
  quantifiable:
    value: amount_usd
    unit: currency
    kind: cost_type
    period: fiscal_year
    summable: true
```

`entries`, `figures` and `slots` hold bindings, not the name of a list field. `figures: claims` indexes nothing, so `fes lint` reports it as an error. For a list field, use `each:`.

#### `each:` (One Row per Item of a List Field)

`quantifiable`, `financial` and `temporal` can index a list-of-objects field, such as a `claims` list with an entry-specific number of figures and dates:

```yaml
protocols:
  quantifiable:
    each: claims              # list-of-objects field on the entry
    when: { type: figure }    # optional: only items whose keys have these values
    value: value              # item keys, not entry fields
    unit: unit
  temporal:
    each: claims
    when: { type: date }
    point: value
```

- Every matching item gives one row. An item is skipped when `value` is not a number or `point` is not a date; text such as `"$766 million"` is not parsed.
- `when` needs every listed key to match. Text is compared without case.
- A row's slot is `claims[<id>]` when the item has a text `id`, otherwise `claims[<index>]`. An index changes when items are reordered.
- An `each:` binding can also be one of the bindings under `entries` / `figures` / `slots`.
- A list field bound to a single-value slot (`value: claims`) is refused with `SCHEMA_MISMATCH`.

### `identifiable`, `connective`, `synthesizing` & `verifiable`

- **`identifiable`**: Normalizes external identifiers for exact search (`schemes: { doi: doi_id, cve: cve_id }` or `{ scheme: doi, field: doi_id }`).
- **`connective`**: Projects hyperedge entries (`relation`, `from`/`to` or `src`/`dst` or `endpoints` list, optional `weight`, `epistemic_role`, `symmetric: true`) into the graph with `via` provenance.
- **`synthesizing`**: Indexes hub-and-spoke syntheses (`spokes`, `sources`, `inputs`; defaults to `depends_on` and `supports`).
- **`verifiable`**: Marks a type as participating in hash-anchored `.kb/meta/` verification workflows.

---

## 7. Role-Scoped Orientation Profiles (`orient_profiles:`)

Profiles configure `fes orient <profile> [<id>]` to assemble a word-budgeted context packet with deterministic section ordering and meta tails:

```yaml
orient_profiles:
  dev:
    description: "Developer brief for one backlog item"
    budget_words: 5000                # Required, >= 1.
    fields: [claims]                  # Optional: opt-in detail fields to keep on the focal entry.
    meta_tail_cap_words: 400          # Optional (alias: meta_tail_words), >= 1.
    priority_kinds: [challenge, review, work_log]
    sections:
      - name: item
        source: entry                 # `entry` | `refs` | `siblings` | `hubs` | `file`
        id: "{id}"                    # Required for `source: entry` (`{id}` expands to focal entry).
        meta_tail: { challenge: 5, work_log: 3 }
      - name: linked_specs
        source: refs                  # Follows declared relations from the focal entry.
        follow: [tracks, touches]     # Required for `source: refs`.
        max: 6
        cap_words: 800
      - name: peers
        source: siblings              # Sibling entries sharing a parent via `from`.
        from: subtask_of              # Required for `source: siblings`.
        keep: [title, status]
        max: 10
      - name: conventions
        source: hubs                  # High-centrality hub entries.
        max: 4
      - name: architecture
        source: file                  # Local Markdown file relative to KB root.
        path: "design.md"             # Required for `source: file` (alias: `file`).
        fallback_glob: "docs/*.md"    # Optional glob fallback if `path` is absent.
        section: "Invariants"         # Optional heading filter (alias: `heading`).
        cap_words: 600
```

**Parameterless profiles.** `fes orient <profile>` (no `<id>`) works when every section is static: `source: entry`
with a literal `id:` (no `{...}`) or `source: file` with a literal `path:` / `fallback_glob:` / `section:`. The result has
no `focal_entry` and no lease (`--claim` and `--cold-copy` still need an entry ID). A profile with any section that
interpolates `{id}` / `{field}` or walks from the focal entry (`refs`, `siblings`, `hubs`) keeps failing with
`INVALID_ARGUMENT` ("requires an entry ID") naming the section. An entry whose ID equals the profile name wins.

Valid `meta_tail` and `priority_kinds` names: `verification`, `sweep`, `challenge`, `work_log`, `pass_log`, `review`, `absorption`, `comment`.

---

## 8. Path Exclusions (`ignore_globs:`)

`ignore_globs` accepts relative glob patterns (`*`, `?`, `**`, `[abc]`) evaluated against KB-relative POSIX paths:

```yaml
ignore_globs:
  - "**/README*.md"
  - "**/*.draft.md"
  - "exports/**"
```

- `README.md` needs no pattern: it is never an entry, in any folder or letter case. `fes lint` warns (`readme_not_an_entry`) when one has `id:` or `type:` in its frontmatter and no pattern matches it. `**/README*.md` also covers names such as `README-dev.md`.
- Ignored files and wholly ignored directory prefixes (such as `exports/**`) are skipped by `fes sync`, `fes query`, and `fes lint`.
- Patterns must be non-empty, relative (no leading `/`), must not contain `..` traversal segments, and must have balanced `[...]` character classes (`SCHEMA_MISMATCH`).
