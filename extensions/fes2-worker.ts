import { existsSync } from "node:fs";
import { basename, join, relative, resolve } from "node:path";
import { type ExtensionAPI, type ExtensionContext, isToolCallEventType, type Theme } from "@earendil-works/pi-coding-agent";
import { matchesKey, truncateToWidth } from "@earendil-works/pi-tui";

interface ActiveLease {
  id: string;
  worker: string;
  profile: string;
  kb?: string;
}

interface ReadyTicket {
  id: string;
  title: string;
  priority?: string;
  epistemic_state?: string;
}

type BoardAction = { type: "claim"; id: string } | { type: "release" };

class FesBoardComponent {
  private items: ReadyTicket[];
  private activeLease: ActiveLease | null;
  private libraryName: string;
  private staleCount: number;
  private theme: Theme;
  private onDone: (action: BoardAction | null) => void;
  private requestRender: () => void;
  private selected = 0;

  constructor(
    opts: {
      items: ReadyTicket[];
      activeLease: ActiveLease | null;
      libraryName: string;
      staleCount: number;
    },
    theme: Theme,
    requestRender: () => void,
    onDone: (action: BoardAction | null) => void
  ) {
    this.items = opts.items;
    this.activeLease = opts.activeLease;
    this.libraryName = opts.libraryName;
    this.staleCount = opts.staleCount;
    this.theme = theme;
    this.requestRender = requestRender;
    this.onDone = onDone;
  }

  handleInput(data: string): void {
    if (matchesKey(data, "escape") || matchesKey(data, "ctrl+c") || data === "q") {
      this.onDone(null);
      return;
    }

    if (matchesKey(data, "up") || data === "k") {
      if (this.items.length > 0) {
        this.selected = (this.selected - 1 + this.items.length) % this.items.length;
        this.requestRender();
      }
      return;
    }

    if (matchesKey(data, "down") || data === "j") {
      if (this.items.length > 0) {
        this.selected = (this.selected + 1) % this.items.length;
        this.requestRender();
      }
      return;
    }

    if (matchesKey(data, "enter") && this.items.length > 0) {
      this.onDone({ type: "claim", id: this.items[this.selected].id });
      return;
    }

    if (data === "r" && this.activeLease) {
      this.onDone({ type: "release" });
    }
  }

  render(width: number): string[] {
    const th = this.theme;
    const lines: string[] = [];

    lines.push("");
    const title = th.fg("accent", ` FeS2 Board (${this.libraryName}) `);
    const rule =
      th.fg("borderMuted", "─".repeat(3)) +
      title +
      th.fg("borderMuted", "─".repeat(Math.max(0, width - this.libraryName.length - 18)));
    lines.push(truncateToWidth(rule, width));

    const summaryParts = [
      `${this.items.length} ready`,
      this.staleCount > 0 ? th.fg("warning", `${this.staleCount} stale`) : "0 stale",
    ];
    lines.push(truncateToWidth(`  ${th.fg("muted", summaryParts.join(" · "))}`, width));
    lines.push("");

    if (this.activeLease) {
      lines.push(
        truncateToWidth(
          `  ${th.fg("success", "● ACTIVE LEASE:")} ${th.fg("accent", this.activeLease.id)} ${th.fg("muted", `(${this.activeLease.worker})`)}`,
          width
        )
      );
      lines.push("");
    }

    if (this.items.length === 0) {
      lines.push(truncateToWidth(`  ${th.fg("dim", "No ready tickets in queue.")}`, width));
    } else {
      const maxVisible = 12;
      const start = Math.max(0, Math.min(this.selected - Math.floor(maxVisible / 2), this.items.length - maxVisible));
      const slice = this.items.slice(start, start + maxVisible);

      for (let i = 0; i < slice.length; i++) {
        const item = slice[i];
        const idx = start + i;
        const isSel = idx === this.selected;
        const cursor = isSel ? th.fg("accent", "▸ ") : "  ";
        const prio = item.priority ? th.fg(item.priority === "high" ? "warning" : "muted", `[${item.priority}] `) : "";
        const idText = isSel ? th.fg("accent", item.id) : th.fg("text", item.id);
        const titleText = th.fg("muted", item.title ? ` — ${item.title}` : "");
        lines.push(truncateToWidth(`  ${cursor}${prio}${idText}${titleText}`, width));
      }
    }

    lines.push("");
    const hints = ["j/k or ↑/↓ navigate", "Enter claim & orient"];
    if (this.activeLease) hints.push("r release lease");
    hints.push("Esc/q close");
    lines.push(truncateToWidth(`  ${th.fg("dim", hints.join(" · "))}`, width));
    lines.push("");

    return lines;
  }

  invalidate(): void {
    // Stateless render; no cache to clear
  }
}

const FES_BIN = process.env.FES_BIN || "fes";
const DEFAULT_TTL = 1800;
const DEFAULT_PROFILE = "dev";
const DEFAULT_BUDGET = 800;

function isFesWorkspace(cwd: string): boolean {
  return (
    existsSync(join(cwd, ".fes2-library.toml")) ||
    existsSync(join(cwd, "kb", "kb.yaml")) ||
    existsSync(join(cwd, "kb.yaml"))
  );
}

function makeWorkerId(ctx: ExtensionContext): string {
  if (process.env.FES_WORKER_ID) return process.env.FES_WORKER_ID;
  const sessionId = ctx.sessionManager.getSessionId?.() ?? `${process.pid}`;
  return `pi-${sessionId.slice(0, 8)}`;
}

const NON_KB_ROOT_MD = new Set([
  "README.md",
  "AGENTS.md",
  "CLAUDE.md",
  "CHANGELOG.md",
  "CONTRIBUTING.md",
  "SECURITY.md",
  "CODE_OF_CONDUCT.md",
]);

function isProtectedKbPath(targetPath: string, cwd: string): string | null {
  const abs = resolve(cwd, targetPath);
  const rel = relative(cwd, abs);
  if (rel.startsWith("..")) return null;

  const normalized = rel.replaceAll("\\", "/");

  // Always protect .kb/meta/ companion ledgers
  if (normalized.includes(".kb/meta/") || normalized.endsWith(".kb/meta")) {
    return normalized;
  }

  if (!normalized.endsWith(".md")) return null;

  // Protected if inside kb/ when kb/kb.yaml exists
  if (existsSync(join(cwd, "kb", "kb.yaml")) && normalized.startsWith("kb/")) {
    return normalized;
  }

  // Protected if root is itself a KB (kb.yaml in cwd), excluding standard repo docs
  if (existsSync(join(cwd, "kb.yaml")) && !NON_KB_ROOT_MD.has(basename(normalized))) {
    return normalized;
  }

  return null;
}

export default function fes2WorkerExtension(pi: ExtensionAPI) {
  let workspaceActive = false;
  let activeLease: ActiveLease | null = null;

  async function runFes(args: string[], cwd: string, timeout = 10_000) {
    return pi.exec(FES_BIN, args, { cwd, timeout });
  }

  async function refreshStatus(ctx: ExtensionContext) {
    if (!workspaceActive) {
      ctx.ui.setStatus("fes2", undefined);
      return;
    }

    if (activeLease) {
      ctx.ui.setStatus("fes2", `fes2: claimed ${activeLease.id} (${activeLease.worker})`);
      return;
    }

    const res = await runFes(["status", "--json"], ctx.cwd, 5_000);
    if (res.code !== 0) {
      ctx.ui.setStatus("fes2", "fes2: workspace detected");
      return;
    }

    try {
      const data = JSON.parse(res.stdout);
      const ready = data.ready_count ?? data.queue?.ready ?? 0;
      const stale = data.stale_count ?? data.epistemic?.stale ?? 0;
      const parts = [`${ready} ready`];
      if (stale > 0) parts.push(`${stale} stale`);
      ctx.ui.setStatus("fes2", `fes2: ${parts.join(" · ")}`);
    } catch {
      ctx.ui.setStatus("fes2", "fes2: active");
    }
  }

  function persistLease(lease: ActiveLease | null) {
    activeLease = lease;
    pi.appendEntry("fes2-worker-lease", { lease });
  }

  async function heartbeat(lease: ActiveLease, cwd: string) {
    return runFes(
      ["queue", "heartbeat", lease.id, "--worker", lease.worker, "--ttl", String(DEFAULT_TTL)],
      cwd,
      5_000
    );
  }

  // Exit 1: no such lease. Exit 4: another worker holds it.
  function leaseIsLost(code: number): boolean {
    return code === 1 || code === 4;
  }

  // 1. Detect workspace & restore any lease recorded in this session
  pi.on("session_start", async (_event, ctx) => {
    workspaceActive = isFesWorkspace(ctx.cwd);
    activeLease = null;

    if (!workspaceActive) {
      ctx.ui.setStatus("fes2", undefined);
      return;
    }

    // Restore latest lease state from session entries (if resumed/reloaded)
    for (const entry of ctx.sessionManager.getEntries()) {
      if (entry.type === "custom" && entry.customType === "fes2-worker-lease") {
        const data = entry.data as { lease?: ActiveLease | null } | undefined;
        activeLease = data?.lease ?? null;
      }
    }

    // The record can outlive the lease (a crash, an expired TTL, a fork), so ask `fes` before trusting it
    if (activeLease) {
      const recorded = activeLease;
      const res = await heartbeat(recorded, ctx.cwd);
      if (leaseIsLost(res.code)) {
        persistLease(null);
        ctx.ui.notify(
          `This session no longer holds ${recorded.id}. Run /fes-claim ${recorded.id} to claim it again.`,
          "warning"
        );
      }
    }

    await refreshStatus(ctx);
  });

  // 2. Nudge the model to use `fes` in FeS2 workspaces & stay anchored to claimed ticket
  pi.on("before_agent_start", async (event) => {
    if (!workspaceActive) return;

    const lines = [
      "This workspace uses a FeS2 (`fes`) knowledge base. Prefer `fes` commands (`fes query`, `fes get`, `fes patch --expect-hash`, `fes commit`) over raw `rg`/`edit` on KB files.",
    ];
    if (activeLease) {
      lines.push(
        `Active FeS2 lease: ticket \`${activeLease.id}\` claimed by worker \`${activeLease.worker}\`. Heartbeats are managed automatically; use \`fes queue submit ${activeLease.id} --worker ${activeLease.worker}\` (or ask the user to run /fes-submit) when complete.`
      );
    }

    return {
      systemPrompt: `${event.systemPrompt}\n\n<fes2-workspace>\n${lines.join("\n")}\n</fes2-workspace>`,
    };
  });

  // 2b. Guard KB files against raw edit/write so CAS, YAML preservation, and staleness tracking stay intact
  pi.on("tool_call", async (event, ctx) => {
    if (!workspaceActive || process.env.FES_ALLOW_RAW_KB_EDIT === "1") return;

    let targetPath: string | undefined;
    if (isToolCallEventType("edit", event)) {
      targetPath = event.input.path;
    } else if (isToolCallEventType("write", event)) {
      targetPath = event.input.path;
    } else {
      return;
    }

    const protectedRel = isProtectedKbPath(targetPath, ctx.cwd);
    if (!protectedRel) return;

    return {
      block: true,
      reason: `Blocked raw \`${event.toolName}\` on FeS2 KB file "${protectedRel}". Use \`fes patch <id> --expect-hash <hash> ...\` (or \`fes create\` / \`fes meta ...\`) to preserve YAML formatting, CAS safety, and claim staleness tracking.`,
    };
  });

  // 3. Auto-heartbeat active WAL lease after each turn so long tasks never expire
  pi.on("turn_end", async (_event, ctx) => {
    if (!workspaceActive || !activeLease) return;

    const res = await heartbeat(activeLease, ctx.cwd);

    if (res.code !== 0) {
      ctx.ui.notify(
        `fes2 heartbeat failed for ${activeLease.id} (exit ${res.code}): ${res.stderr.trim() || "lease may have been released"}`,
        "warning"
      );
      if (leaseIsLost(res.code)) {
        persistLease(null);
      }
    }

    await refreshStatus(ctx);
  });

  // 3b. Ticket-aware compaction checkpoint: log a work_log entry before compaction & refresh ticket context after
  pi.on("session_before_compact", async (event, ctx) => {
    if (!workspaceActive || !activeLease) return;

    const reason = event.reason ?? "compaction";
    await Promise.all([
      runFes(
        [
          "meta",
          "log",
          activeLease.id,
          "--kind",
          "work-log",
          "--note",
          `Pi session compaction (${reason}) by worker ${activeLease.worker}; lease remains active.`,
        ],
        ctx.cwd,
        5_000
      ),
      heartbeat(activeLease, ctx.cwd),
    ]);
  });

  pi.on("session_compact", async (_event, ctx) => {
    if (!workspaceActive || !activeLease) return;

    persistLease(activeLease);
    const orientRes = await runFes(
      [
        "orient",
        activeLease.profile,
        activeLease.id,
        "--budget",
        "400",
        "--format",
        "markdown",
      ],
      ctx.cwd,
      10_000
    );

    if (orientRes.code === 0 && orientRes.stdout.trim()) {
      pi.sendMessage({
        customType: "fes2-compaction-context",
        content: `Post-compaction FeS2 ticket context (\`${activeLease.id}\`, worker \`${activeLease.worker}\`):\n\n${orientRes.stdout.trim()}`,
        display: false,
      });
    }

    ctx.ui.notify(`FeS2 compaction checkpoint logged for ${activeLease.id}.`, "info");
    await refreshStatus(ctx);
  });

  // 4. Gracefully release WAL lease on quit/new so we don't leave a stuck ticket
  pi.on("session_shutdown", async (event, ctx) => {
    if (!workspaceActive || !activeLease) return;
    if (event.reason === "reload") return; // Keep lease across /reload

    const res = await runFes(
      ["queue", "release", activeLease.id, "--worker", activeLease.worker],
      ctx.cwd,
      5_000
    );
    // Record the release, so that resuming this session does not restore the lease
    if (res.code === 0) persistLease(null);
    activeLease = null;
  });

  // 5. /fes-status — quick human-facing status without burning an LLM turn
  pi.registerCommand("fes-status", {
    description: "Show FeS2 workspace status and active lease",
    handler: async (_args, ctx) => {
      if (!workspaceActive) {
        ctx.ui.notify("Not in a FeS2 workspace (no .fes2-library.toml or kb.yaml found).", "warning");
        return;
      }
      const res = await runFes(["status", "--format", "text"], ctx.cwd);
      if (res.code !== 0) {
        ctx.ui.notify(`fes status failed: ${res.stderr.trim() || res.stdout.trim()}`, "error");
        return;
      }
      const leaseLine = activeLease
        ? `Active lease: ${activeLease.id} (worker: ${activeLease.worker})\n\n`
        : "Active lease: none\n\n";
      ctx.ui.notify(`${leaseLine}${res.stdout.trim()}`, "info");
      await refreshStatus(ctx);
    },
  });

  async function claimAndOrient(ticketId: string, profile: string, ctx: ExtensionContext) {
    const worker = makeWorkerId(ctx);
    const orientRes = await runFes(
      [
        "orient",
        profile,
        ticketId,
        "--claim",
        worker,
        "--ttl",
        String(DEFAULT_TTL),
        "--budget",
        String(DEFAULT_BUDGET),
        "--format",
        "markdown",
      ],
      ctx.cwd,
      15_000
    );

    if (orientRes.code === 4) {
      ctx.ui.notify(`Ticket ${ticketId} is already leased by another worker (LEASE_HELD).`, "warning");
      return;
    }
    if (orientRes.code !== 0) {
      ctx.ui.notify(`fes orient --claim failed: ${orientRes.stderr.trim() || orientRes.stdout.trim()}`, "error");
      return;
    }

    // Only one lease is kept alive, so hand back the previous ticket once the new claim has succeeded
    const previous = activeLease;
    persistLease({ id: ticketId, worker, profile });
    await refreshStatus(ctx);
    ctx.ui.notify(`Claimed ${ticketId} as ${worker} (auto-heartbeat enabled).`, "info");

    if (previous && previous.id !== ticketId) {
      const released = await runFes(["queue", "release", previous.id, "--worker", previous.worker], ctx.cwd, 5_000);
      if (released.code === 0) {
        ctx.ui.notify(`Released ${previous.id}, which this session held before.`, "info");
      } else if (!leaseIsLost(released.code)) {
        ctx.ui.notify(
          `Could not release ${previous.id}: ${released.stderr.trim() || released.stdout.trim()}. It expires on its own.`,
          "warning"
        );
      }
    }

    pi.sendUserMessage(
      `I have claimed FeS2 ticket \`${ticketId}\` (worker: \`${worker}\`). Here is the budgeted orient brief:\n\n${orientRes.stdout.trim()}\n\nPlease review the acceptance criteria and begin working on this ticket.`,
      // Needed when the agent is mid-run, where Pi rejects a message without it; ignored when idle
      { deliverAs: "followUp" }
    );
  }

  // 6. /fes-claim [id] [profile] — claim a ready ticket + orient + send brief to agent
  pi.registerCommand("fes-claim", {
    description: "Claim a FeS2 ticket via WAL lease and orient the agent (usage: /fes-claim [id] [profile])",
    handler: async (args, ctx) => {
      if (!workspaceActive) {
        ctx.ui.notify("Not in a FeS2 workspace.", "warning");
        return;
      }

      const parts = args.trim().split(/\s+/).filter(Boolean);
      let ticketId = parts[0];
      const profile = parts[1] || DEFAULT_PROFILE;

      if (!ticketId) {
        const readyRes = await runFes(["queue", "ready", "--json"], ctx.cwd);
        if (readyRes.code !== 0) {
          ctx.ui.notify(`fes queue ready failed: ${readyRes.stderr.trim()}`, "error");
          return;
        }
        let items: Array<{ id?: string; entry_id?: string; title?: string; priority?: string }> = [];
        try {
          const parsed = JSON.parse(readyRes.stdout);
          items = Array.isArray(parsed) ? parsed : (parsed.items ?? parsed.entries ?? []);
        } catch {
          ctx.ui.notify("Could not parse `fes queue ready --json` output.", "error");
          return;
        }
        if (items.length === 0) {
          ctx.ui.notify("No ready tickets in FeS2 queue.", "info");
          return;
        }

        const options = items.map((item) => {
          const id = item.id ?? item.entry_id ?? "unknown";
          const prio = item.priority ? `[${item.priority}] ` : "";
          return `${id} — ${prio}${item.title ?? ""}`.trim();
        });

        const picked = await ctx.ui.select("Select a FeS2 ticket to claim:", options);
        if (!picked) return;
        ticketId = picked.split(" — ")[0].trim();
      }

      await claimAndOrient(ticketId, profile, ctx);
    },
  });

  // 6b. /fes-board — interactive TUI queue overlay (mini-Lodestone inside Pi)
  pi.registerCommand("fes-board", {
    description: "Open interactive FeS2 ready-queue & lease board inside Pi",
    handler: async (_args, ctx) => {
      if (!workspaceActive) {
        ctx.ui.notify("Not in a FeS2 workspace.", "warning");
        return;
      }
      if (ctx.mode !== "tui") {
        ctx.ui.notify("/fes-board requires interactive TUI mode.", "error");
        return;
      }

      const [statusRes, readyRes] = await Promise.all([
        runFes(["status", "--json"], ctx.cwd, 5_000),
        runFes(["queue", "ready", "--json"], ctx.cwd, 5_000),
      ]);

      let libraryName = "workspace";
      let staleCount = 0;
      if (statusRes.code === 0) {
        try {
          const s = JSON.parse(statusRes.stdout);
          libraryName = s.library || libraryName;
          staleCount = s.stale_count ?? 0;
        } catch {
          // ignore
        }
      }

      let items: ReadyTicket[] = [];
      if (readyRes.code === 0) {
        try {
          const parsed = JSON.parse(readyRes.stdout);
          const raw = Array.isArray(parsed) ? parsed : (parsed.items ?? parsed.entries ?? []);
          items = raw.map((it: { id?: string; entry_id?: string; title?: string; priority?: string; epistemic_state?: string }) => ({
            id: it.id ?? it.entry_id ?? "unknown",
            title: it.title ?? "",
            priority: it.priority,
            epistemic_state: it.epistemic_state,
          }));
        } catch {
          // ignore
        }
      }

      const action = await ctx.ui.custom<BoardAction | null>((tui, theme, _kb, done) => {
        return new FesBoardComponent(
          { items, activeLease, libraryName, staleCount },
          theme,
          () => tui.requestRender(),
          done
        );
      });

      if (!action) return;

      if (action.type === "claim") {
        await claimAndOrient(action.id, DEFAULT_PROFILE, ctx);
      } else if (action.type === "release" && activeLease) {
        const res = await runFes(
          ["queue", "release", activeLease.id, "--worker", activeLease.worker],
          ctx.cwd
        );
        if (res.code === 0) {
          const releasedId = activeLease.id;
          persistLease(null);
          await refreshStatus(ctx);
          ctx.ui.notify(`Released lease on ${releasedId}.`, "info");
        } else {
          ctx.ui.notify(`fes queue release failed: ${res.stderr.trim() || res.stdout.trim()}`, "error");
        }
      }
    },
  });

  // 7. /fes-submit [note] — submit claimed ticket for review & clear lease
  pi.registerCommand("fes-submit", {
    description: "Submit the currently claimed FeS2 ticket (usage: /fes-submit [note])",
    handler: async (args, ctx) => {
      if (!activeLease) {
        ctx.ui.notify("No active FeS2 lease in this session.", "warning");
        return;
      }

      const note = args.trim() || "Submitted from Pi session";
      const res = await runFes(
        ["queue", "submit", activeLease.id, "--worker", activeLease.worker, "--note", note],
        ctx.cwd
      );

      if (res.code !== 0) {
        ctx.ui.notify(`fes queue submit failed: ${res.stderr.trim() || res.stdout.trim()}`, "error");
        return;
      }

      const submittedId = activeLease.id;
      persistLease(null);
      await refreshStatus(ctx);
      ctx.ui.notify(`Submitted ${submittedId}.`, "info");
    },
  });

  // 8. /fes-release — release active WAL lease without submitting
  pi.registerCommand("fes-release", {
    description: "Release the currently claimed FeS2 WAL lease",
    handler: async (_args, ctx) => {
      if (!activeLease) {
        ctx.ui.notify("No active FeS2 lease in this session.", "warning");
        return;
      }

      const res = await runFes(
        ["queue", "release", activeLease.id, "--worker", activeLease.worker],
        ctx.cwd
      );

      if (res.code !== 0) {
        ctx.ui.notify(`fes queue release failed: ${res.stderr.trim() || res.stdout.trim()}`, "error");
        return;
      }

      const releasedId = activeLease.id;
      persistLease(null);
      await refreshStatus(ctx);
      ctx.ui.notify(`Released lease on ${releasedId}.`, "info");
    },
  });
}
