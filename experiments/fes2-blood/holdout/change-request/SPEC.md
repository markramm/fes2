# Change request: rename a frontmatter key

Given to each of the three programs only after the Blood build is scored. No program has this feature today, so
the cases in `cases/` were written from these rules and have not been passed by anything yet.

`patch ID --rename-field OLD=NEW`, repeatable, together with any other edit.

- **N1** The key's text changes and nothing else: the value, its comments, its lines and its place stay byte for byte.
- **N2** If `OLD` is not there, nothing changes.
- **N3** If `NEW` is already there: `VALIDATION_FAILED`.
- **N4** `id`, `title` and `type` cannot be `OLD` or `NEW`: `VALIDATION_FAILED`.
- **N5** `NEW` must be declared for the type and the value must fit it: `VALIDATION_FAILED`, with `NEW` in `violations`. The
  value is not converted, because that would change its bytes.
- **N6** Renames come before `--set` in the order of **P1**.
- **N7** Guards and `--dry-run` work as for any frontmatter edit.

For Pyrite the same rules apply to `pyrite update --rename-field`, with its own error shape.
