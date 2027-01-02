`fes meta inline` restores values that `fes migrate` or Pyrite moved out of a list item or mapping holding a plain timestamp with an offset (`at: 2026-01-01T10:00:00+02:00`). Before, it called their records stale and left the values in the ledger.
`--with-meta-fields` and `fes claims` show these values too, as `kb_meta` already did, and call them stale once the time changes.
`fes migrate` and `fes meta inline` keep the other records of such a list item or mapping in force when they write it again.
`fes claims` takes a value that `fes meta inline` wrote back from the file, and no longer also from the record it came from.
