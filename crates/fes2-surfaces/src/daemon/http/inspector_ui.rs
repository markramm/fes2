//! The inspector page's CSS and JavaScript, embedded as strings. The script writes KB text with
//! `textContent` only, so entry content cannot inject markup.

pub(crate) const INSPECTOR_CSS: &str = r#"
:root {
  color-scheme: light dark;
  --bg: #0f1419; --panel: #161d26; --panel-alt: #1d2632; --border: #2b3848;
  --fg: #e6edf3; --muted: #8b9bb0; --accent: #4da3ff; --ok: #2ea043;
  --warn: #d29922; --err: #f85149; --purple: #a371f7;
  font-family: ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}
@media (prefers-color-scheme: light) {
  :root {
    --bg: #f6f8fa; --panel: #ffffff; --panel-alt: #eef2f6; --border: #d0d7de;
    --fg: #1f2328; --muted: #59636e; --accent: #0969da; --ok: #1a7f37;
    --warn: #9a6700; --err: #cf222e; --purple: #8250df;
  }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--fg); font-size: 14px; line-height: 1.45; }
.hidden { display: none !important; }
.sr-only {
  position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px;
  overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0;
}
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
header {
  display: flex; flex-wrap: wrap; align-items: center; gap: 10px;
  padding: 10px 16px; background: var(--panel); border-bottom: 1px solid var(--border);
}
.brand { margin: 0; font-weight: 700; font-size: 15px; letter-spacing: -0.01em; }
.pill, .badge {
  display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px;
  border-radius: 999px; font-size: 12px; background: var(--panel-alt);
  border: 1px solid var(--border); color: var(--fg);
}
.badge-verified, .badge-ok { border-color: var(--ok); color: var(--ok); }
.badge-supported { border-color: var(--accent); color: var(--accent); }
.badge-stale, .badge-warning, .badge-contested, .badge-challenged { border-color: var(--warn); color: var(--warn); }
.badge-compromised, .badge-refuted, .badge-error { border-color: var(--err); color: var(--err); }
.badge-lease { border-color: var(--purple); color: var(--purple); }
.spacer { flex: 1; }
input, select, button {
  background: var(--panel-alt); color: var(--fg); border: 1px solid var(--border);
  border-radius: 6px; padding: 6px 10px; font-size: 13px;
}
button { cursor: pointer; font-weight: 600; }
button.primary { background: var(--accent); color: #fff; border-color: var(--accent); }
button.tab-active { border-color: var(--accent); color: var(--accent); }
.banner {
  margin: 12px 16px 0; padding: 10px 12px; border-radius: 6px;
  background: var(--panel); border: 1px solid var(--warn); color: var(--fg);
}
.banner a { color: var(--accent); font-weight: 600; }
.auth-card {
  max-width: 480px; margin: 48px auto; padding: 24px; border-radius: 10px;
  background: var(--panel); border: 1px solid var(--border);
}
.auth-card h1 { margin: 0 0 8px; font-size: 18px; }
.auth-card p { margin: 0 0 14px; color: var(--muted); font-size: 13px; }
.auth-row { display: flex; gap: 8px; }
.auth-row input { flex: 1; }
.err-msg { margin-top: 10px; color: var(--err); font-size: 13px; }
.workspace {
  display: grid; grid-template-columns: minmax(320px, 44%) 1fr;
  gap: 12px; padding: 12px 16px; min-height: calc(100vh - 58px);
}
.workspace.queue-mode { grid-template-columns: minmax(420px, 60%) 1fr; }
@media (max-width: 900px) { .workspace, .workspace.queue-mode { grid-template-columns: 1fr; } }
.pane {
  background: var(--panel); border: 1px solid var(--border);
  border-radius: 8px; padding: 12px; overflow: auto;
}
.toolbar { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 10px; }
.toolbar input { flex: 1; min-width: 150px; }
.query-meta { margin-bottom: 8px; }
.section-label { margin: 12px 0 4px; font-weight: 600; font-size: 12px; color: var(--muted); }
.list { display: flex; flex-direction: column; gap: 6px; }
.card {
  padding: 9px 10px; border-radius: 6px; background: var(--panel-alt);
  border: 1px solid var(--border); cursor: pointer; text-align: left;
}
.card:hover, .card-selected { border-color: var(--accent); }
.card-head { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-bottom: 4px; }
.card-title { font-weight: 600; }
.muted { color: var(--muted); font-size: 12px; }
.lanes { display: grid; grid-template-columns: repeat(auto-fit, minmax(190px, 1fr)); gap: 10px; }
.lane { background: var(--panel-alt); border: 1px solid var(--border); border-radius: 6px; padding: 8px; }
.lane h2 { margin: 0 0 8px; font-size: 13px; display: flex; justify-content: space-between; }
.lane .card { background: var(--panel); margin-bottom: 6px; }
.kv-grid {
  display: grid; grid-template-columns: minmax(110px, auto) 1fr;
  gap: 4px 12px; margin: 10px 0; padding: 8px; border-radius: 6px;
  background: var(--panel-alt); font-size: 12px;
}
.kv-key { color: var(--muted); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
.kv-val { word-break: break-word; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
pre.entry-body {
  margin: 10px 0 0; padding: 12px; border-radius: 6px; background: var(--panel-alt);
  border: 1px solid var(--border); white-space: pre-wrap; word-break: break-word;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12.5px;
}
"#;

pub(crate) const INSPECTOR_JS: &str = r#"
(function () {
  "use strict";
  const state = {
    tab: "entries",
    kb: "",
    kbs: [],
    selected: null,
    sse: null,
    refreshTimer: null,
    boundOrigin: document.body.getAttribute("data-bound-origin") || ""
  };

  function byId(id) { return document.getElementById(id); }
  function clear(node) { while (node.firstChild) { node.removeChild(node.firstChild); } }
  function mk(tag, cls, text) {
    const el = document.createElement(tag);
    if (cls) { el.className = cls; }
    if (text !== undefined && text !== null) { el.textContent = String(text); }
    return el;
  }
  function safeToken(v) {
    const s = String(v || "").toLowerCase();
    return /^[a-z0-9_-]+$/.test(s) ? s : "neutral";
  }
  function errMsg(body, fallback) {
    if (!body || !body.error) { return fallback || ""; }
    return (typeof body.error === "string") ? body.error : (body.error.message || fallback || "");
  }
  function badgeForEpistemic(st) {
    const s = String(st || "unverified");
    return mk("span", "badge badge-" + safeToken(s), s);
  }

  function checkOriginHint(status, errText) {
    const box = byId("origin-banner");
    const mismatch = Boolean(state.boundOrigin && window.location.origin !== state.boundOrigin);
    if (!mismatch && status !== 403 && !errText) {
      box.classList.add("hidden");
      return;
    }
    clear(box);
    if (mismatch) {
      box.appendChild(mk("span", "", "Loopback host mismatch (" + window.location.origin + " vs " + state.boundOrigin + "): browsers block SameSite=Strict cookies and cross-origin POSTs across localhost <-> 127.0.0.1. "));
      if (state.boundOrigin.startsWith("http://")) {
        const link = mk("a", "", "Open " + state.boundOrigin + "/");
        link.setAttribute("href", state.boundOrigin + "/");
        box.appendChild(link);
      }
    }
    if (errText) { box.appendChild(mk("div", mismatch ? "muted" : "", errText)); }
    box.classList.remove("hidden");
  }

  async function apiGet(path) {
    try {
      const res = await fetch(path, { method: "GET", credentials: "same-origin" });
      const data = await res.json().catch(function () { return {}; });
      if (res.status === 403) { checkOriginHint(403, errMsg(data, "")); }
      return { status: res.status, data: data };
    } catch (_) {
      return { status: 0, data: { ok: false, error: "Unable to reach local FeS2 daemon." } };
    }
  }

  async function rpc(op, params) {
    try {
      const res = await fetch("/api/v2/rpc", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ op: op, params: params || {} })
      });
      const env = await res.json().catch(function () { return { ok: false }; });
      if (res.status === 401) { showAuth("Session expired; paste bearer token to reconnect."); }
      if (res.status === 403) { checkOriginHint(403, errMsg(env, "")); }
      return env;
    } catch (_) {
      return { ok: false, error: { message: "Unable to reach local FeS2 daemon." } };
    }
  }

  function showAuth(msg) {
    if (state.refreshTimer) { clearTimeout(state.refreshTimer); state.refreshTimer = null; }
    if (state.sse) { state.sse.close(); state.sse = null; }
    byId("app-shell").classList.add("hidden");
    byId("auth-view").classList.remove("hidden");
    byId("auth-err").textContent = msg || "";
  }

  async function handleLogin(ev) {
    ev.preventDefault();
    const input = byId("token-input");
    const token = input.value.trim();
    input.value = "";
    if (!token) { byId("auth-err").textContent = "Paste the bearer token from serve.token."; return; }
    let res;
    try {
      res = await fetch("/auth/session", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ token: token })
      });
    } catch (_) {
      byId("auth-err").textContent = "Unable to reach local FeS2 daemon.";
      return;
    }
    const body = await res.json().catch(function () { return {}; });
    if (res.status === 403) {
      checkOriginHint(403, errMsg(body, ""));
      byId("auth-err").textContent = errMsg(body, "Origin rejected (403).");
      return;
    }
    if (res.status !== 200 || !body.ok) {
      byId("auth-err").textContent = errMsg(body, "Invalid bearer token.");
      return;
    }
    if (body.cookie_warning) { checkOriginHint(200, body.cookie_warning); }
    await enterApp();
  }

  async function handleLogout() {
    try {
      await fetch("/auth/logout", { method: "POST", credentials: "same-origin" });
    } catch (_) {}
    state.selected = null;
    showAuth("");
  }

  function populateKbAndTypes(disc) {
    state.kbs = Array.isArray(disc.kbs) ? disc.kbs : [];
    const kbSel = byId("kb-select");
    clear(kbSel);
    const allOpt = mk("option", "", "All KBs (" + state.kbs.length + ")");
    allOpt.value = "";
    kbSel.appendChild(allOpt);
    const typeSet = new Set();
    state.kbs.forEach(function (k) {
      const label = k.kb + (k.read_only ? " (ro)" : "");
      const opt = mk("option", "", label);
      opt.value = k.kb;
      kbSel.appendChild(opt);
      (k.types || []).forEach(function (t) { typeSet.add(t); });
    });
    kbSel.value = state.kb;
    const typeSel = byId("type-filter");
    clear(typeSel);
    const anyType = mk("option", "", "All types");
    anyType.value = "";
    typeSel.appendChild(anyType);
    Array.from(typeSet).sort().forEach(function (t) {
      const opt = mk("option", "", t);
      opt.value = t;
      typeSel.appendChild(opt);
    });
  }

  /*__A11Y_JS__*/

  function scheduleRefreshActiveTab() {
    if (state.refreshTimer) { return; }
    state.refreshTimer = setTimeout(function () {
      state.refreshTimer = null;
      const ws = document.querySelector(".workspace");
      if (ws) { ws.classList.toggle("queue-mode", state.tab === "queue"); }
      refreshActiveTab();
    }, 150);
  }

  function connectSse() {
    if (state.sse) { state.sse.close(); }
    const pill = byId("sse-pill");
    pill.textContent = "SSE: connecting";
    const es = new EventSource("/api/v2/events");
    state.sse = es;
    es.onopen = function () { pill.textContent = "SSE: live"; };
    es.onerror = function () {
      if (es.readyState === 2) {
        apiGet("/api/v2/whoami").then(function (w) {
          if (w.status === 401) { showAuth("Session expired; paste bearer token to reconnect."); }
          else { pill.textContent = "SSE: closed"; }
        });
      } else {
        pill.textContent = "SSE: reconnecting";
      }
    };
    function onMutated(ev) {
      let d = {};
      try { d = JSON.parse(ev.data || "{}"); } catch (_) {}
      pill.textContent = "SSE: " + ev.type + " #" + (d.seq || "?");
      if (ev.type === "fs.synced" && state.selected && d.kb === state.selected.kb) {
        const rem = Array.isArray(d.removed_ids) ? d.removed_ids : [];
        const chg = Array.isArray(d.changed_ids) ? d.changed_ids : [];
        if (rem.indexOf(state.selected.id) !== -1) {
          renderRemovedDetail(state.selected.kb, state.selected.id);
        } else if (d.truncated || chg.indexOf(state.selected.id) !== -1) {
          loadEntryDetail(state.selected.kb, state.selected.id);
        }
      } else if (state.selected && d.kb === state.selected.kb && d.id === state.selected.id) {
        if (ev.type === "entry.deleted") { renderRemovedDetail(d.kb, d.id); }
        else { loadEntryDetail(d.kb, d.id); }
      }
      scheduleRefreshActiveTab();
    }
    [
      "fs.synced", "entry.created", "entry.patched", "entry.moved",
      "entry.deleted", "meta.appended", "meta.resolved", "lease.changed"
    ].forEach(function (evtName) { es.addEventListener(evtName, onMutated); });
  }

  function appendFieldsGrid(pane, label, obj) {
    if (!obj || typeof obj !== "object") { return; }
    const keys = Object.keys(obj).filter(function (k) {
      return Object.prototype.hasOwnProperty.call(obj, k);
    }).sort();
    if (keys.length === 0) { return; }
    pane.appendChild(mk("div", "section-label", label));
    const grid = mk("div", "kv-grid");
    keys.forEach(function (k) {
      grid.appendChild(mk("div", "kv-key", k));
      const raw = obj[k];
      const formatted = (typeof raw === "string") ? raw : JSON.stringify(raw);
      grid.appendChild(mk("div", "kv-val", formatted));
    });
    pane.appendChild(grid);
  }
  function renderRemovedDetail(kb, id) {
    const pane = byId("detail-pane");
    clear(pane);
    pane.appendChild(mk("div", "badge badge-error", "removed on disk"));
    pane.appendChild(mk("h2", "", kb + ":" + id));
    pane.appendChild(mk("p", "muted", "This entry was deleted on disk."));
  }

  function syncSelectedCards() {
    const target = state.selected ? (state.selected.kb + ":" + state.selected.id) : "";
    document.querySelectorAll(".card[data-entry-ref]").forEach(function (el) {
      setCardSelectionState(el, el.getAttribute("data-entry-ref") === target);
    });
    const activePanel = byId("tab-panel-" + state.tab);
    ensureCardTabStop(activePanel);
  }

  async function loadEntryDetail(kb, id) {
    state.selected = { kb: kb, id: id };
    syncSelectedCards();
    const pane = byId("detail-pane");
    const env = await rpc("get", { kb: kb, id: id, include_fields: true, with_meta_fields: true });
    clear(pane);
    if (!env.ok || !env.result) {
      pane.appendChild(mk("div", "err-msg", (env.error && env.error.message) || "Failed loading entry."));
      return;
    }
    const e = env.result;
    const badges = mk("div", "card-head");
    badges.appendChild(mk("span", "pill", e.entry_ref || (e.kb + ":" + e.id)));
    badges.appendChild(mk("span", "pill", e.entry_type || "note"));
    if (e.epistemic) {
      badges.appendChild(badgeForEpistemic(e.epistemic.state));
      badges.appendChild(mk("span", "pill", "verified:" + (e.epistemic.verified_anchors || 0)));
      if (e.epistemic.stale_anchors) {
        badges.appendChild(mk("span", "badge badge-stale", "stale:" + e.epistemic.stale_anchors));
      }
      if (e.epistemic.open_challenges) {
        badges.appendChild(mk("span", "badge badge-challenged", "challenges:" + e.epistemic.open_challenges));
      }
    }
    pane.appendChild(badges);
    pane.appendChild(mk("h2", "", e.title || e.id));
    pane.appendChild(mk("div", "muted", (e.path || "") + "  •  " + (e.content_hash || "")));

    appendFieldsGrid(pane, "Frontmatter Fields", e.fields);
    appendFieldsGrid(pane, "Meta Fields", e.meta_fields);
    pane.appendChild(mk("pre", "entry-body", e.body || ""));
  }

  async function loadEntriesTab() {
    const params = { include_fields: true, limit: 50 };
    const q = byId("search-input").value.trim();
    const ty = byId("type-filter").value;
    const ep = byId("epistemic-filter").value;
    if (q) { params.text = q; }
    if (state.kb) { params.kbs = [state.kb]; }
    if (ty) { params.entry_type = ty; }
    if (ep) { params.epistemic_filter = [ep]; }
    const env = await rpc("query", params);
    const box = byId("entries-list");
    keepCardFocus(box);
    clear(box);
    if (!env.ok || !env.result) {
      box.appendChild(mk("div", "err-msg", (env.error && env.error.message) || "Query failed."));
      return;
    }
    const res = env.result;
    byId("query-meta").textContent = "verdict: " + res.match_verdict + " • total: " + res.total;
    const hits = res.hits || [];
    if (hits.length === 0) {
      box.appendChild(mk("div", "muted", "No matching entries."));
      return;
    }
    hits.forEach(function (h) {
      const isSel = state.selected && state.selected.kb === h.kb && state.selected.id === h.id;
      const card = mk("div", "card" + (isSel ? " card-selected" : ""));
      card.setAttribute("data-entry-ref", h.kb + ":" + h.id);
      const head = mk("div", "card-head");
      head.appendChild(mk("span", "pill", h.entry_ref || (h.kb + ":" + h.id)));
      head.appendChild(mk("span", "pill", h.entry_type));
      head.appendChild(badgeForEpistemic(h.epistemic_state));
      card.appendChild(head);
      card.appendChild(mk("div", "card-title", h.title || h.id));
      if (h.snippet || h.summary) { card.appendChild(mk("div", "muted", h.snippet || h.summary)); }
      card.addEventListener("click", function () { loadEntryDetail(h.kb, h.id); });
      makeCardFocusable(card, h.kb, h.id, "option");
      box.appendChild(card);
    });
    ensureCardTabStop(box);
    if (!state.selected && hits[0]) { loadEntryDetail(hits[0].kb, hits[0].id); }
  }

  async function loadQueueTab() {
    const params = state.kb ? { kb: state.kb } : {};
    const env = await rpc("queue_board", params);
    const box = byId("queue-box");
    keepCardFocus(box);
    clear(box);
    if (!env.ok || !env.result) {
      box.appendChild(mk("div", "err-msg", (env.error && env.error.message) || "Queue board unavailable."));
      return;
    }
    const b = env.result;
    const summary = mk("div", "toolbar");
    summary.appendChild(mk("span", "pill", "ready: " + (b.ready_count || 0)));
    summary.appendChild(mk("span", "pill", "proposed: " + (b.proposed_count || 0)));
    summary.appendChild(mk("span", "pill", "active leases: " + ((b.active_leases || []).length)));
    box.appendChild(summary);

    const lanesObj = b.lanes || {};
    const order = (b.lane_order && b.lane_order.length) ? b.lane_order : Object.keys(lanesObj);
    if (order.length === 0) {
      box.appendChild(mk("div", "muted", "No claimable queue items in scope."));
      return;
    }
    const grid = mk("div", "lanes");
    order.forEach(function (laneName) {
      const items = lanesObj[laneName] || [];
      const col = mk("div", "lane");
      const heading = mk("h2");
      heading.appendChild(mk("span", "", laneName));
      heading.appendChild(mk("span", "pill", items.length));
      col.appendChild(heading);
      items.forEach(function (it) {
        const isSel = state.selected && state.selected.kb === it.kb && state.selected.id === it.id;
        const card = mk("div", "card" + (isSel ? " card-selected" : ""));
        card.setAttribute("data-entry-ref", it.kb + ":" + it.id);
        const head = mk("div", "card-head");
        head.appendChild(mk("span", "pill", it.id));
        if (it.priority) { head.appendChild(mk("span", "pill", it.priority)); }
        head.appendChild(badgeForEpistemic(it.epistemic_state));
        if (it.lease && it.lease.worker_id) {
          head.appendChild(mk("span", "badge badge-lease", "@" + it.lease.worker_id));
        }
        if (it.blocked) { head.appendChild(mk("span", "badge badge-warning", "blocked")); }
        if (it.parked_awaiting) { head.appendChild(mk("span", "badge badge-stale", "parked:" + it.parked_awaiting)); }
        card.appendChild(head);
        card.appendChild(mk("div", "card-title", it.title || it.id));
        card.addEventListener("click", function () { loadEntryDetail(it.kb, it.id); });
        makeCardFocusable(card, it.kb, it.id, "button");
        col.appendChild(card);
      });
      grid.appendChild(col);
    });
    box.appendChild(grid);
    ensureCardTabStop(box);
  }

  async function loadLintTab() {
    const params = state.kb ? { kb: state.kb } : {};
    const [orientEnv, lintEnv] = await Promise.all([
      rpc("orient", params),
      rpc("lint", Object.assign({ limit: 100 }, params))
    ]);
    const box = byId("lint-box");
    keepCardFocus(box);
    clear(box);
    if (orientEnv.ok && orientEnv.result) {
      const o = orientEnv.result;
      const epRow = mk("div", "toolbar");
      Object.keys(o.epistemic_counts || {}).sort().forEach(function (k) {
        epRow.appendChild(mk("span", "badge badge-" + safeToken(k), k + ": " + o.epistemic_counts[k]));
      });
      box.appendChild(epRow);
    }
    if (!lintEnv.ok || !lintEnv.result) {
      box.appendChild(mk("div", "err-msg", (lintEnv.error && lintEnv.error.message) || "Lint failed."));
      return;
    }
    const l = lintEnv.result;
    const hdr = mk("div", "toolbar");
    hdr.appendChild(mk("span", "badge " + (l.error_count ? "badge-error" : "badge-ok"), "errors: " + l.error_count));
    hdr.appendChild(mk("span", "badge " + (l.warning_count ? "badge-warning" : "badge-ok"), "warnings: " + l.warning_count));
    box.appendChild(hdr);
    const findings = l.findings || [];
    if (findings.length === 0) {
      box.appendChild(mk("div", "muted", "Clean: 0 lint findings."));
      return;
    }
    const list = mk("div", "list");
    findings.forEach(function (f) {
      const card = mk("div", "card");
      const head = mk("div", "card-head");
      head.appendChild(mk("span", "badge badge-" + safeToken(f.severity), f.severity));
      head.appendChild(mk("span", "pill", f.rule));
      if (f.kb && f.id) { head.appendChild(mk("span", "pill", f.kb + ":" + f.id)); }
      card.appendChild(head);
      card.appendChild(mk("div", "", f.message));
      if (f.path) { card.appendChild(mk("div", "muted", f.path)); }
      if (f.kb && f.id) {
        const refKey = f.kb + ":" + f.id;
        card.setAttribute("data-entry-ref", refKey);
        if (state.selected && state.selected.kb === f.kb && state.selected.id === f.id) {
          card.classList.add("card-selected");
        }
        card.addEventListener("click", function () { loadEntryDetail(f.kb, f.id); });
        makeCardFocusable(card, f.kb, f.id, "button");
      }
      list.appendChild(card);
    });
    box.appendChild(list);
    ensureCardTabStop(box);
  }

  function setTab(tab) {
    if (state.refreshTimer) { clearTimeout(state.refreshTimer); state.refreshTimer = null; }
    state.tab = tab;
    ["entries", "queue", "lint"].forEach(function (t) {
      const btn = byId("tab-btn-" + t);
      btn.classList.toggle("tab-active", t === tab);
      btn.setAttribute("aria-selected", t === tab ? "true" : "false");
      btn.setAttribute("tabindex", t === tab ? "0" : "-1");
      byId("tab-panel-" + t).classList.toggle("hidden", t !== tab);
    });
    const ws = document.querySelector(".workspace");
    if (ws) { ws.classList.toggle("queue-mode", state.tab === "queue"); }
    announce("Switched to " + tab + " view");
    refreshActiveTab();
  }

  function refreshActiveTab() {
    if (state.tab === "entries") { loadEntriesTab(); }
    else if (state.tab === "queue") { loadQueueTab(); }
    else if (state.tab === "lint") { loadLintTab(); }
  }

  async function enterApp() {
    const who = await apiGet("/api/v2/whoami");
    if (who.status !== 200 || !who.data.ok) {
      showAuth("");
      return;
    }
    const disc = await apiGet("/api/v2");
    byId("auth-view").classList.add("hidden");
    byId("app-shell").classList.remove("hidden");
    byId("lib-pill").textContent = "library: " + (who.data.library || "default");
    byId("actor-pill").textContent = "actor: " + ((who.data.principal && who.data.principal.subject) || "local");
    if (disc.status === 200 && disc.data.ok) { populateKbAndTypes(disc.data); }
    connectSse();
    const ws = document.querySelector(".workspace");
    if (ws) { ws.classList.toggle("queue-mode", state.tab === "queue"); }
    refreshActiveTab();
  }

  byId("login-form").addEventListener("submit", handleLogin);
  byId("logout-btn").addEventListener("click", handleLogout);
  byId("kb-select").addEventListener("change", function (e) { state.kb = e.target.value; refreshActiveTab(); });
  byId("search-btn").addEventListener("click", loadEntriesTab);
  byId("search-input").addEventListener("keydown", function (e) { if (e.key === "Enter") { loadEntriesTab(); } });
  byId("type-filter").addEventListener("change", loadEntriesTab);
  byId("epistemic-filter").addEventListener("change", loadEntriesTab);
  byId("tab-btn-entries").addEventListener("click", function () { setTab("entries"); });
  byId("tab-btn-queue").addEventListener("click", function () { setTab("queue"); });
  byId("tab-btn-lint").addEventListener("click", function () { setTab("lint"); });
  bindTablistKeyboard();

  checkOriginHint(200, "");
  enterApp();
})();
"#;
