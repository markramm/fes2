//! The built-in guides printed by `fes help <topic>` and `fes guide <topic>`, one for each name in
//! `HELP_TOPIC_NAMES`.

use crate::cli::args::OutputFormat;
use crate::render::render_error;
use fes2_model::{ErrorCode, FesError};
use serde_json::json;
use std::ffi::OsString;

/// Canonical topic slugs supported by `fes help <topic>` and `fes guide <topic>`.
pub const HELP_TOPIC_NAMES: &[&str] = &[
    "schema",
    "query-syntax",
    "json-shapes",
    "epistemics",
    "queues",
    "libraries-and-trust",
];

const GUIDE_TOPICS_INDEX: &str = "\
FeS2 Built-In Topic Guides
==========================

Run `fes help <topic>` or `fes guide <topic>` to read a reference page:

  schema                kb.yaml v2 fields, protocols, relations, orient_profiles, state_machine
  query-syntax          --where predicates, operators, --sort, --group-by, --has-meta, --mode
  json-shapes           --json top-level and item field names across query, timeline, queue, orient, neighbors
  epistemics            verify, sweep, challenge, resolve, source tiers (1A/1B/2/3), staleness
  queues                board, ready, pull-next, claim, heartbeat, submit, review, park, absorb, release
  libraries-and-trust   .fes2-library.toml, read_only mounts, $PROVISO_ARCHIVE, fes library trust

Tip: Run `fes <command> --help` for copy-pasteable EXAMPLES on any subcommand.";

const GUIDE_SCHEMA: &str = "\
TOPIC: schema — Declarative kb.yaml v2 Schema Reference
=======================================================

Every knowledge base is anchored by a `kb.yaml` (`version: 1` or `2`) at its root.
(For CLI flags on the `fes schema` subcommand itself — `-k`, `-t`, `--verbose` — run `fes schema --help`.)

1. TOP-LEVEL KEYS
  version: 2                      # Schema format version (1..=2; `fes init` writes `1`, Format-1 opens in place)
  name: my-kb                     # Safe identifier [a-z0-9_-]
  description: \"...\"              # Shown in `fes orient` and `fes schema`
  read_only: false                # Optional KB-level write lock
  ignore_globs: [\"**/README*.md\"]# Paths skipped by indexer and linter
  context: { \"/\": \"...\" }         # Directory guidance surfaced by `fes orient`
  relations: { ... }              # Typed graph edges + topologies
  types: { ... }                  # Declared entry types, fields, protocols, state machines
  orient_profiles: { ... }        # Budgeted role context bundles (`fes orient <profile> [<id>]`)
  archives: { ... }               # In-KB artifact archive roots (put external roots in .fes2-library.toml)

2. FIELD TYPES (universal base fields: required id, title, type; optional summary, tags, aliases)
  text, select (options: [...]), number, boolean, date, timestamp, sequence, ref, ref_list, list, object, any
  Common attributes: required, default (top-level fields), options, target_types, inverse, items, properties.
  Cross-KB refs:     Qualify `target_types` from another KB as `<kb>:<type>` (e.g. `target_types: [\"lore:faction\"]`).
  Nested schemas:
    object.properties: Closed sub-schema when non-empty (omit/empty for open object).
    list.items:        Typed list items (`{ type, options, target_types, properties, items }`), incl. list-of-object.
    Nested refs:       `ref`/`ref_list` inside `object.properties` or `list.items` index into `idx_edge` under dotted
                       paths (e.g. `owner_ref.lead`, `verdicts.reviewer`) for `broken_link`, `relation_topology`, and `neighbors`.
  CLI authoring:       Pass nested values as JSON (`-f 'obj={\"k\":\"v\"}'`, `--set 'obj={\"k\":\"v\"}'`, `--append 'items={\"k\":\"v\"}'`).
                       Nested defaults/coercion stay explicit; dotted `-f obj.prop=val` shorthands are not used.

3. PROTOCOLS (attached to a type via YAML mapping `protocols: { ... }`)
  temporal      Indexes date/range intervals (`temporal.overlaps=2025`, `fes timeline`).
                - Use `point: <field>` for single dates or snapshots (matches only that date).
                - Use `start: <field>` (with optional `end: <field>`) for intervals; binding only `start:`
                  with no `end:` is open-ended (e.g. a 2026 start date overlaps 2051).
  locatable     Indexes coordinates/places (`locatable.within=35.6,139.7,50km`) with SQLite R-Tree
  quantifiable  Indexes numeric quantities + units (`quantifiable.value>=1000`, aggregations)
  identifiable  Indexes external identifiers/aliases for FTS5 lookup
  claimable     Binds WAL queue leases and `fes queue ready` / `pull-next` dispatch

4. RELATIONS & TOPOLOGIES
  relations:
    subtask_of: { inverse: subtasks, topology: tree, parent: dst }
    depends_on: { inverse: depended_on_by, topology: dag, epistemic_role: depends_on }
    supports:   { inverse: supported_by, epistemic_role: supports }
    related_to: { inverse: related_to, topology: symmetric }
  Topologies: tree (requires parent: dst|src), dag, network (default), symmetric.

5. STATE MACHINES & OPEN-ENTRY DEDUPLICATION (for workflow / queue types)
  unique_while_open:
    path: ask.dedupe                # Top-level or dotted path; unique across non-settled entries (`duplicate_dedupe_key` lint)
    settled_states: [done, closed]  # Optional; defaults to `state_machine.settled`
  state_machine:
    field: status
    initial: proposed
    states: [proposed, accepted, in_progress, in_review, parked, done, cancelled]
    settled: [done, cancelled]
    transitions:
      - { from: accepted, to: in_progress }
    state_requirements:
      in_review:
        - { path: summary, non_empty: true, message: \"Summary required\" }
        - { path: schedule.due_date }
        - { path: verdicts, any_item_matches: { pass: fact_check, verdict: holds } }

6. ORIENT PROFILES
  orient_profiles:
    dev:
      description: \"Focused implementation brief\"
      budget_words: 3500
      sections:
        - { name: design, source: entry, id: design-overview, cap_words: 400 }
        - { name: deps, source: refs, follow: [tracks, depends_on], max: 5, cap_words: 400 }
  Run `fes schema` to inspect your active KB schema or `fes orient <profile> [<id>]` to render one (`<id>` is optional when every section is static).";

const GUIDE_QUERY_SYNTAX: &str = "\
TOPIC: query-syntax — Search, Predicates, Sorting, and Facets
=============================================================

USAGE:
  fes query [TEXT] [OPTIONS]

1. SEARCH MODES (`--mode`)
  lexical   BM25 FTS5 full-text search across title, summary, tags, body, aliases, identifiers (default)
  semantic  Dense passage vector similarity (`AllMiniLML6V2Q`; run `fes sync --embed` first)
  hybrid    Reciprocal Rank Fusion (RRF) combining lexical + semantic (add `--rerank` for cross-encoder)

2. PREDICATE FILTERS (`--where`, `-w`, repeatable = logical AND)
  Equality / inequality:  --where status=open          --where status!=done
  Numeric / date compare: --where rank<=5              --where score>0.8
  Set membership:         --where \"priority IN high,critical\"
                          Quote items containing commas (single/double quotes; escape with `\\`):
                          --where 'locatable.address IN \"washington, dc\",\"washington d.c\"'
  Protocol predicates:    --where \"quantifiable.value>=1000\" --where \"temporal.overlaps=2025\"
                          --where \"locatable.within=35.6,139.7,50km\"
  Graph predicates:       --where \"graph.descendants_of(subtask_of)=kb:epic-1\"

3. TYPE, TAG, META, AND EPISTEMIC FILTERS
  -t, --type <TYPE>        Filter by declared entry type (repeatable)
  --tag <TAG>              Filter by tag (repeatable)
  --has-meta[=<KIND>]      Filter to entries with `.kb/meta/` records (or `--meta-kind <KIND>`)
  --epistemic <STATE>      Filter by epistemic state (unverified, verified, stale, contested, compromised)
  -k, --kb <KB>            Scope query to a single KB in a multi-KB library

4. SORTING, GROUPING, FIELDS, AND OUTPUT FORMATS
  --sort <KEY>             Sort by score, date, mtime, updated, importance, title, id, or protocol column (`-` or `:desc` for descending)
  --group-by <FIELD>       Return facet bucket counts (e.g. --group-by status, --group-by type)
  --include-fields         Include all frontmatter `fields` on each JSON hit (omitted by default)
  --fields <A,B>           Include only named frontmatter `fields` on each JSON hit (comma-separated or repeatable)
  --limit <N>              Cap returned hits (default 25)
  --format text|json|jsonl|ids|yaml|markdown   (shorthands: -j/--json, --jsonl, --ids)

EXAMPLES:
  fes query \"lease\" --type adr --where status=accepted --sort -date
  fes query --where \"status IN proposed,accepted\" --group-by priority
  fes query --where \"temporal.overlaps=2051\" --type metric --include-fields --json
  fes query --type metric --fields start_date,value --json
  fes query --epistemic stale --ids | fes get -
  fes guide json-shapes    # Top-level and item field names in --json envelopes";

const GUIDE_JSON_SHAPES: &str = "\
TOPIC: json-shapes — JSON Envelope Field Names Across Read Commands
===================================================================

Read this before scripting with `jq` or Python: collection and item keys differ by command.
Keys marked `?` appear only when they have a value.

  COMMAND                          TOP-LEVEL COLLECTION    ITEM / ENTRY KEYS
  -------------------------------  ----------------------  ----------------------------------------------------
  fes query --json                 hits: [...]             entry_ref, kb, id, title, entry_type, path,
                                                           content_hash, epistemic_state, score?, snippet?,
                                                           summary?, fields? (only with `--include-fields`/`--fields`)
  fes timeline --json              hits: [...]             entry_ref, kb, id, title, entry_type, path,
                                                           content_hash, epistemic_state, summary?, fields?
                                                           (only `date` by default; all with `--include-fields`)
  fes queue ready --json           items: [...]            entry_ref, kb, id, title, entry_type,
  fes queue review-queue --json    items: [...]            disk_status, effective_status, priority?, rank?,
  fes queue oldest --json          items: [...]            blocked_by?, lease?, epistemic_state, content_hash
  fes queue retest-due --json      items: [...]
  fes queue asks --json            items: [...]            entry_ref, kb, id, title, entry_type, status,
                                                           ask: {...}, from_fallback, priority?, rank?,
                                                           parked_awaiting?, retest_after?, content_hash?
  fes queue board --json           lanes: {<lane>: [...]}  lane_order: [...], lane_totals: {<lane>: <n>},
                                                           active_leases: [...]
  fes orient <profile> [<id>]      focal_entry?: {...}     sections?: {<name>: [...]} (dict keyed by section
                                                           name, NOT an array), left_out?: [...]
  fes neighbors <id> --json        edges: [...]            Flat array; each edge has `direction` (\"outgoing\"
                                                           or \"incoming\"), relation, kb, id, title
  fes get <id> --json              (single object)         entry_ref, kb, id, title, entry_type, path,
  fes get <id1> <id2> --json       [...] (bare array)      content_hash, body_hash, frontmatter_hash, fields,
                                                           body (use `--include meta,claims` for opt-in keys)

COMMON GOTCHAS:
  - Type key is `entry_type` (never `type`) on query/timeline/queue/get objects.
  - Queue items carry `disk_status` and `effective_status`, not `status`; only `queue asks` uses `status`.
  - Query hits omit `fields` by default; timeline hits carry only the field named `date`, if any.
    Pass `--include-fields` for all fields, or `--fields a,b` for exactly those.
  - `orient` `sections` is a JSON object/dict keyed by section name, not a list.";

const GUIDE_EPISTEMICS: &str = "\
TOPIC: epistemics — Hash-Anchored Verification, Sweeps, and Staleness
=====================================================================

FeS2 stores epistemic records in append-only `.kb/meta/<encoded-id>.jsonl` ledgers,
keeping Markdown prose clean while anchoring every check to a cryptographic `value_hash`.

1. ANCHOR TARGETS (`--target`)
  entry             Whole-entry anchor (default)
  ^block-id         Trailing block anchor (inspect hash via `fes section <id> ^block-id`)
  #heading          Heading subtree anchor (inspect via `fes section <id> '#Summary'`)
  field:<name>      Single frontmatter field anchor

2. SOURCE TIERS (`--source-tier`)
  1A   Primary authoritative record (court filing, official registry, signed artifact, primary dataset)
  1B   Primary contemporaneous source (transcript, official letter, direct archived capture)
  2    Secondary corroborated reporting (reputable publication citing primary material)
  3    Unverified/tertiary lead or commentary (never satisfies `require_primary_tier: true`)

3. CORE EPISTEMIC COMMANDS
  fes meta verify <id> --target ^b1 --source \"filing-p12\" --source-tier 1A --note \"Confirmed figure\"
  fes meta sweep <id> --scope \"sec-edgar-2026\" --verdict negative --note \"No matching filing found\"
  fes meta sweep <id> --from-proviso capture.json --note \"Verified absence from Proviso\"
  fes meta challenge <id> --target ^b1 --source \"filing-p14\" --note \"Table 2 reports different total\"
  fes meta resolve <id> --challenge m-... --note \"Corrected figure and re-verified against Table 2\"
  fes meta list <id>                    # Inspect ledger records and current anchor status
  fes meta stale-diff <id>              # Show exact diff between anchored snapshot and current text

4. STALENESS & PROPAGATION
  Editing an anchored span invalidates its `value_hash`, flipping status to `stale` automatically.
  Open challenges mark an entry `contested`; `depends_on` dependents surface `compromised_premise`
  findings in `fes lint` and `fes neighbors`.";

const GUIDE_QUEUES: &str = "\
TOPIC: queues — Multi-Agent Pull-Kanban & WAL TTL Leases
========================================================

FeS2 coordinates concurrent workers using ephemeral SQLite WAL leases (in shared `leases.db`)
paired with declarative `kb.yaml` `state_machine` rules.

1. INSPECTING WORK
  fes queue board                       # Active lanes (projecting live leases as in_progress)
  fes queue ready [--leaf-only]         # Dispatchable unleased/unblocked items by priority & rank
  fes queue check-ready <id>            # Diagnose exact blockers, lease owner, and missing gates
  fes queue review-queue                # Items awaiting review
  fes queue oldest                      # Age-ordered ready items to prevent starvation
  fes queue retest-due [--undated]      # Parked items whose retest_after date has arrived
  fes queue asks [--for <actor>]        # Open structured asks and parked_awaiting items
  fes queue pulse [--since <15m|YYYY-MM-DD|iso>] # Recent queue and meta activity stream

  What blocks an item: every `blocked_by` target until it is settled, and each `depends_on` target
  that is itself a work item (a `claimable` type) until it is settled. `depends_on` a product, ADR
  or component never blocks. `fes lint` warns (`unclearable_blocker`) when a link can never clear.

2. CLAIMING & EXECUTING WORK
  fes queue pull-next --worker worker-a # Atomically claim the top-ranked ready item
  fes orient dev <id> --claim worker-a  # Atomically claim <id> and load budgeted dev context
  fes queue claim <id> --worker worker-a --ttl 1800 [--durable]
  fes queue heartbeat <id> --worker worker-a --ttl 1800
  fes queue release <id> --worker worker-a

  Ephemeral vs. `--durable`:
  - Default WAL leases expire automatically after `--ttl` seconds (no stale Git diffs on crash).
  - `--durable` also patches frontmatter (`status`/`assignee`) and appends a meta claim record.

  While a writable KB cannot be read, name the KB in every write (`--kb <kb>` or `<kb>:<id>`).
  Only the lease holder's own `heartbeat` and `release` (without `--force`) still accept a bare <id>,
  and only if it has no lease on the same id in the unreadable KB.

3. SUBMITTING, REVIEWING, PARKING, AND ABSORBING
  fes queue submit <id> --worker worker-a --note \"PR ready; tests green\"
  fes queue review <id> --approve --reviewer rev-a --reason \"...\"
  fes queue review <id> --request-changes --reviewer rev-a --reason \"...\"
  fes queue park <id> --awaiting <who/what> --retest-after 2026-06-15
  fes queue unpark <id> [--dry-run] [--expect-hash blake3:...]
  fes queue absorb <id> --note \"Absorbed into sibling item\"
  fes queue transition <id> <to_status> [--reason \"...\"]  # (or --to <state>)";

const GUIDE_LIBRARIES_AND_TRUST: &str = "\
TOPIC: libraries-and-trust — Multi-KB Libraries, Config, and Containment
========================================================================

1. WORKSPACE LIBRARY FILE (`.fes2-library.toml`)
  Place `.fes2-library.toml` at a workspace root to combine multiple KBs and archive roots:

    library = \"workspace\"

    [kbs]
    notes = \"notes\"
    archive = { path = \"../shared-archive\", read_only = true }

    [archives]
    proviso = { path = \"$PROVISO_ARCHIVE\", kind = \"proviso_manifest\", read_only = true }

2. CONTAINMENT & TRUST BOUNDARIES (`LibraryTrustViolation`)
  By default, a `.fes2-library.toml` may only reference KBs and archives inside its own directory tree.
  If a library references paths outside its root (e.g. `../shared-archive` or `$PROVISO_ARCHIVE`),
  FeS2 fails closed until you explicitly trust that manifest:

    fes library trust /path/to/.fes2-library.toml

  This appends the canonical path to `trusted_library_files` in your active user config.
  For CI/automation you can also set `FES2_TRUSTED_LIBRARY_FILES=/path/a:/path/b`.

3. USER CONFIG PRECEDENCE & OPERATOR REGISTRY
  FeS2 resolves user config in strict order:
    1. `$FES2_CONFIG`
    2. `$XDG_CONFIG_HOME/fes2/config.toml`
    3. `~/.config/fes2/config.toml`

  Select a named library from config via `FES2_LIBRARY=<name>` or `default_library = \"<name>\"`.
  Manage registered KBs atomically:
    fes kb list
    fes kb add <name> <path> [--library <lib>]
    fes kb discover <root> [--library <lib>]
    fes kb import-v1 <legacy-config.yaml> [--dry-run]
    fes kb remove <name> [--library <lib>]";

/// Looks up a built-in topic guide by slug (or `"topics"` for the index).
pub fn lookup_help_topic(topic: &str) -> Option<&'static str> {
    match topic.trim().to_ascii_lowercase().as_str() {
        "topics" => Some(GUIDE_TOPICS_INDEX),
        "schema" => Some(GUIDE_SCHEMA),
        "query-syntax" => Some(GUIDE_QUERY_SYNTAX),
        "json-shapes" => Some(GUIDE_JSON_SHAPES),
        "epistemics" => Some(GUIDE_EPISTEMICS),
        "queues" => Some(GUIDE_QUEUES),
        "libraries-and-trust" => Some(GUIDE_LIBRARIES_AND_TRUST),
        _ => None,
    }
}

/// Intercepts `fes [global-opts] help <topic>` when `<topic>` matches a built-in topic guide
/// or `"topics"`, leaving `fes help` and `fes help <subcommand>` to Clap natively.
pub(crate) fn try_intercept_help_topic(args: &[OsString]) -> Option<&'static str> {
    let mut idx = 1usize;
    while idx < args.len() {
        let tok = args[idx].to_str()?;
        if matches!(tok, "-C" | "--cwd" | "--format") {
            idx += 2;
            continue;
        }
        if tok.starts_with("--cwd=")
            || tok.starts_with("--format=")
            || matches!(tok, "-j" | "--json" | "--jsonl" | "--ids")
        {
            idx += 1;
            continue;
        }
        if tok == "help" {
            if idx + 2 == args.len() {
                return args[idx + 1].to_str().and_then(lookup_help_topic);
            }
            return None;
        }
        return None;
    }
    None
}

/// Executes `fes guide [topic]`. Prints readable guide prose by default (even when piped),
/// or structured JSON/YAML when explicitly requested via `--json`/`--format json|yaml`.
pub(crate) fn run_guide_command(topic: Option<&str>, explicit_format: Option<OutputFormat>) -> i32 {
    let key = topic.map(str::trim).filter(|s| !s.is_empty());
    let (resolved_name, content) = match key {
        None => ("topics", GUIDE_TOPICS_INDEX),
        Some(name) => match lookup_help_topic(name) {
            Some(text) => (name, text),
            None => {
                let err = FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown help topic '{name}'"),
                )
                .with_did_you_mean(HELP_TOPIC_NAMES.iter().map(|s| (*s).to_owned()).collect())
                .with_suggestion(format!(
                    "Run `fes help topics` or `fes guide <topic>` with one of: {}.",
                    HELP_TOPIC_NAMES.join(", ")
                ));
                let err_fmt = explicit_format.unwrap_or(OutputFormat::Text);
                eprintln!("{}", render_error(&err, err_fmt));
                return err.code.exit_category().exit_code();
            }
        },
    };
    let output = match explicit_format {
        Some(OutputFormat::Json) => serde_json::to_string_pretty(&json!({
            "topic": resolved_name,
            "available_topics": HELP_TOPIC_NAMES,
            "content": content,
        }))
        .unwrap_or_else(|_| "{}".to_owned()),
        Some(OutputFormat::Jsonl) => serde_json::to_string(&json!({
            "topic": resolved_name,
            "available_topics": HELP_TOPIC_NAMES,
            "content": content,
        }))
        .unwrap_or_else(|_| "{}".to_owned()),
        Some(OutputFormat::Yaml) => fes2_model::yaml::to_string(&json!({
            "topic": resolved_name,
            "available_topics": HELP_TOPIC_NAMES,
            "content": content,
        }))
        .unwrap_or_else(|_| "---\n".to_owned()),
        Some(OutputFormat::Ids) => HELP_TOPIC_NAMES.join("\n"),
        Some(OutputFormat::Text | OutputFormat::Markdown | OutputFormat::Agent) | None => {
            content.to_owned()
        }
    };
    let _ = crate::write_stdout_line(&output);
    0
}
