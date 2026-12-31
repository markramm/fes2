# How FeS2 Edits Your Files

FeS2 (`fes2` / `fes`) treats your plain Markdown `.md` files in Git as the single canonical source of truth. Rather than deserializing an entry into a struct and re-emitting the whole file, every write flows through `fes2-patch` under a per-KB advisory lock (`flock`) with `blake3` Compare-And-Swap (CAS) guards (`ADR-0001`).

This guide explains FeS2's byte-preservation guarantees and demonstrates them with executable CLI walkthroughs.

---

## 1. Byte-Preserving Frontmatter Patching

When `fes patch` updates a frontmatter key:

- Unrelated YAML keys keep their original ordering, indentation, quoting, and inline comments.
- The key you set keeps the comment on its own line (`refs: # why`), whether the old and new values are scalars, lists or mappings. Comments inside a list or mapping go with the value you replace.
- `id` stays as it is: records in `.kb/meta/` and links use it. A new `id` is refused with `VALIDATION_FAILED`, except to give one of several files that share an id an unused one (name the file by its path).
- Original line endings (`LF` or `CRLF`) and UTF-8 BOMs are preserved.
- YAML 1.1/1.2 hazard scalars (`yes`, `no`, `on`, `off`, `null`, leading-zero numeric codes such as `0123`, or float-like strings such as `1.0`) are safely quoted when emitted as strings.

Initialize a temporary knowledge base and author a hand-written entry with comments, YAML 1.1 scalars, and body sections:

<!-- doc-test: expect-exit=0 output-keys=content_hash,frontmatter_hash,body_hash -->
````bash
fes init ./edit-demo --template notes
cd edit-demo

cat > hand-authored.md <<'EOF'
---
# Keep this header comment intact
id: hand-authored
title: "Release Checklist"
type: note
summary: "0123" # inline comment survives
tags:
  - release
---

## Summary

Initial verified summary. ^sum1

## Notes

Contains a fenced divider below:

```text
---
```
EOF

fes get hand-authored --json
````

Now preview a surgical frontmatter edit with `--dry-run`, apply it using whole-file `--expect-hash`, and verify the original comments and untouched body survive verbatim:

<!-- doc-test: cwd=edit-demo expect-exit=0 expect-text="Keep this header comment intact" expect-text="inline comment survives" output-keys=changed,changed_layers,content_hash -->
```bash
HASH=$(fes get hand-authored --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["content_hash"])')

fes patch hand-authored \
  --expect-hash "$HASH" \
  --set title="Release Checklist v2" \
  --append tags=audited \
  --dry-run --json > /dev/null

OUT=$(fes patch hand-authored \
  --expect-hash "$HASH" \
  --set title="Release Checklist v2" \
  --append tags=audited \
  --json)

cat hand-authored.md
printf '%s\n' "$OUT"
```

---

## 2. Whole-File and Disjoint-Layer CAS Guards

Passing a stale `--expect-hash` refuses the write with `CONFLICT` (exit `1`) before touching disk:

<!-- doc-test: cwd=edit-demo expect-exit=1 expect-text="CONFLICT" -->
```bash
fes patch hand-authored \
  --expect-hash "blake3:0000000000000000000000000000000000000000000000000000000000000000" \
  --set title="Stale Overwrite" \
  --json
```

When one worker edits frontmatter and another edits body prose concurrently, use disjoint layer hashes (`--expect-frontmatter-hash` and `--expect-body-hash`) so non-overlapping edits succeed without false conflicts:

<!-- doc-test: cwd=edit-demo expect-exit=0 output-keys=changed,changed_layers,body_hash -->
```bash
BODY_HASH=$(fes get hand-authored --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["body_hash"])')

# Frontmatter edit changes content_hash and frontmatter_hash, not body_hash
fes patch hand-authored --append tags=reviewed --json > /dev/null

# Body edit guarded by the pre-frontmatter body_hash still succeeds cleanly
fes patch hand-authored \
  --expect-body-hash "$BODY_HASH" \
  --replace-block sum1 \
  --content "Updated summary paragraph." \
  --json
```

---

## 3. Epistemic Metadata Lives Outside `.md` Files

Verifications, negative sweeps, challenges, and work logs append to `.kb/meta/<encoded-id>.jsonl` rather than mutating your `.md` entry bytes. The entry's `content_hash` stays completely unchanged after `fes meta verify`:

<!-- doc-test: cwd=edit-demo expect-exit=0 expect-text="HASH_UNCHANGED=yes" output-keys=epistemic,records -->
```bash
BEFORE=$(fes get hand-authored --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["content_hash"])')

META_OUT=$(fes meta verify hand-authored \
  --target ^sum1 \
  --source-tier 1A \
  --source "release-audit-2026-12" \
  --note "Confirmed updated summary paragraph" \
  --json)

AFTER=$(fes get hand-authored --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["content_hash"])')
test "$BEFORE" = "$AFTER" && echo "HASH_UNCHANGED=yes"
printf '%s\n' "$META_OUT"
```

Finally, confirm the knowledge base passes `fes lint` cleanly:

<!-- doc-test: cwd=edit-demo expect-exit=0 output-keys=checked_entries,error_count,warning_count -->
```bash
fes lint --summary --json
```

---

## 4. Moving Entries and Rewriting Links

When you move an entry with `fes move <id> <new-path>`, FeS2 rewrites the body links below, by byte span. Everything else in each file stays byte-for-byte the same, including frontmatter, code spans, code blocks, and HTML comments that start a line.

- **Wikilinks:** `[[old]]`, `[[kb:old]]`, `[[old#heading]]`, `[[old^block]]`, and `[[old|alias]]` keep their `#heading`, `^block`, and `|alias`. A link is rewritten only if it resolved to the moved entry before the move. Qualified `[[kb:old]]` links in writable sibling KBs are rewritten too, and reported in `warnings` when the sibling KB is read-only.
- **Relative Markdown links:** `[text](../old.md)` and `[text](../old.md#anchor)` are recomputed for each linking file's folder.
- **The moved entry's own links:** when its folder changes, its relative links to other entries, images (`![pic](../img/a.png)`), files and folders are recomputed. A link to an image, file or folder inside the KB is recomputed only if the target exists; a link out of the KB is recomputed without looking at the target.
- **Dry-run & CAS safety:** Pass `--dry-run` to preview every file and link that would change without touching disk. Every rewritten file is verified with a per-file `blake3` CAS check, written atomically, and recorded in `fes changes` under the mover's actor.

`fes move` does not fix these. It lists them in `warnings`, also under `--dry-run`:

- **Frontmatter references** that no longer resolve: `ref` and `ref_list` fields, `links[].target`, and the ends of a connecting entry. An entry without `id:` takes its id from its path, so moving it changes its id. Add `id:` before the move to keep the id.
- **The meta ledger**, `.kb/meta/<encoded-id>.jsonl`, which stays under the old id when the id changes.
- **Embedded assets** (`![[pic.png]]`) found in the folder the entry leaves.
- **Files that link to the entry but are not indexed as entries**: a `README.md`, a file that is not UTF-8, or one with broken frontmatter.

Reference definitions (`[x]: old.md`) and HTML links (`<a href="old.md">`, `<img src="a.png">`) are neither rewritten nor reported. Nor are links from other entries with a `?query` after the Markdown file name (`[x](./old.md?y#z)`).
