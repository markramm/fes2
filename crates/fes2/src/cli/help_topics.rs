//! The example blocks shown at the end of each command's `--help`.

pub(crate) const ROOT_AFTER_LONG_HELP: &str = "\
EXAMPLES:
  fes demo                                        # Seed a scratch KB and print a 30-second walkthrough
  fes init ./my-kb --template research
  fes orient                                      # KB schema overview (text on TTY, JSON when piped)
  fes schema                                      # Inspect declared types, fields, relations, states
  fes queue ready                                 # Dispatchable unleased/unblocked work items
  fes orient dev task-1 --claim worker-a          # Atomically acquire WAL lease + load budgeted context
  fes create -t claim --title \"Rate held\" --body-file note.md
  fes query \"rate\" --where status=open --group-by type
  fes patch claim-1 --expect-hash blake3:... --replace-section Summary --content-file - < summary.md
  fes meta verify claim-1 --target ^b1 --source \"filing-p12\" --note \"Confirmed figure\"
  fes meta resolve claim-1 --challenge m-123-0 --note \"Updated source resolves discrepancy\"
  fes commit claim-1 -m \"Verify primary rate figure\"
  fes version --format json                       # Inspect binary, API, kb.yaml, and index versions
  fes completions zsh                             # Generate shell completion script (bash, zsh, fish)

TOPIC GUIDES (run `fes help <topic>` or `fes guide <topic>`):
  schema                kb.yaml v2 fields, protocols, relations, orient_profiles, state_machine
  query-syntax          --where predicates, operators, --sort, --group-by, --has-meta, --mode
  json-shapes           --json top-level and item field names across query, timeline, queue, orient, neighbors
  epistemics            verify, sweep, challenge, resolve, source tiers (1A/1B/2/3), staleness
  queues                board, ready, pull-next, claim, heartbeat, submit, review, park, absorb, release
  libraries-and-trust   .fes2-library.toml, read_only mounts, $PROVISO_ARCHIVE, fes library trust

MULTI-KB LIBRARY (.fes2-library.toml in workspace root):
  library = \"my-workspace\"
  [kbs]
  notes = \"notes\"            # or { path = \"kb/notes\", read_only = true }";

pub(crate) const EXAMPLES_BATCH: &str = "\
EXAMPLES (NDJSON argv in -> NDJSON envelope out):
  printf '[\"health\"]\\n[\"query\",\"rate\",\"--limit\",\"5\"]\\n' | fes batch
  # -> {\"ok\":true,\"step\":0,\"result\":{...}}
  # -> {\"ok\":false,\"step\":1,\"error\":{\"code\":\"INVALID_ARGUMENT\",...}}";

pub(crate) const EXAMPLES_INIT: &str = "\
EXAMPLES:
  fes init ./my-notes --template notes
  fes init ./investigation --name research-kb --template research
  fes init ./eng-kb --template software
  fes init ./desk --template editorial
  fes help schema                                 # Learn kb.yaml fields, protocols, and orient_profiles";

pub(crate) const EXAMPLES_SCHEMA: &str = "\
EXAMPLES:
  fes schema                                      # Compact summary of types, fields, state machines, and relations
  fes schema --verbose                            # Expand full select[...] options and nested Object{...} properties
  fes schema -t pitch                             # Detailed schema for one declared type (including state_requirements & unique_while_open)
  fes help schema                                 # Built-in kb.yaml v2 reference (object.properties, list.items, state_requirements)";

pub(crate) const EXAMPLES_CREATE: &str = "\
EXAMPLES:
  fes create -t note --title \"Initial summary\" --tag draft --body \"First observations.\"
  fes create -t claim --id claim-01 --title \"Q4 revenue\" -f status=open -f amount=\"4200 USD\" --body-file claim.md
  fes create -t pitch --title \"Story\" -f 'schedule={\"due_date\":\"2026-12-20\"}' -f 'verdicts=[{\"pass\":\"fact_check\",\"verdict\":\"holds\"}]'
  fes create -k research -t person --title \"Alex Rivera\" -f role=director --body-file - < bio.md
  fes create -t task --title \"Audit cache\" --dry-run";

pub(crate) const EXAMPLES_PATCH: &str = "\
EXAMPLES:
  fes patch claim-01 --set status=verified --reason \"Primary filing confirmed\"
  fes patch pitch-01 --set 'schedule={\"due_date\":\"2026-12-22\"}' --append 'verdicts={\"pass\":\"copy_edit\",\"verdict\":\"holds\"}'
  fes patch claim-01 --expect-hash blake3:... --replace-section Summary --content-file - < summary.md
  fes patch claim-01 --replace-block ^b1 --content \"Updated paragraph text.\" --dry-run";

pub(crate) const EXAMPLES_QUERY: &str = "\
EXAMPLES:
  fes query \"budget\" --type claim --where status=open
  fes query --where \"priority IN high,critical\" --where \"rank<=5\" --sort -date
  fes query --type metric --include-fields --json # JSON returns top-level `hits` (item key: `entry_type`)
  fes query --type adr --group-by status --limit 50
  fes query \"supply chain\" --mode hybrid --rerank
  fes query --epistemic stale --format ids | fes get -
  fes help query-syntax                           # Full predicate, protocol, and sort syntax
  fes guide json-shapes                           # Exact --json envelope keys across read commands";

pub(crate) const EXAMPLES_TIMELINE: &str = "\
EXAMPLES:
  fes timeline 2045-01-01..2065-12-31             # Positional START..END range
  fes timeline --since 2045-01-01 --until 2065-12-31
  fes timeline 2026 --type event --include-fields --json
  fes timeline 7d --fields start_date,status --json
  fes guide json-shapes                           # JSON returns top-level `hits` (item key: `entry_type`)";

pub(crate) const EXAMPLES_ORIENT: &str = "\
EXAMPLES:
  fes orient                                      # Overview of all KBs, types, relations, orient_profiles
  fes orient -k research                          # Overview scoped to one KB
  fes orient task-42                              # Default focal brief for an entry
  fes orient dev task-42 --claim worker-a         # Atomically claim WAL lease + load budgeted dev profile
  fes orient reviewer task-42 --cold-copy         # Blind-review prose body without frontmatter/meta_tail
  fes orient -k archive --from-index              # Read summary from SQLite index when source is unreadable";

pub(crate) const EXAMPLES_QUEUE: &str = "\
EXAMPLES:
  fes queue board                                 # Active lanes and WAL leases
  fes queue ready --leaf-only --where priority=high
  fes queue pull-next --worker worker-a           # Atomically claim the top-ranked ready item
  fes queue claim task-42 --worker worker-a --ttl 1800
  fes queue heartbeat task-42 --worker worker-a
  fes queue submit task-42 --worker worker-a --note \"Implemented and tested\"
  fes queue review task-42 --approve --reviewer reviewer-a
  fes queue park task-42 --awaiting external-review --retest-after 2026-06-01
  fes queue unpark task-42                        # Clear parked_awaiting and retest_after
  fes queue release task-42 --worker worker-a
  fes help queues                                 # Full queue lifecycle & lease semantics
  fes guide json-shapes                           # Queue JSON returns top-level `items` (`disk_status`/`effective_status`)";

pub(crate) const EXAMPLES_KB: &str = "\
EXAMPLES:
  fes kb list                                     # Show registered libraries and KBs in active config
  fes kb add research ./kbs/research --library workspace
  fes kb discover ./workspace --library workspace # Recursively register every kb.yaml under a directory
  fes kb remove research --library workspace
  fes kb import-v1 ./legacy/config.yaml --dry-run # Preview v1 registry import before writing config
  fes help libraries-and-trust                    # Config precedence ($FES2_CONFIG / XDG / ~/.config/fes2)";

pub(crate) const EXAMPLES_LIBRARY: &str = "\
EXAMPLES:
  fes library list                                # List configured libraries and trusted .fes2-library.toml files
  fes library which                               # Show active library source, precedence, and shadowed configs
  fes library diff                                # Compare active library against highest-priority shadowed config
  fes library diff --other ./config.toml          # Compare active library against an explicit competing config
  fes library trust                               # Trust nearest ancestor .fes2-library.toml from cwd
  fes library trust ./workspace/.fes2-library.toml
  fes library untrust ./workspace/.fes2-library.toml
  fes help libraries-and-trust                    # Containment rules, read_only mounts, and $PROVISO_ARCHIVE";

pub(crate) const EXAMPLES_MIGRATE: &str = "\
EXAMPLES:
  fes migrate ./my-kb --out ./extracted-kb --dry-run # Preview declared meta_fields extraction
  fes migrate ./my-kb --in-place                     # Extract declared meta_fields on a clean git checkout
  fes migrate ./my-kb --inline --dry-run             # Preview inverse inlining of .kb/meta/ back into frontmatter

NOTE: One-off legacy v1 utilities (pin-ids, qualify-cross-kb-links, propose-meta-fields) live in
`scripts/fes2-legacy-tools.py` in the FeS2 source repository (not bundled with installed binaries;
see `docs/shadow-trial.md`). FeS2 opens Format-1 and schema-less KBs in place with zero migration.";

pub(crate) const EXAMPLES_MCP_SETUP: &str = "\
EXAMPLES:
  fes mcp-setup                                   # Print .mcp.json snippet for this workspace
  fes mcp-setup --project                         # Write or merge .mcp.json into current project root
  fes mcp-setup --no-cwd --command fes2           # Resolve KB via user config or client working directory";

pub(crate) const EXAMPLES_GUIDE: &str = "\
EXAMPLES:
  fes guide                                       # List all built-in topic guides
  fes guide schema
  fes guide query-syntax
  fes guide json-shapes
  fes guide epistemics
  fes guide queues
  fes guide libraries-and-trust";

pub(crate) const EXAMPLES_COMPLETIONS: &str = "\
EXAMPLES:
  fes completions bash > ~/.local/share/bash-completion/completions/fes2
  fes completions zsh > ~/.zsh/completions/_fes2
  fes completions fish > ~/.config/fish/completions/fes2.fish";
