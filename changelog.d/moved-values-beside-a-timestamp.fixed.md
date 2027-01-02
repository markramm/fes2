`fes meta inline` restores values that `fes migrate` or Pyrite moved out of a list item or mapping holding a plain timestamp with an offset (`at: 2026-01-01T10:00:00+02:00`). Before, it called their records stale and left the values in the ledger.
`--with-meta-fields` and `fes claims` show these values too, as `kb_meta` already did, and call them stale once the time changes.
`fes meta inline` leaves a plain timestamp with an offset plain. Before, it put it in quotes, which made checks of that list or mapping stale.
`fes migrate` keeps Pyrite's records of a mapping with such a timestamp in force when it moves another sub-key out.
`fes claims` takes a value that `fes meta inline` wrote back from the file, and no longer also from the record it came from.
