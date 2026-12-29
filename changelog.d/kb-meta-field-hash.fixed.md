`kb_meta` now agrees with `fes meta list` on a check of a dotted target (`--target field:provenance.model`) and of a value with a timestamp that has an offset. Before, it called such a check stale right after `fes meta verify` wrote it.
`kb_meta` also shows values that `fes migrate` or Pyrite moved out of a list item or mapping holding such a timestamp.
