A file with no `id:` is now identified by its path as written: `Notes/My_Note.md` is `Notes/My_Note`, not `notes/my_note` (ADR-0055 §4.4). Existing caches re-index on the next sync. To keep an old id, add it to the file as `id:` first.
`README.md` is no longer read as an entry in any folder, not only at the KB root, and `create` and `move` refuse to write one.
`get` and `query` no longer list an inferred title under `fields`; the top-level `title` still has it.
`fes2-legacy-tools.py pin-ids --id-strategy path` pins the same id that `fes` reads.
