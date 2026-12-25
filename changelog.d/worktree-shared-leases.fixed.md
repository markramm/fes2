Git worktrees of one repository now share local leases, so two worktrees cannot both claim the same item. This includes KBs with `write_through: true`.
