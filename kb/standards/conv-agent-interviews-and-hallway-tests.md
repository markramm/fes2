---
id: conv-agent-interviews-and-hallway-tests
title: "Agent user interviews, zero-coaching hallway tests, and subject-redacted friction logs"
type: convention
category: agent_ux
governs:
  - adr-0003
  - adr-0005
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tags:
  - agent-ux
  - hallway-testing
  - privacy
---

# Agent user interviews, zero-coaching hallway tests, and subject-redacted friction logs

Applies `[[adr-0005]]` whenever adding or changing a CLI flag, MCP tool, JSON response shape, or `orient` profile:

1. **Model the persona, not the table.** State which persona (`worker`, `conductor`, `reviewer`, `interactive assistant`, `IDE human`, or `operator UI`) the surface serves and verify it minimizes turns and prevents silent misinterpretation.
2. **Interview before freezing.** Test candidate `--help` / `tools/list` schemas on unprimed worker and frontier models to spot mismatches against pretrained expectations before committing to names.
3. **Zero-coaching hallway gate per milestone.** Run an unprimed subagent through a real end-to-end task and commit its friction report to `fes2/feedback/YYYY-MM-DD-<slug>.md` (one file per entry).
4. **Never leak investigative subjects.** Replace real people, companies, and locations under investigation with stable placeholders (`<person-a>`, `<vendor-b>`, `<county-c>`) in feedback files, docstrings, and test fixtures while keeping flags, schema structures, and error codes exact.
