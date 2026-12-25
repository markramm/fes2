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
  entryRef: string;
  kb?: string;
  title: string;
  priority?: string;
  epistemic_state?: string;
}

type BoardAction =
  | { type: "claim"; id: string; kb?: string }
  | { type: "pull_next" }
  | { type: "switch_board"; kb: string | null }
  | { type: "release" };

class FesBoardComponent {
  private items: ReadyTicket[];
  private activeLease: ActiveLease | null;
  private libraryName: string;
  private selectedKb: string | null;
  private availableKbs: string[];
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
      selectedKb: string | null;
      availableKbs: string[];
      staleCount: number;
    },
    theme: Theme,
    requestRender: () => void,
    onDone: (action: BoardAction | null) => void
  ) {
    this.items = opts.items;
    this.activeLease = opts.activeLease;
    this.libraryName = opts.libraryName;
    this.selectedKb = opts.selectedKb;
    this.availableKbs = opts.availableKbs;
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
      const picked = this.items[this.selected];
      this.onDone({ type: "claim", id: picked.entryRef, kb: picked.kb });
      return;
    }

    if (data === "n" && this.items.length > 0) {
      this.onDone({ type: "pull_next" });
      return;
    }

    if ((matchesKey(data, "tab") || data === "b") && this.availableKbs.length > 1) {
      const boards: Array<string | null> = [null, ...this.availableKbs];
      const idx = boards.indexOf(this.selectedKb);
      const next = boards[(idx + 1) % boards.length];
      this.onDone({ type: "switch_board", kb: next });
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
    const boardLabel = this.selectedKb ?? "all";
    const headerText = ` FeS2 Desk (${this.libraryName} · board: ${boardLabel}) `;
    const title = th.fg("accent", headerText);
    const rule =
      th.fg("borderMuted", "─".repeat(3)) +
      title +
      th.fg("borderMuted", "─".repeat(Math.max(0, width - headerText.length - 4)));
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
      lines.push(truncateToWidth(`  ${th.fg("dim", `No ready tickets on board "${boardLabel}".`)}`, width));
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
        const idText = isSel ? th.fg("accent", item.entryRef) : th.fg("text", item.entryRef);
        const titleText = th.fg("muted", item.title ? ` — ${item.title}` : "");
        lines.push(truncateToWidth(`  ${cursor}${prio}${idText}${titleText}`, width));
      }
    }

    lines.push("");
    const hints = ["j/k or ↑/↓ navigate", "Enter claim", "n pull next"];
    if (this.availableKbs.length > 1) hints.push("Tab/b switch board");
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

export function splitArgs(input: string): string[] {
  const tokens: string[] = [];
  let current = "";
  let inQuote: "'" | '"' | null = null;
  let hasToken = false;

  for (let i = 0; i < input.length; i++) {
    const ch = input[i];

    if (inQuote === "'") {
      if (ch === "'") {
        inQuote = null;
      } else {
        current += ch;
      }
      continue;
    }

    if (inQuote === '"') {
      if (ch === "\\" && i + 1 < input.length) {
        current += input[++i];
      } else if (ch === '"') {
        inQuote = null;
      } else {
        current += ch;
      }
      continue;
    }

    if (ch === "\\" && i + 1 < input.length) {
      current += input[++i];
      hasToken = true;
    } else if (ch === "'" || ch === '"') {
      inQuote = ch;
      hasToken = true;
    } else if (/\s/.test(ch)) {
      if (hasToken) {
        tokens.push(current);
        current = "";
        hasToken = false;
      }
    } else {
      current += ch;
      hasToken = true;
    }
  }

  if (hasToken) {
    tokens.push(current);
  }

  return tokens;
}

function compactText(value: string, maxLen: number): string {
  if (value.length <= maxLen) return value;
  return `${value.slice(0, Math.max(1, maxLen - 1)).trimEnd()}…`;
}

export function formatFesStatus(opts: {
  selectedKb: string | null;
  activeLease?: ActiveLease | null;
  ready?: number;
  stale?: number;
  fallback?: "active" | "detected";
}): string {
  const prefix = opts.selectedKb ? `fes2[${compactText(opts.selectedKb, 10)}]` : "fes2";

  if (opts.activeLease) {
    let id = opts.activeLease.id;
    if (opts.selectedKb && id.startsWith(`${opts.selectedKb}:`)) {
      id = id.slice(opts.selectedKb.length + 1);
    }
    return `${prefix}: claimed ${compactText(id, 18)}`;
  }

  if (opts.fallback === "active") return `${prefix}: active`;
  if (opts.fallback === "detected") return "fes2: detected";

  const ready = opts.ready ?? 0;
  const stale = opts.stale ?? 0;
  const parts = [`${ready} ready`];
  if (stale > 0) parts.push(`${stale} stale`);
  return `${prefix}: ${parts.join(" · ")}`;
}

export function parseFesStatusSummary(
  data: unknown,
  cwd: string
): {
  libraryName: string;
  readyCount: number;
  staleCount: number;
  kbRoots: string[];
  writableKbs: string[];
} {
  if (!data || typeof data !== "object") {
    return { libraryName: "workspace", readyCount: 0, staleCount: 0, kbRoots: [], writableKbs: [] };
  }
  const obj = data as {
    library?: string;
    ready_count?: number;
    stale_count?: number;
    queue?: { ready?: number };
    epistemic?: { stale?: number };
    kbs?: Array<{ kb?: string; path?: string; read_only?: boolean; exists?: boolean }>;
  };
  const kbs = Array.isArray(obj.kbs) ? obj.kbs : [];
  const kbRoots = kbs
    .map((kb) => kb.path)
    .filter((p): p is string => typeof p === "string" && p.length > 0)
    .map((p) => resolve(cwd, p));
  const writableKbs = kbs
    .filter((kb): kb is { kb: string; read_only?: boolean; exists?: boolean } => !kb.read_only && kb.exists !== false && typeof kb.kb === "string")
    .map((kb) => kb.kb)
    .sort();
  return {
    libraryName: obj.library || "workspace",
    readyCount: obj.ready_count ?? obj.queue?.ready ?? 0,
    staleCount: obj.stale_count ?? obj.epistemic?.stale ?? 0,
    kbRoots,
    writableKbs,
  };
}

export function parseReadyCount(parsed: unknown, fallback: number): number {
  if (parsed && typeof parsed === "object") {
    const obj = parsed as { total_ready?: unknown; items?: unknown };
    if (typeof obj.total_ready === "number") return obj.total_ready;
    if (Array.isArray(obj.items)) return obj.items.length;
  }
  return fallback;
}

export function parseReadyTickets(parsed: unknown): ReadyTicket[] {
  const raw = Array.isArray(parsed)
    ? parsed
    : parsed && typeof parsed === "object"
      ? ((parsed as { items?: unknown; entries?: unknown }).items ?? (parsed as { entries?: unknown }).entries ?? [])
      : [];
  if (!Array.isArray(raw)) return [];
  return raw.map(
    (it: {
      entry_ref?: string;
      kb?: string;
      id?: string;
      entry_id?: string;
      title?: string;
      priority?: string;
      epistemic_state?: string;
    }) => {
      const id = it.id ?? it.entry_id ?? "unknown";
      const entryRef = it.entry_ref ?? (it.kb ? `${it.kb}:${id}` : id);
      return {
        id,
        entryRef,
        kb: it.kb,
        title: it.title ?? "",
        priority: it.priority,
        epistemic_state: it.epistemic_state,
      };
    }
  );
}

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

function isProtectedKbPath(targetPath: string, cwd: string, kbRoots: string[]): string | null {
  const abs = resolve(cwd, targetPath);
  const rel = relative(cwd, abs);
  if (rel.startsWith("..")) return null;

  const normalized = rel.replaceAll("\\", "/");

  // Always protect .kb/meta/ companion ledgers
  if (normalized.includes(".kb/meta/") || normalized.endsWith(".kb/meta")) {
    return normalized;
  }

  if (!normalized.endsWith(".md")) return null;

  // Protected if inside any KB root discovered from fes status / .fes2-library.toml
  for (const root of kbRoots) {
    const relToKb = relative(root, abs);
    if (relToKb && !relToKb.startsWith("..") && !relToKb.startsWith("/")) {
      const normKbRel = relToKb.replaceAll("\\", "/");
      if (!normKbRel.includes("/") && NON_KB_ROOT_MD.has(basename(normKbRel))) {
        continue;
      }
      return normalized;
    }
  }

  // Fallback: protected if inside kb/ when kb/kb.yaml exists
  if (existsSync(join(cwd, "kb", "kb.yaml")) && normalized.startsWith("kb/")) {
    return normalized;
  }

  // Fallback: protected if root is itself a KB (kb.yaml in cwd), excluding standard repo docs
  if (existsSync(join(cwd, "kb.yaml")) && !NON_KB_ROOT_MD.has(basename(normalized))) {
    return normalized;
  }

  return null;
}

export default function fes2WorkerExtension(pi: ExtensionAPI) {
  let workspaceActive = false;
  let activeLease: ActiveLease | null = null;
  let kbRoots: string[] = [];
  let writableKbs: string[] = [];
  let selectedKb: string | null = null;

  async function runFes(args: string[], cwd: string, timeout = 10_000) {
    return pi.exec(FES_BIN, args, { cwd, timeout });
  }

  async function refreshStatus(ctx: ExtensionContext) {
    if (!workspaceActive) {
      ctx.ui.setStatus("fes2", undefined);
      return;
    }

    const res = await runFes(["status", "--json"], ctx.cwd, 5_000);
    if (res.code === 0) {
      try {
        const data = JSON.parse(res.stdout);
        const summary = parseFesStatusSummary(data, ctx.cwd);
        if (Array.isArray(data?.kbs)) {
          kbRoots = summary.kbRoots;
          writableKbs = summary.writableKbs;
          if (selectedKb && !writableKbs.includes(selectedKb)) {
            selectedKb = null;
          }
        }

        if (activeLease) {
          ctx.ui.setStatus("fes2", formatFesStatus({ selectedKb, activeLease }));
          return;
        }

        let ready = summary.readyCount;
        if (selectedKb) {
          const readyRes = await runFes(["queue", "ready", "-k", selectedKb, "--json"], ctx.cwd, 5_000);
          if (readyRes.code === 0) {
            try {
              ready = parseReadyCount(JSON.parse(readyRes.stdout), ready);
            } catch {
              // keep library count
            }
          }
        }
        ctx.ui.setStatus("fes2", formatFesStatus({ selectedKb, ready, stale: summary.staleCount }));
        return;
      } catch {
        // fall through to fallback status
      }
    }

    if (activeLease) {
      ctx.ui.setStatus("fes2", formatFesStatus({ selectedKb, activeLease }));
      return;
    }

    ctx.ui.setStatus("fes2", formatFesStatus({ selectedKb, fallback: res.code === 0 ? "active" : "detected" }));
  }

  function persistLease(lease: ActiveLease | null) {
    activeLease = lease;
    pi.appendEntry("fes2-worker-lease", { lease });
  }

  function persistBoard(kb: string | null) {
    selectedKb = kb;
    pi.appendEntry("fes2-worker-board", { kb });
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

  async function releasePreviousLease(previous: ActiveLease | null, nextId: string, ctx: ExtensionContext) {
    if (!previous || previous.id === nextId) return;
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

  // 1. Detect workspace & restore any lease / board selection recorded in this session
  pi.on("session_start", async (_event, ctx) => {
    workspaceActive = isFesWorkspace(ctx.cwd);
    activeLease = null;
    kbRoots = [];
    writableKbs = [];
    selectedKb = null;

    if (!workspaceActive) {
      ctx.ui.setStatus("fes2", undefined);
      return;
    }

    // Restore latest lease & board state from session entries (if resumed/reloaded)
    for (const entry of ctx.sessionManager.getEntries()) {
      if (entry.type === "custom" && entry.customType === "fes2-worker-lease") {
        const data = entry.data as { lease?: ActiveLease | null } | undefined;
        activeLease = data?.lease ?? null;
      } else if (entry.type === "custom" && entry.customType === "fes2-worker-board") {
        const data = entry.data as { kb?: string | null } | undefined;
        selectedKb = data?.kb ?? null;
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

    event.systemPromptOptions.sections["fes2-workspace"] = lines.join("\n");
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

    const protectedRel = isProtectedKbPath(targetPath, ctx.cwd, kbRoots);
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

  async function claimAndOrient(ticketId: string, profile: string, ctx: ExtensionContext, kb?: string) {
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
    const resolvedKb = kb ?? (ticketId.includes(":") ? ticketId.split(":")[0] : undefined);
    persistLease({ id: ticketId, worker, profile, kb: resolvedKb });
    await refreshStatus(ctx);
    ctx.ui.notify(`Claimed ${ticketId} as ${worker} (auto-heartbeat enabled).`, "info");

    await releasePreviousLease(previous, ticketId, ctx);

    pi.sendUserMessage(
      `I have claimed FeS2 ticket \`${ticketId}\` (worker: \`${worker}\`). Here is the budgeted orient brief:\n\n${orientRes.stdout.trim()}\n\nPlease review the acceptance criteria and begin working on this ticket.`,
      // Needed when the agent is mid-run, where Pi rejects a message without it; ignored when idle
      { deliverAs: "followUp" }
    );
  }

  async function pullNextAndOrient(kb: string | null, profile: string, ctx: ExtensionContext) {
    const worker = makeWorkerId(ctx);
    const pullArgs = [
      "queue",
      "pull-next",
      "--worker",
      worker,
      "--ttl",
      String(DEFAULT_TTL),
      "--json",
    ];
    if (kb) pullArgs.push("-k", kb);

    const pullRes = await runFes(pullArgs, ctx.cwd, 15_000);
    if (pullRes.code !== 0) {
      ctx.ui.notify(`fes queue pull-next failed: ${pullRes.stderr.trim() || pullRes.stdout.trim()}`, "error");
      return;
    }

    let parsed: {
      claimed?: boolean;
      item?: { entry_ref?: string; kb?: string; id?: string; title?: string; priority?: string };
    };
    try {
      parsed = JSON.parse(pullRes.stdout);
    } catch {
      ctx.ui.notify("Could not parse `fes queue pull-next --json` output.", "error");
      return;
    }

    if (!parsed.claimed || !parsed.item) {
      const scope = kb ? `board "${kb}"` : "any board";
      ctx.ui.notify(`No ready tickets available on ${scope}.`, "info");
      return;
    }

    const item = parsed.item;
    const ticketRef = item.entry_ref ?? (item.kb && item.id ? `${item.kb}:${item.id}` : (item.id ?? "unknown"));
    const resolvedKb = item.kb ?? kb ?? undefined;

    const previous = activeLease;
    persistLease({ id: ticketRef, worker, profile, kb: resolvedKb });
    await refreshStatus(ctx);
    await releasePreviousLease(previous, ticketRef, ctx);

    const orientRes = await runFes(
      [
        "orient",
        profile,
        ticketRef,
        "--format",
        "markdown",
      ],
      ctx.cwd,
      15_000
    );

    const prio = item.priority ? ` [${item.priority}]` : "";
    ctx.ui.notify(`Pulled next ticket ${ticketRef}${prio} as ${worker} (auto-heartbeat enabled).`, "info");

    const brief =
      orientRes.code === 0 && orientRes.stdout.trim()
        ? orientRes.stdout.trim()
        : `Title: ${item.title ?? ticketRef}\n(Run \`fes orient ${profile} ${ticketRef}\` for full context.)`;

    pi.sendUserMessage(
      `I pulled the highest-priority ready FeS2 ticket \`${ticketRef}\`${prio} (worker: \`${worker}\`). Here is the budgeted orient brief:\n\n${brief}\n\nPlease review the acceptance criteria and begin working on this ticket.`,
      { deliverAs: "followUp" }
    );
  }

  async function selectBoard(kbArg: string | undefined, ctx: ExtensionContext): Promise<string | null | undefined> {
    if (kbArg) {
      const normalized = kbArg.trim();
      if (normalized === "all" || normalized === "*") {
        persistBoard(null);
        await refreshStatus(ctx);
        ctx.ui.notify("Switched FeS2 desk board to: all writable KBs.", "info");
        return null;
      }
      if (writableKbs.length > 0 && !writableKbs.includes(normalized)) {
        ctx.ui.notify(
          `Unknown writable KB "${normalized}". Available boards: all, ${writableKbs.join(", ")}`,
          "warning"
        );
        return undefined;
      }
      persistBoard(normalized);
      await refreshStatus(ctx);
      ctx.ui.notify(`Switched FeS2 desk board to: ${normalized}.`, "info");
      return normalized;
    }

    const options = [
      selectedKb === null ? "all (current)" : "all",
      ...writableKbs.map((kb) => (kb === selectedKb ? `${kb} (current)` : kb)),
    ];
    const picked = await ctx.ui.select("Select FeS2 board (KB):", options);
    if (!picked) return undefined;

    const clean = picked.replace(" (current)", "").trim();
    const nextKb = clean === "all" ? null : clean;
    persistBoard(nextKb);
    await refreshStatus(ctx);
    ctx.ui.notify(`Switched FeS2 desk board to: ${nextKb ?? "all writable KBs"}.`, "info");
    return nextKb;
  }

  async function openDeskBoard(kbOverride: string | null | undefined, ctx: ExtensionContext) {
    if (!workspaceActive) {
      ctx.ui.notify("Not in a FeS2 workspace.", "warning");
      return;
    }
    if (ctx.mode !== "tui") {
      ctx.ui.notify("/fes-desk board requires interactive TUI mode.", "error");
      return;
    }

    let currentKb = kbOverride !== undefined ? kbOverride : selectedKb;

    while (true) {
      const readyArgs = ["queue", "ready", "--json"];
      if (currentKb) readyArgs.push("-k", currentKb);

      const [statusRes, readyRes] = await Promise.all([
        runFes(["status", "--json"], ctx.cwd, 5_000),
        runFes(readyArgs, ctx.cwd, 5_000),
      ]);

      let libraryName = "workspace";
      let staleCount = 0;
      if (statusRes.code === 0) {
        try {
          const s = JSON.parse(statusRes.stdout);
          const summary = parseFesStatusSummary(s, ctx.cwd);
          libraryName = summary.libraryName;
          staleCount = summary.staleCount;
          if (Array.isArray(s?.kbs)) {
            writableKbs = summary.writableKbs;
          }
        } catch {
          // ignore
        }
      }

      let items: ReadyTicket[] = [];
      if (readyRes.code === 0) {
        try {
          items = parseReadyTickets(JSON.parse(readyRes.stdout));
        } catch {
          // ignore
        }
      }

      const action = await ctx.ui.custom<BoardAction | null>((tui, theme, _kb, done) => {
        return new FesBoardComponent(
          {
            items,
            activeLease,
            libraryName,
            selectedKb: currentKb,
            availableKbs: writableKbs,
            staleCount,
          },
          theme,
          () => tui.requestRender(),
          done
        );
      });

      if (!action) return;

      if (action.type === "switch_board") {
        currentKb = action.kb;
        persistBoard(currentKb);
        await refreshStatus(ctx);
        continue;
      }

      if (action.type === "pull_next") {
        await pullNextAndOrient(currentKb, DEFAULT_PROFILE, ctx);
        return;
      }

      if (action.type === "claim") {
        await claimAndOrient(action.id, DEFAULT_PROFILE, ctx, action.kb);
        return;
      }

      if (action.type === "release" && activeLease) {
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
        return;
      }
    }
  }

  // 6. /fes-desk [next [kb|all] [profile] | board [kb|all] | <kb>] — board selector + pull-next + interactive desk
  pi.registerCommand("fes-desk", {
    description: "FeS2 work desk: /fes-desk [next [kb|all] [profile] | board [kb|all]]",
    handler: async (args, ctx) => {
      if (!workspaceActive) {
        ctx.ui.notify("Not in a FeS2 workspace.", "warning");
        return;
      }

      const parts = splitArgs(args);
      const sub = parts[0];

      if (!sub) {
        await openDeskBoard(undefined, ctx);
        return;
      }

      if (sub === "next") {
        let kb: string | null = selectedKb;
        let profile = DEFAULT_PROFILE;
        const rest = parts.slice(1);

        if (rest[0] === "-k" && rest[1]) {
          kb = rest[1] === "all" ? null : rest[1];
          if (rest[2]) profile = rest[2];
        } else if (rest[0]) {
          if (rest[0] === "all") {
            kb = null;
            if (rest[1]) profile = rest[1];
          } else if (writableKbs.includes(rest[0])) {
            kb = rest[0];
            if (rest[1]) profile = rest[1];
          } else {
            profile = rest[0];
          }
        }

        await pullNextAndOrient(kb, profile, ctx);
        return;
      }

      if (sub === "board" || sub === "kb") {
        await selectBoard(parts[1], ctx);
        return;
      }

      if (sub === "all" || writableKbs.includes(sub)) {
        const kb = sub === "all" ? null : sub;
        persistBoard(kb);
        await refreshStatus(ctx);
        await openDeskBoard(kb, ctx);
        return;
      }

      ctx.ui.notify(
        `Usage: /fes-desk | /fes-desk next [kb|all] [profile] | /fes-desk board [kb|all] (boards: ${writableKbs.join(", ") || "none"})`,
        "warning"
      );
    },
  });

  // 6b. /fes-claim [id] [profile] — claim a ready ticket + orient + send brief to agent
  pi.registerCommand("fes-claim", {
    description: "Claim a FeS2 ticket via WAL lease and orient the agent (usage: /fes-claim [id] [profile])",
    handler: async (args, ctx) => {
      if (!workspaceActive) {
        ctx.ui.notify("Not in a FeS2 workspace.", "warning");
        return;
      }

      const parts = splitArgs(args);
      let ticketId = parts[0];
      const profile = parts[1] || DEFAULT_PROFILE;

      if (!ticketId) {
        const readyArgs = ["queue", "ready", "--json"];
        if (selectedKb) readyArgs.push("-k", selectedKb);
        const readyRes = await runFes(readyArgs, ctx.cwd);
        if (readyRes.code !== 0) {
          ctx.ui.notify(`fes queue ready failed: ${readyRes.stderr.trim()}`, "error");
          return;
        }
        let items: ReadyTicket[] = [];
        try {
          items = parseReadyTickets(JSON.parse(readyRes.stdout));
        } catch {
          ctx.ui.notify("Could not parse `fes queue ready --json` output.", "error");
          return;
        }
        if (items.length === 0) {
          ctx.ui.notify(`No ready tickets on board "${selectedKb ?? "all"}".`, "info");
          return;
        }

        const options = items.map((item) => {
          const prio = item.priority ? `[${item.priority}] ` : "";
          return `${item.entryRef} — ${prio}${item.title}`.trim();
        });

        const picked = await ctx.ui.select(
          `Select a FeS2 ticket to claim (board: ${selectedKb ?? "all"}):`,
          options
        );
        if (!picked) return;
        ticketId = picked.split(" — ")[0].trim();
      }

      await claimAndOrient(ticketId, profile, ctx);
    },
  });

  // 6c. /fes-board [kb|all] — alias for interactive FeS2 desk overlay
  pi.registerCommand("fes-board", {
    description: "Open interactive FeS2 ready-queue & lease board inside Pi (usage: /fes-board [kb|all])",
    handler: async (args, ctx) => {
      const kbArg = splitArgs(args)[0] ?? "";
      if (kbArg) {
        const nextKb = await selectBoard(kbArg, ctx);
        if (nextKb === undefined) return;
        await openDeskBoard(nextKb, ctx);
        return;
      }
      await openDeskBoard(undefined, ctx);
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

      const parts = splitArgs(args);
      let note = "Submitted from Pi session";
      if (parts[0] === "--note" && parts.length > 1) {
        note = parts.slice(1).join(" ");
      } else if (parts.length > 0) {
        note = parts.join(" ");
      }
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
