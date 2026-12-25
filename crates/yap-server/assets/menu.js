// The menu under the menu bar icon. The app shows this page in its own glass panel and
// listens for a few messages: size, close, settings, quit. Everything else is the API.

const root = document.getElementById("menu");
const BALL = "M37.3 32.0C37.3 23.1 30.1 16.0 21.3 16.0C12.5 16.0 5.3 23.1 5.3 32.0C5.3 40.8 12.5 48.0 21.3 48.0C30.1 48.0 37.3 40.8 37.3 32.0ZM28.0 29.1C28.7 28.2 29.9 27.9 31.0 28.3C32.0 28.7 32.7 29.8 32.7 30.9C32.6 35.1 30.3 39.0 26.6 41.1C22.9 43.3 18.4 43.3 14.7 41.3C13.7 40.8 13.1 39.7 13.3 38.5C13.5 37.4 14.3 36.5 15.4 36.3C20.3 35.4 24.7 32.8 28.0 29.1Z";
const ARC1 = "M44.4 45.5C49.3 37.1 49.3 26.8 44.4 18.4C43.6 17.0 41.7 16.5 40.3 17.4C38.8 18.2 38.3 20.0 39.2 21.5C43.0 27.9 43.0 36.0 39.2 42.4C38.3 43.9 38.8 45.7 40.3 46.6C41.7 47.4 43.6 46.9 44.4 45.5Z";
const ARC2 = "M56.5 45.0C59.6 36.6 59.6 27.3 56.5 18.9C55.9 17.3 54.2 16.5 52.6 17.1C51.1 17.7 50.3 19.4 50.8 21.0C53.5 28.1 53.5 35.8 50.8 42.9C50.3 44.5 51.1 46.2 52.6 46.8C54.2 47.4 55.9 46.6 56.5 45.0Z";

// Lucide's rounded strokes, drawn on its 24 grid and shown at 16.
const ICONS = {
  service: '<path d="M2 10v3M6 6v11M10 3v18M14 8v7M18 5v13M22 10v3"/>',
  voice: '<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M19 10v2a7 7 0 0 1-14 0v-2M12 19v3"/>',
  model: '<path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="M3.3 7L12 12l8.7-5M12 22V12"/>',
  often: '<circle cx="12" cy="12" r="9.5"/><path d="M12 7v5l3.5 2"/>',
  settings: '<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>',
  updates: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8M21 3v5h-5M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16M8 16H3v5"/>',
  quit: '<path d="M12 2v10M18.4 6.6a9 9 0 1 1-12.77.04"/>',
  lower: '<path d="M11 4.7a.7.7 0 0 0-1.2-.5L6.4 7.6A1.4 1.4 0 0 1 5.4 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.4a1.4 1.4 0 0 1 1 .4l3.4 3.4a.7.7 0 0 0 1.2-.5Z"/><path d="M16 9a5 5 0 0 1 0 6"/>',
};
// Every row of the main view carries an icon, so all labels share one edge.
const glyph = (name) => `<svg class="icon" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>`;
const CHEVRON = '<svg class="chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6L4.5 9.5"/></svg>';
const BACK = '<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M7.5 2.5L4 6L7.5 9.5"/></svg>';
const CHECK = '<svg width="10" height="10" viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8.5L6.5 11.5L12.5 4.5"/></svg>';
const CLOSE = '<svg width="10" height="10" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6"/></svg>';

const SERVICES = [
  ["elevenlabs", "ElevenLabs", "Most natural"],
  ["fish", "Fish Audio", "Strong in Chinese"],
  ["openrouter", "OpenRouter", "One key, many models"],
];
const OFTEN = [
  ["chatty", "Chatty", "Thinks out loud"],
  ["balanced", "Balanced", "Speaks when it's worth hearing"],
  ["quiet", "Quiet", "Mostly when it needs you"],
];

let s = null; // the server's state
const ui = {
  view: "main",
  speaking: null, project: null, waiting: 0,
  failed: null,
  voices: [], models: [], listsFor: null,
  asked: 0,
  updated: null, // a version whose note went by unseen
};

function tell(message) {
  window.webkit?.messageHandlers?.yap?.postMessage(JSON.stringify(message));
}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return res.json().catch(() => ({}));
}

const esc = (t) => String(t ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const provider = () => s?.provider || "elevenlabs";
const service = () => s?.services?.[provider()] || {};
const keyed = (p) => !!s?.services?.[p]?.key?.saved;
const agentsOn = () => (s?.agents || []).filter((a) => a.installed && a.connected).length;
const setUp = () => keyed(provider()) && agentsOn() > 0;

function voiceName() {
  const id = service().voice;
  return ui.voices.find((v) => v.id === id)?.name || service().voice_name || "";
}

async function fetchLists(force) {
  const p = provider();
  if (!force && ui.listsFor === p) return;
  ui.listsFor = p;
  ui.voices = []; ui.models = [];
  const [v, m] = await Promise.all([
    api("GET", `/api/voices?provider=${p}&shelf=mine`),
    api("GET", `/api/models?provider=${p}`),
  ]);
  if (ui.listsFor !== p) return;
  ui.voices = v.items || [];
  ui.models = m.items || [];
  render();
}

// ---- Views ----------------------------------------------------------------------------

function mark(speaking) {
  return `<svg class="mark${speaking ? " speaking" : ""}" width="40" height="32" viewBox="5 14 54 36" aria-hidden="true">
    <path class="ball" d="${BALL}"/><path class="arc1" d="${ARC1}"/><path class="arc2" d="${ARC2}"/></svg>`;
}

// One line on where an update stands. Work in progress always shows; the outcome of a
// check only right after someone asked.
function updateText(u, asked) {
  switch (u?.status) {
    case "downloading": case "ready": return `Updating to ${u.version}…`;
    case "installing": return "Restarting…";
    case "available": return `${u.version} is out`;
    case "checking": return asked ? "Checking…" : "";
    case "up_to_date": return asked ? "Up to date" : "";
    case "failed": return asked ? "Couldn't check" : "";
    default: return "";
  }
}

function status() {
  if (ui.speaking) {
    const more = ui.waiting ? ` · ${ui.waiting} more waiting` : "";
    return `<section class="status speaking">
      <span class="badge">${mark(true)}</span>
      <span class="what"><b>${esc(ui.speaking)}</b><small>${esc(ui.project || "Speaking")}${more}</small></span>
      <button class="stop" data-do="stop"><i></i>Stop</button>
    </section>`;
  }
  const sound = s?.sound !== false;
  let title = "Ready", sub = `${agentsOn()} agent${agentsOn() === 1 ? "" : "s"} can speak`, trouble = false;
  if (!sound) { title = "Sound off"; sub = "Agents stay quiet"; }
  else if (s?.settings_error) { title = "Settings need a look"; sub = "Open settings to fix them"; trouble = true; }
  else if (service().key?.check?.works === false) { title = "Key doesn't work"; sub = `${name(provider())} turned it down`; trouble = true; }
  else if (ui.failed) { title = "Last line didn't play"; sub = ui.failed; trouble = true; }
  else if (!keyed(provider())) { title = "No key yet"; sub = `Add a ${name(provider())} key to start`; }
  else if (!agentsOn()) { title = "No agents on"; sub = "Turn one on in settings"; }
  return `<section class="status${!sound ? " silent" : trouble ? " trouble" : " on"}">
    <span class="badge">${mark(false)}</span>
    <span class="what"><b>${esc(title)}</b><small>${esc(sub)}</small></span>
    <button class="toggle" role="switch" aria-checked="${sound}" aria-label="Sound" title="Sound" data-do="sound"><i></i></button>
  </section>`;
}

function name(p) {
  return SERVICES.find(([id]) => id === p)?.[1] || p;
}

function row(icon, label, detail, to) {
  return `<button class="row" data-go="${to}">
    <svg class="icon" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">${ICONS[icon]}</svg>
    <span class="label">${label}</span><span class="aside">${esc(detail)}</span>${CHEVRON}</button>`;
}

function main() {
  const often = OFTEN.find(([id]) => id === s?.how_often)?.[1] || "Balanced";
  const allSet = setUp() && !s?.all_set_shown && !ui.speaking
    ? `<section class="note"><span><b>You're all set</b><small>New agent sessions will speak. Restart open ones to hear them.</small></span>
        <button class="x" data-do="all-set" aria-label="Dismiss">${CLOSE}</button></section>`
    : "";
  const said = updateText(s?.update, ui.asked);
  // While yap updates, that is the row: there is nothing left to check for.
  const busy = ["downloading", "ready", "installing"].includes(s?.update?.status);
  const updates = said && !busy ? `<span class="aside">${esc(said)}</span>`
    : ui.updated ? `<span class="aside news">Updated to ${esc(ui.updated)}</span>` : "";
  return `${allSet}${status()}
    <nav class="rows">
      ${row("service", "Speech service", name(provider()), "service")}
      ${row("voice", "Voice", voiceName() || "Pick one", "voice")}
      ${row("model", "Model", service().model_name || "", "model")}
      ${row("often", "How often", often, "often")}
      <button class="row" role="switch" aria-checked="${!!s?.lower_others}" data-do="lower">
        <svg class="icon" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">${ICONS.lower}</svg>
        <span class="label">Lower other sounds</span><span class="toggle"><i></i></span></button>
    </nav>
    <hr>
    <nav class="rows">
      <button class="row plain" data-do="settings">${glyph("settings")}<span class="label">Open settings…</span></button>
      <button class="row plain" data-do="updates">${glyph("updates")}<span class="label">${busy ? esc(said) : "Check for updates"}</span>${busy ? "" : updates || `<kbd>${esc(s?.version || "")}</kbd>`}</button>
      <button class="row plain" data-do="quit">${glyph("quit")}<span class="label">Quit yap</span></button>
    </nav>`;
}

function sub(title, options, empty = "") {
  return `<header class="back"><button class="back-button" data-go="main" aria-label="Back">${BACK}</button><b>${title}</b></header>
    <nav class="rows choices">${options.join("") || empty}</nav>`;
}

function option({ on, title, note, dim, action, extra = "" }) {
  return `<button class="choice${on ? " on" : ""}${dim ? " dim" : ""}" ${action}>
    <span class="what"><span class="title">${esc(title)}</span>${note ? `<small>${esc(note)}</small>` : ""}</span>
    ${on ? `<span class="tick">${CHECK}</span>` : extra}</button>`;
}

function services() {
  return sub("Speech service", SERVICES.map(([id, title, note]) => keyed(id)
    ? option({ on: id === provider(), title, note, action: `data-do="provider" data-id="${id}"` })
    : option({ title, note, dim: true, action: `data-do="add-key" data-id="${id}"`, extra: '<span class="pill">Add a key</span>' })));
}

function voices() {
  const id = service().voice;
  const list = ui.voices.slice(0, 30).map((v, i) => option({
    on: v.id === id, title: v.name, note: [v.gender, v.accent].filter(Boolean).join(" · "), action: `data-do="voice" data-i="${i}"`,
  }));
  return sub("Voice", list, `<p class="empty">No saved voices yet. Voices you save in settings show up here.</p>`) +
    `<hr><nav class="rows"><button class="row plain" data-do="all-voices"><span class="label">All voices…</span>${CHEVRON}</button></nav>`;
}

function models() {
  const id = service().model;
  return sub("Model", ui.models.slice(0, 30).map((m, i) => option({
    on: m.id === id, title: m.name,
    note: m.new ? "Not tried with yap yet" : (m.note || "").split(" · ")[0],
    action: `data-do="model" data-i="${i}"`,
  })), `<p class="empty">Loading models…</p>`);
}

function often() {
  return sub("How often", OFTEN.map(([id, title, note]) => option({
    on: id === (s?.how_often || "balanced"), title, note, action: `data-do="often" data-id="${id}"`,
  })));
}

const VIEWS = { main, service: services, voice: voices, model: models, often };
const reduce = matchMedia("(prefers-reduced-motion: reduce)");
let view = null;
let settle = 0; // while a switch slides, hold redraws until it lands
let held = null;

/** Draw the current view. `dir` 1 goes a level down, -1 comes back up: the next view
 *  slides in on the moderate tier while the last one fades out on its exit tween, and the
 *  panel's height follows over the same 160 ms. */
function render(dir = 0) {
  if (!s) return;
  const wait = settle - Date.now();
  if (!dir && wait > 0) {
    clearTimeout(held);
    held = setTimeout(render, wait);
    return;
  }
  const html = (VIEWS[ui.view] || main)();
  root.dataset.view = ui.view;
  if (dir && view) {
    const old = view;
    old.classList.add("leaving");
    old.animate(
      [{ opacity: 1, transform: "none" }, { opacity: 0, transform: slide(-dir) }],
      { duration: 120, easing: "cubic-bezier(0.4, 0, 1, 1)", fill: "forwards" },
    ).finished.then(() => old.remove(), () => old.remove());
    view = null;
  }
  if (!view) {
    view = document.createElement("div");
    view.className = "view";
    root.append(view);
  }
  view.innerHTML = html;
  if (dir) {
    view.animate(
      [{ opacity: 0, transform: slide(dir) }, { opacity: 1, transform: "none" }],
      { duration: 160, easing: "cubic-bezier(0.2, 0, 0, 1)" },
    );
  }
  tell({ size: Math.ceil(root.getBoundingClientRect().height) });
}
const slide = (d) => (reduce.matches ? "none" : `translateX(${d * 16}px)`);

function go(to) {
  if (to === ui.view) return;
  const dir = to === "main" ? -1 : 1;
  ui.view = to;
  render(dir);
}

// ---- Actions --------------------------------------------------------------------------

const ACTIONS = {
  stop: () => api("POST", "/api/stop", {}),
  sound: (el) => {
    // Let the switch slide first; the card catches up once it lands.
    s.sound = s.sound === false;
    el.setAttribute("aria-checked", String(s.sound));
    settle = Date.now() + 160;
    render();
    api("POST", "/api/settings", { sound: s.sound });
  },
  lower: (el) => {
    s.lower_others = !s.lower_others;
    el.setAttribute("aria-checked", String(s.lower_others));
    settle = Date.now() + 160;
    render();
    api("POST", "/api/settings", { lower_others: s.lower_others });
  },
  "all-set": () => { s.all_set_shown = true; render(); api("POST", "/api/settings", { all_set_shown: true }); },
  settings: () => tell({ settings: "" }),
  "all-voices": () => tell({ settings: "voices" }),
  "add-key": (el) => tell({ settings: `key-${el.dataset.id}` }),
  quit: () => tell({ quit: true }),
  updates: () => {
    ui.asked = Date.now();
    s.update = { status: "checking" };
    render();
    api("POST", "/api/update", {});
    // The answer arrives with the state; an "up to date" fades back to the version.
    setTimeout(() => { if (Date.now() - ui.asked >= 6000) { ui.asked = 0; render(); } }, 6000);
  },
  // Choices stay in the panel: the tick moves, nothing closes.
  provider: (el) => { s.provider = el.dataset.id; render(); api("POST", "/api/settings", { provider: el.dataset.id }); },
  voice: (el) => {
    const v = ui.voices[+el.dataset.i];
    if (!v) return;
    service().voice = v.id; service().voice_name = v.name; render();
    api("POST", "/api/voices/use", { voice: v });
  },
  model: (el) => {
    const m = ui.models[+el.dataset.i];
    if (!m) return;
    service().model = m.id; service().model_name = m.name; render();
    api("POST", "/api/settings", { model: m.id });
  },
  often: (el) => { s.how_often = el.dataset.id; render(); api("POST", "/api/settings", { how_often: el.dataset.id }); },
};

root.addEventListener("click", (e) => {
  const el = e.target.closest("[data-go], [data-do]");
  if (!el) return;
  if (el.dataset.go) { go(el.dataset.go); return; }
  ACTIONS[el.dataset.do]?.(el);
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (ui.view !== "main") go("main"); else tell({ close: true });
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    step(e.key === "ArrowDown" ? 1 : -1);
  } else if (e.key === "Enter" || e.key === " ") {
    const lit = window.fluid?.lit;
    if (lit) { e.preventDefault(); lit.click(); }
  } else if (e.key === "ArrowRight") {
    const lit = window.fluid?.lit;
    if (lit?.dataset.go) lit.click();
  } else if (e.key === "ArrowLeft") {
    if (ui.view !== "main") go("main");
  }
});

/** Arrow keys walk every row in the view, across both lists. */
function step(by) {
  const rows = [...view.querySelectorAll(".rows > button")];
  if (!rows.length) return;
  const at = rows.indexOf(window.fluid?.lit);
  const next = rows[at < 0 ? (by > 0 ? 0 : rows.length - 1) : (at + by + rows.length) % rows.length];
  window.fluid?.light(next);
  next.scrollIntoView({ block: "nearest" });
}

// The app calls this each time the panel opens, once with the version of an update note
// the user missed.
window.yapShown = (updated = null) => {
  ui.updated = updated;
  ui.view = "main";
  ui.asked = 0;
  for (const v of root.querySelectorAll(".view.leaving")) v.remove();
  window.fluid?.clear();
  render();
};

function onSpeaker(e) {
  if (e.event === "speaking") {
    ui.speaking = e.agent; ui.project = e.project; ui.waiting = e.waiting || 0; ui.failed = null;
  } else if (e.event === "queued") ui.waiting = e.waiting || 0;
  else if (e.event === "idle") { ui.speaking = null; ui.project = null; ui.waiting = 0; }
  else if (e.event === "finished" && e.outcome?.kind === "failed") ui.failed = gist(e.outcome.message);
  render();
}

/** "ElevenLabs said 401: …" → "ElevenLabs said 401". */
function gist(message = "") {
  const first = message.split(/[:\n]/)[0].trim();
  return first.length > 40 ? `${first.slice(0, 39)}…` : first;
}

function connect() {
  const events = new EventSource("/api/events");
  events.addEventListener("state", (m) => {
    s = JSON.parse(m.data);
    ui.speaking = s.speaking || null; ui.project = s.project || null; ui.waiting = s.waiting || 0;
    fetchLists(false);
    render();
  });
  events.addEventListener("speaker", (m) => onSpeaker(JSON.parse(m.data)));
  events.onerror = () => { events.close(); setTimeout(connect, 2000); };
}
connect();
