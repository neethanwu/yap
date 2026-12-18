"use strict";
// One hover highlight per list, after Fluid Functionalism: a single fill that glides to the
// row nearest the pointer on the fast tier, fades in where a fresh visit starts, and never
// blinks off in the gaps between rows. A click in a gap goes to the lit row.
// The lists are named here; the pages keep rendering plain rows.

(() => {
  // [list, axis, items]. A list that scrolls keeps its fill in step (see "scroll" below).
  const LISTS = [
    [".panel .list", "y", ":scope > .voice-row"],
    [".others", "y", ":scope > .other"],
    [".bar .rows", "y", ":scope > button"],
    [".toc", "y", ":scope > a"],
    [".header .right", "x", ":scope > .link"],
    [".options", "y", ":scope > .option"],
    [".providers", "y", ":scope > .provider"],
    [".menu", "y", "button.menu-item"],
    [".tabs", "x", ":scope > .tab"],
    [".panel .segments", "x", ":scope > .segment"],
  ];
  const reduce = matchMedia("(prefers-reduced-motion: reduce)");

  let current = null; // { list, axis, items, item, rect }
  let pointer = null;

  function listAt(el) {
    if (!el?.closest) return null;
    for (const [sel, axis, items] of LISTS) {
      const list = el.closest(sel);
      if (list) return { list, axis, items };
    }
    return null;
  }

  function nearest(l, x, y) {
    let best = null;
    let far = Infinity;
    for (const item of l.list.querySelectorAll(l.items)) {
      if (item.disabled || !item.offsetParent) continue;
      const r = item.getBoundingClientRect();
      if (x >= r.left && x < r.right && y >= r.top && y < r.bottom) return item;
      const dx = x - (r.left + r.width / 2);
      const dy = y - (r.top + r.height / 2);
      const d = l.axis === "x" ? Math.abs(dx) : l.axis === "y" ? Math.abs(dy) : Math.hypot(dx, dy);
      if (d < far) { far = d; best = item; }
    }
    return best;
  }

  function fill(list) {
    let hl = list.querySelector(":scope > .fluid-hl");
    if (!hl) {
      hl = document.createElement("div");
      hl.className = "fluid-hl";
      hl.setAttribute("aria-hidden", "true");
      list.prepend(hl);
    }
    return hl;
  }

  // "glide" moves on the fast tier, "appear" fades in on the spot, "stay" just sits there
  // (the list was drawn again under a still pointer).
  function place(list, item, how) {
    const hl = fill(list);
    const lr = list.getBoundingClientRect();
    const r = item.getBoundingClientRect();
    const x = r.left - lr.left - list.clientLeft + list.scrollLeft;
    const y = r.top - lr.top - list.clientTop + list.scrollTop;
    if (how === "glide" && reduce.matches) how = "stay";
    hl.style.transition = how === "glide" ? "" : how === "appear" ? "opacity var(--fast) var(--ease)" : "none";
    hl.style.width = `${r.width}px`;
    hl.style.height = `${r.height}px`;
    hl.style.borderRadius = getComputedStyle(item).borderRadius;
    hl.style.transform = `translate(${x}px, ${y}px)`;
    if (how === "appear" && hl.style.opacity !== "1") {
      hl.style.opacity = "0";
      hl.getBoundingClientRect();
    }
    hl.style.opacity = "1";
    if (how !== "glide") requestAnimationFrame(() => requestAnimationFrame(() => (hl.style.transition = "")));
    return r;
  }

  function light(l, item, how) {
    if (current?.item === item && how !== "stay") return;
    const fresh = !current || current.list !== l.list;
    if (current) {
      current.item.classList.remove("lit");
      if (current.list !== l.list) fade(current.list);
    }
    const rect = place(l.list, item, how || (fresh ? "appear" : "glide"));
    item.classList.add("lit");
    current = { ...l, item, rect };
  }

  function fade(list) {
    const hl = list.querySelector(":scope > .fluid-hl");
    if (!hl) return;
    hl.style.transition = "opacity 60ms ease-in";
    hl.style.opacity = "0";
  }

  function clear() {
    if (!current) return;
    current.item.classList.remove("lit");
    fade(current.list);
    current = null;
  }

  function track() {
    if (!pointer) return;
    const l = listAt(document.elementFromPoint(pointer.x, pointer.y));
    const item = l && nearest(l, pointer.x, pointer.y);
    if (!item) return clear();
    light(l, item);
  }

  document.addEventListener("pointermove", (e) => {
    pointer = { x: e.clientX, y: e.clientY };
    track();
  }, { passive: true });
  document.documentElement.addEventListener("pointerleave", () => { pointer = null; clear(); });
  document.addEventListener("scroll", () => requestAnimationFrame(track), { capture: true, passive: true });

  // A page drew its rows again: keep the fill where it was if the row is where it was.
  let queued = false;
  new MutationObserver(() => {
    if (queued || !current || current.item.isConnected) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      if (!current || current.item.isConnected) return;
      const before = current.rect;
      current = null;
      if (!pointer) return;
      const l = listAt(document.elementFromPoint(pointer.x, pointer.y));
      const item = l && nearest(l, pointer.x, pointer.y);
      if (!item) return;
      const r = item.getBoundingClientRect();
      const same = Math.abs(r.top - before.top) < 1 && Math.abs(r.left - before.left) < 1;
      light(l, item, same ? "stay" : "appear");
    });
  }).observe(document.body, { childList: true, subtree: true });

  // What is lit is what a click in a gap hits.
  document.addEventListener("click", (e) => {
    if (!current || !e.isTrusted) return;
    const l = listAt(e.target);
    if (!l || l.list !== current.list) return;
    if (e.target.closest("button, a, input, select, textarea, label")) return;
    e.preventDefault();
    e.stopPropagation();
    current.item.click();
  }, true);

  // For keyboards: light a row directly, or clear.
  window.fluid = {
    light(item, how) {
      const l = listAt(item);
      if (l) light(l, item, how);
    },
    clear,
    get lit() { return current?.item?.isConnected ? current.item : null; },
  };
})();
