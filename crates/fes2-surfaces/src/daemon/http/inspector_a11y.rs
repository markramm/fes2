//! Keyboard navigation, roving tabindex, and ARIA live-announcement helpers for the `GET /` inspector.

pub(crate) const INSPECTOR_A11Y_JS: &str = r#"
  function announce(msg) {
    const live = byId("sr-status");
    if (live) { live.textContent = String(msg || ""); }
  }

  function setCardSelectionState(card, isSel) {
    card.classList.toggle("card-selected", isSel);
    const role = card.getAttribute("role");
    if (role === "option") {
      card.setAttribute("aria-selected", isSel ? "true" : "false");
    } else {
      card.setAttribute("aria-pressed", isSel ? "true" : "false");
    }
    card.setAttribute("tabindex", isSel ? "0" : "-1");
  }

  function makeCardFocusable(card, kb, id, role) {
    const r = role || "button";
    card.setAttribute("role", r);
    card.setAttribute("data-entry-ref", kb + ":" + id);
    const isSel = Boolean(state.selected && state.selected.kb === kb && state.selected.id === id);
    setCardSelectionState(card, isSel);
    card.addEventListener("keydown", function (e) {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        loadEntryDetail(kb, id);
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Home" || e.key === "End") {
        e.preventDefault();
        moveCardFocus(card, e.key);
      } else if (e.key === "Escape") {
        e.preventDefault();
        const target = state.tab === "entries" ? byId("search-input") : byId("tab-btn-" + state.tab);
        if (target) { target.focus(); }
      }
    });
  }

  function ensureCardTabStop(container) {
    if (!container) { return; }
    const cards = Array.from(container.querySelectorAll(".card[data-entry-ref]"));
    if (cards.length === 0) { return; }
    const hasZero = cards.some(function (c) { return c.getAttribute("tabindex") === "0"; });
    if (!hasZero) { cards[0].setAttribute("tabindex", "0"); }
  }

  // Call right before a list is cleared and redrawn in the same step. A live update would
  // otherwise drop keyboard focus to the page body.
  function keepCardFocus(box) {
    const refs = function () { return Array.from(box.querySelectorAll(".card[data-entry-ref]")); };
    const before = refs();
    const idx = before.indexOf(document.activeElement);
    if (idx === -1) { return; }
    const ref = before[idx].getAttribute("data-entry-ref");
    queueMicrotask(function () {
      const cards = refs();
      if (cards.length === 0) { byId("tab-btn-" + state.tab).focus(); return; }
      // One entry can have several cards (lint findings), so prefer the nearest one.
      const same = cards.map(function (_, i) { return i; }).filter(function (i) {
        return cards[i].getAttribute("data-entry-ref") === ref;
      }).sort(function (a, b) { return Math.abs(a - idx) - Math.abs(b - idx); });
      const target = same.length ? same[0] : Math.min(idx, cards.length - 1);
      cards.forEach(function (c, i) { c.setAttribute("tabindex", i === target ? "0" : "-1"); });
      cards[target].focus();
    });
  }

  function moveCardFocus(current, key) {
    const panel = byId("tab-panel-" + state.tab);
    if (!panel) { return; }
    const cards = Array.from(panel.querySelectorAll(".card[data-entry-ref]"));
    const idx = cards.indexOf(current);
    if (idx === -1 || cards.length === 0) { return; }
    let next = idx;
    if (key === "ArrowDown") { next = (idx + 1) % cards.length; }
    else if (key === "ArrowUp") { next = (idx - 1 + cards.length) % cards.length; }
    else if (key === "Home") { next = 0; }
    else if (key === "End") { next = cards.length - 1; }
    cards.forEach(function (c, i) { c.setAttribute("tabindex", i === next ? "0" : "-1"); });
    cards[next].focus();
  }

  function bindTablistKeyboard() {
    const tabs = ["entries", "queue", "lint"];
    tabs.forEach(function (t, idx) {
      const btn = byId("tab-btn-" + t);
      if (!btn) { return; }
      btn.addEventListener("keydown", function (e) {
        let next = -1;
        if (e.key === "ArrowRight") { next = (idx + 1) % tabs.length; }
        else if (e.key === "ArrowLeft") { next = (idx - 1 + tabs.length) % tabs.length; }
        else if (e.key === "Home") { next = 0; }
        else if (e.key === "End") { next = tabs.length - 1; }
        if (next !== -1) {
          e.preventDefault();
          const nextTab = tabs[next];
          setTab(nextTab);
          const nextBtn = byId("tab-btn-" + nextTab);
          if (nextBtn) { nextBtn.focus(); }
        }
      });
    });
  }
"#;
