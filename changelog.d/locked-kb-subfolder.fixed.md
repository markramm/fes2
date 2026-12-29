A locked `kb/` subfolder is reported as an unreadable KB. Before, `fes -C proj` used the default library instead, so `lint` could pass on it and `create` could write to it.
The MCP `kb_lint` text names every KB that could not be read, and the result is an error when none could be.
