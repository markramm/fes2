A damaged index database is moved aside and rebuilt from the files by the command that runs into the damage, with a warning on stderr that names the moved file and what a sync cannot rebuild (the change log and embeddings). Before, every command failed with `INDEX_ERROR: file is not a database`.
`fes serve` and `fes mcp` sessions follow the new database when another process rebuilt it.
`fes sync --help` no longer says that `fes cache gc` rebuilds the index.
