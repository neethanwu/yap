// yap settings. Plain JS, no build step. State arrives over /api/events; nothing polls.
"use strict";

// ---- Small helpers ---------------------------------------------------------------------

const $ = (id) => document.getElementById(id);

/** h("div", {class: "x", onclick}, child, "text") */
function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (v === true) el.setAttribute(k, "");
    else el.setAttribute(k, v);
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

/** An SVG from markup we wrote ourselves. */
function svg(markup) {
  const t = document.createElement("template");
  t.innerHTML = markup.trim();
  return t.content.firstChild;
}

/** Replace an element's children. */
function fill(el, ...children) {
  el.replaceChildren(...children.flat(Infinity).filter((c) => c != null && c !== false));
}

/**
 * Renders reuse the same input elements, but building the new tree moves them out of
 * the page for a moment, which drops focus. Note it before, put it back after.
 */
function keepFocus(render) {
  // Pass an anonymous function: inside a named one, its own name means the unwrapped
  // render, and event handlers built there would lose focus on every keystroke.
  return (...args) => {
    const active = document.activeElement;
    const caret = active && typeof active.selectionStart === "number"
      ? [active.selectionStart, active.selectionEnd] : null;
    render(...args);
    if (active && active !== document.body && active.isConnected && document.activeElement !== active) {
      active.focus({ preventScroll: true });
      if (caret) try { active.setSelectionRange(...caret); } catch {}
    }
  };
}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || `yap answered ${res.status}`);
  return data;
}

let toastTimer;
function toast(message) {
  document.querySelector(".toast")?.remove();
  const el = h("div", { class: "toast", role: "status" }, message);
  document.body.append(el);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.remove(), 4200);
}

function ago(secs) {
  if (secs == null || secs < 60) return "just now";
  const m = Math.round(secs / 60);
  if (m < 60) return `${m} minute${m === 1 ? "" : "s"} ago`;
  const hr = Math.round(m / 60);
  if (hr < 48) return `${hr} hour${hr === 1 ? "" : "s"} ago`;
  const d = Math.round(hr / 24);
  return `${d} days ago`;
}

const speedLabel = (s) => `${Number(s.toFixed(2))}×`;

/** Names of places and languages keep their capitals. */
const PROPER = new Set(("American British English Japanese Chinese Mandarin Cantonese Korean Australian " +
  "Canadian Irish Scottish Welsh Indian Spanish French German Italian Latin Russian Arabic African " +
  "Swedish Dutch Portuguese Brazilian Mexican Texan Southern York London").split(" "));

/** "Mature, Reassuring, Confident" → "Mature, reassuring, confident", as the design writes it. */
const tone = (d = "") =>
  d.replace(/([\s,-]+)([A-Z])([a-z]+)/g, (m, gap, a, b) => (PROPER.has(a + b) ? m : gap + a.toLowerCase() + b));

// ---- Icons -----------------------------------------------------------------------------

const icon = {
  check: (size = 16, color = "#0E1015") =>
    svg(`<svg width="${size}" height="${size}" viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8.5L6.5 11.5L12.5 4.5" fill="none" stroke="${color}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>`),
  chevron: () =>
    svg(`<svg class="open-icon" width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6L8 10L12 6" fill="none" stroke="#62666E" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>`),
  play16: () =>
    svg(`<svg class="play" width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 3.6V12.4C4 12.9 4.5 13.2 4.9 12.9L11.6 8.5C12 8.3 12 7.7 11.6 7.5L4.9 3.1C4.5 2.8 4 3.1 4 3.6Z"/></svg>`),
  playButton: () =>
    svg(`<svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><path d="M5 3.6V12.4C5 12.9 5.5 13.2 5.9 12.9L12.6 8.5C13 8.3 13 7.7 12.6 7.5L5.9 3.1C5.5 2.8 5 3.1 5 3.6Z" fill="#0E1015"/></svg>`),
  play20: () =>
    svg(`<svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true"><path d="M6 4.6V15.4C6 16 6.6 16.3 7.1 16L15.4 10.6C15.9 10.3 15.9 9.7 15.4 9.4L7.1 4C6.6 3.7 6 4 6 4.6Z"/></svg>`),
  stop: () =>
    svg(`<svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><rect x="4" y="4" width="8" height="8" rx="1.5" fill="#0E1015"/></svg>`),
  refresh: () =>
    svg(`<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M10 6A4 4 0 1 1 8.8 3.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M9.2 1.2V3.6H6.8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>`),
  search: () =>
    svg(`<svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.5" fill="none" stroke="#62666E" stroke-width="1.6"/><path d="M10.5 10.5L13.5 13.5" stroke="#62666E" stroke-width="1.6" stroke-linecap="round"/></svg>`),
  copy: () =>
    svg(`<svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="8" width="13" height="13" rx="3"/><path d="M4 16c-1.1 0-2-.9-2-2V5c0-1.1.9-2 2-2h9c1.1 0 2 .9 2 2"/></svg>`),
  tick: () =>
    svg(`<svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12L9 17L20 6"/></svg>`),
  x: () =>
    svg(`<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M3.5 3.5l5 5M8.5 3.5l-5 5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>`),
  close: () =>
    svg(`<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true"><path d="M3 3L11 11M11 3L3 11" stroke="#0E1015" stroke-width="1.6" stroke-linecap="round"/></svg>`),
  /** The speaking ball with its arcs. */
  live: (w, h, ball, arc) =>
    svg(`<svg class="live-mark" width="${w}" height="${h}" viewBox="4 10 56 44" aria-hidden="true"><path d="M37.3 32.0C37.3 23.1 30.1 16.0 21.3 16.0C12.5 16.0 5.3 23.1 5.3 32.0C5.3 40.8 12.5 48.0 21.3 48.0C30.1 48.0 37.3 40.8 37.3 32.0ZM28.0 29.1C28.7 28.2 29.9 27.9 31.0 28.3C32.0 28.7 32.7 29.8 32.7 30.9C32.6 35.1 30.3 39.0 26.6 41.1C22.9 43.3 18.4 43.3 14.7 41.3C13.7 40.8 13.1 39.7 13.3 38.5C13.5 37.4 14.3 36.5 15.4 36.3C20.3 35.4 24.7 32.8 28.0 29.1Z" fill="${ball}"/><path class="arc1" d="M44.4 45.5C49.3 37.1 49.3 26.8 44.4 18.4C43.6 17.0 41.7 16.5 40.3 17.4C38.8 18.2 38.3 20.0 39.2 21.5C43.0 27.9 43.0 36.0 39.2 42.4C38.3 43.9 38.8 45.7 40.3 46.6C41.7 47.4 43.6 46.9 44.4 45.5Z" fill="${ball}"/><path class="arc2" d="M56.5 45.0C59.6 36.6 59.6 27.3 56.5 18.9C55.9 17.3 54.2 16.5 52.6 17.1C51.1 17.7 50.3 19.4 50.8 21.0C53.5 28.1 53.5 35.8 50.8 42.9C50.3 44.5 51.1 46.2 52.6 46.8C54.2 47.4 55.9 46.6 56.5 45.0Z" fill="${arc}"/></svg>`),
};

const agentIcons = {
  claude: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="m4.714 15.956 4.717-2.647.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.696-.0729-2.337-.0971-2.265-.1214-.5707-.1215-.5343-.7042.055-.3522.48-.3218.686.061 1.518.1032 2.277.1578 1.651.0972 2.447.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.836l-2.55-1.688-1.336-.9714-.7225-.4918-.3643-.4614-.1578-1.008.6557-.7225.88.607.225.607.893.686 1.906 1.475 2.489 1.834.3643.303.1457-.1032.018-.0728-.164-.2733-1.354-2.447-1.445-2.489-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.134 6.7 0l.9957.134.419.364.6192 1.415 1.002 2.228 1.554 3.03.4553.899.2429.832.091.255h.1579v-.1457l.1275-1.706.237-2.095.2307-2.696.0789-.7589.376-.9107.747-.4918.583.2793.48.686-.668.443-.2853 1.852-.5586 2.902-.3643 1.943h.2125l.2429-.2429.983-1.305 1.651-2.064.7286-.8196.85-.9046.546-.4311h1.032l.759 1.129-.34 1.166-1.063 1.348-.8804 1.141-1.263 1.7-.7893 1.36.073.1093.188-.0183 2.853-.607 1.542-.2794 1.84-.3157.832.3886.91.395-.3278.807-1.967.486-2.307.4614-3.436.8136-.425.03.486.061 1.548.1457.662.0364h1.621l3.018.2247.789.522.474.6376-.79.486-1.214.6193-1.639-.3886-3.825-.9107-1.311-.3279h-.1822v.1093l1.093 1.069 2.003 1.809 2.507 2.331.1275.577-.3218.455-.34-.0486-2.204-1.657-.85-.7468-1.925-1.621h-.1275v.17l.4432.65 2.344 3.521.1214 1.081-.17.352-.6071.212-.6679-.1214-1.372-1.925L14.38 17.959l-1.141-1.943-.1397.079-.674 7.255-.3156.37-.7286.279-.6071-.4614-.3218-.7468.322-1.475.3886-1.925.3157-1.53.285-1.9.17-.6314-.0121-.0425-.1397.018-1.433 1.967-2.18 2.945-1.724 1.846-.4128.164-.7164-.3704.067-.6618.401-.5889 2.386-3.036 1.439-1.882.929-1.087-.0062-.1579h-.0546l-6.338 4.116-1.129.1457-.4857-.4554.061-.7467.231-.2429 1.906-1.311Z"/></svg>`,
  codex: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M22.282 9.821a5.985 5.985 0 0 0-.5157-4.911 6.046 6.046 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.182a5.985 5.985 0 0 0-3.998 2.9 6.046 6.046 0 0 0 .7427 7.097 5.98 5.98 0 0 0 .511 4.911 6.051 6.051 0 0 0 6.515 2.9A5.985 5.985 0 0 0 13.26 24a6.056 6.056 0 0 0 5.772-4.206 5.989 5.989 0 0 0 3.998-2.9 6.056 6.056 0 0 0-.7475-7.073zm-9.022 12.608a4.476 4.476 0 0 1-2.876-1.041l.1419-.0804 4.778-2.758a.7948.795 0 0 0 .3927-.6813v-6.737l2.02 1.169a.071.071 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.495 4.494zm-9.661-4.125a4.471 4.471 0 0 1-.5346-3.014l.142.085 4.783 2.758a.7712.771 0 0 0 .7806 0l5.843-3.369v2.332a.804.08 0 0 1-.332.062L9.74 19.95a4.499 4.499 0 0 1-6.141-1.646zM2.341 7.896a4.485 4.485 0 0 1 2.365-1.973V11.6a.7664.766 0 0 0 .3879.677l5.814 3.354-2.02 1.169a.757.076 0 0 1-.071 0l-4.83-2.787A4.504 4.504 0 0 1 2.341 7.872zm16.596 3.856L13.104 8.364 15.119 7.2a.757.076 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.6765 8.104v-5.677a.79.79 0 0 0-.407-.667zm2.011-3.023l-.142-.0852-4.774-2.782a.7759.776 0 0 0-.7854 0L9.409 9.23V6.897a.662.066 0 0 1 .0284-.0615l4.83-2.787a4.499 4.499 0 0 1 6.68 4.66zM8.306 12.863l-2.02-1.164a.804.08 0 0 1-.038-.0567V6.074a4.499 4.499 0 0 1 7.376-3.454l-.142.081L8.704 5.459a.7948.795 0 0 0-.3927.681zm1.098-2.365l2.602-1.5 2.607 1.5v2.999l-2.597 1.5-2.607-1.5Z"/></svg>`,
  cursor: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M11.503.131 1.891 5.678a.84.84 0 0 0-.42.726v11.188c0 .3.162.575.42.724l9.609 5.55a1 1 0 0 0 .998 0l9.61-5.55a.84.84 0 0 0 .42-.724V6.404a.84.84 0 0 0-.42-.726L12.497.131a1.01 1.01 0 0 0-.996 0M2.657 6.338h18.55c.263 0 .43.287.297.515L12.23 22.918c-.062.107-.229.064-.229-.06V12.335a.59.59 0 0 0-.295-.51l-9.11-5.257c-.109-.063-.064-.23.061-.23"/></svg>`,
  copilot: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M23.922 16.997C23.061 18.492 18.063 22.020 12 22.020 5.937 22.020.939 18.492.078 16.997A.641.641 0 0 1 0 16.741v-2.869a.883.883 0 0 1 .053-.22c.372-.935 1.347-2.292 2.605-2.656.167-.429.414-1.055.644-1.517a10.098 10.098 0 0 1-.052-1.086c0-1.331.282-2.499 1.132-3.368.397-.406.89-.717 1.474-.952C7.255 2.937 9.248 1.980 11.978 1.980c2.731 0 4.767.957 6.166 2.093.584.235 1.077.546 1.474.952.85.869 1.132 2.037 1.132 3.368 0 .368-.014.733-.052 1.086.23.462.477 1.088.644 1.517 1.258.364 2.233 1.721 2.605 2.656a.841.841 0 0 1 .053.22v2.869a.641.641 0 0 1-.078.256Zm-11.750-5.992h-.344a4.359 4.359 0 0 1-.355.508c-.770.947-1.918 1.492-3.508 1.492-1.725 0-2.989-.359-3.782-1.259a2.137 2.137 0 0 1-.085-.104L4 11.746v6.585c1.435.779 4.514 2.179 8 2.179 3.486 0 6.565-1.400 8-2.179v-6.585l-.098-.104s-.033.045-.085.104c-.793.900-2.057 1.259-3.782 1.259-1.590 0-2.738-.545-3.508-1.492a4.359 4.359 0 0 1-.355-.508Zm2.328 3.250c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Zm-5 0c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Z"/></svg>`,
  gemini: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M11.04 19.32Q12 21.51 12 24q0-2.490.93-4.680.96-2.190 2.580-3.810t3.810-2.550Q21.510 12 24 12q-2.490 0-4.680-.930a12.300 12.300 0 0 1-3.810-2.580 12.300 12.300 0 0 1-2.580-3.810Q12 2.490 12 0q0 2.490-.960 4.680-.930 2.190-2.550 3.810a12.300 12.300 0 0 1-3.810 2.580Q2.490 12 0 12q2.490 0 4.680.960 2.190.930 3.810 2.550t2.550 3.810"/></svg>`,
  grok: `<svg width="18" height="18" viewBox="0 0 24 24" fill-rule="evenodd"><path fill="currentColor" d="M9.27 15.29l7.978-5.897c.391-.29.95-.177 1.137.272.98 2.369.542 5.215-1.41 7.169-1.951 1.954-4.667 2.382-7.149 1.406l-2.711 1.257c3.889 2.661 8.611 2.003 11.562-.953 2.341-2.344 3.066-5.539 2.388-8.42l.006.007c-.983-4.232.242-5.924 2.75-9.383.06-.082.12-.164.179-.248l-3.301 3.305v-.01L9.267 15.292M7.623 16.723c-2.792-2.67-2.31-6.801.071-9.184 1.761-1.763 4.647-2.483 7.166-1.425l2.705-1.25a7.808 7.808 0 00-1.829-1A8.975 8.975 0 005.984 5.83c-2.533 2.536-3.33 6.436-1.962 9.764 1.022 2.487-.653 4.246-2.34 6.022-.599.63-1.199 1.259-1.682 1.925l7.62-6.815"/></svg>`,
  antigravity: `<svg width="18" height="18" viewBox="0 0 24 24" fill-rule="evenodd"><path fill="currentColor" d="M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"/></svg>`,
  kiro: `<svg width="18" height="18" viewBox="0 0 24 24" fill-rule="evenodd"><path fill="currentColor" d="M4.594 6.677C6.67-2.226 18.746-2.211 21.16 6.632c.353 1.297 1.725 7.582-1.673 13.747-1.545 2.797-5.841 5.49-6.99 1.883C8.6 25.477 3.315 24.1 5.789 18.609l-.318.143c-3.57 1.305-3.863-1.208-3.173-2.513.45-.84.727-1.335.937-1.897.353-.975.458-1.568.593-2.498.27-1.837.277-3.607.765-5.167zm8.37.01a.92.92 0 00-.81.428c-.217.323-.33.825-.33 1.462 0 .705.15 1.89 1.14 1.89h.008c.757 0 1.214-.705 1.214-1.89 0-.622-.127-1.125-.367-1.455a1.014 1.014 0 00-.855-.435zm4.08 0a.92.92 0 00-.81.428c-.217.323-.33.825-.33 1.462 0 .705.15 1.89 1.14 1.89h.008c.757 0 1.215-.705 1.215-1.89 0-.622-.128-1.125-.368-1.455a1.014 1.014 0 00-.855-.435z"/></svg>`,
  amp: `<svg width="18" height="18" viewBox="0 0 24 24" fill-rule="evenodd"><path fill="currentColor" d="M15.087 23.18L12.03 24l-2.097-7.823-5.738 5.738-2.251-2.251 5.718-5.719-7.769-2.082.82-3.057 11.294 3.08 3.08 11.295z"/><path fill="currentColor" d="M19.505 18.762l-3.057.82-2.564-9.573-9.572-2.564.819-3.057 11.295 3.079 3.08 11.295z"/><path fill="currentColor" d="M23.893 14.374l-3.057.82-2.565-9.572L8.7 3.057 9.52 0l11.295 3.08 3.079 11.294z"/></svg>`,
  windsurf: `<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M23.55 5.067c-1.204-.002-2.181.973-2.181 2.176v4.868c0 .972-.8035 1.759-1.76 1.759-.568 0-1.135-.286-1.472-.7659l-4.971-7.1c-.4125-.5896-1.084-.941-1.81-.941-1.133 0-2.153.9635-2.153 2.153v4.896c0 .972-.7969 1.759-1.76 1.759-.57 0-1.136-.286-1.473-.7658L.4076 5.16C.2822 4.98 0 5.069 0 5.288v4.245c0 .2147.066.4228.188.599l5.475 7.818c.3234.462.801.8052 1.351.9298 1.377.313 2.645-.747 2.645-2.098v-4.893c0-.972.788-1.759 1.76-1.759h.003a1.798 1.798 0 0 1 1.472.7658l4.972 7.099c.4135.591 1.05.941 1.809.941 1.159 0 2.151-.9645 2.151-2.153v-4.895c0-.972.788-1.759 1.76-1.759h.194a.22.22 0 0 0 .2204-.2202v-4.622a.22.22 0 0 0-.2203-.2203Z"/></svg>`,
};

/** How the page lists agents: order, what each covers, and its mark. */
const AGENTS = [
  ["claude-code", "CLI, desktop, IDE", "claude"],
  ["codex", "CLI, app, IDE", "codex"],
  ["cursor", "Editor, CLI", "cursor"],
  ["copilot", "VS Code, CLI", "copilot"],
  ["gemini", "", "gemini"],
  ["grok", "", "grok"],
  ["claude-desktop", "Chat and Cowork", "claude"],
  ["antigravity", "", "antigravity"],
  ["kiro", "", "kiro"],
  ["windsurf", "", "windsurf"],
  ["amp", "", "amp"],
];

const PROVIDERS = {
  elevenlabs: { what: "Most natural", keys: "https://elevenlabs.io/app/settings/api-keys" },
  fish: { what: "Strong in Chinese", keys: "https://fish.audio/app/api-keys/" },
  openrouter: { what: "One key, many models", keys: "https://openrouter.ai/settings/keys" },
};
const PROVIDER_ORDER = ["elevenlabs", "fish", "openrouter"];

const OFTEN = [
  ["chatty", "Chatty", "Thinks out loud", [[0, 12], [16, 8], [28, 16], [48, 8], [60, 14], [78, 10]]],
  ["balanced", "Balanced", "Speaks when it's worth hearing", [[6, 14], [38, 16], [72, 10]]],
  ["quiet", "Quiet", "Mostly when it needs you", [[50, 10]]],
];

const SPEEDS = [0.9, 1, 1.1, 1.25];
const TRY_LINE = "Done. The tests pass, and I left one question in the PR.";

// ---- State -----------------------------------------------------------------------------

let state = null;
/** The voice, as the speaker events tell it. Never carries what was said. */
const live = { speaking: null, project: null, waiting: 0, id: null };
/** Lines this page asked for, to hear a voice: id → voice id, or "" for "Say it". */
const previews = new Map();
/**
 * Lines asked for whose id hasn't come back yet. The speaker can announce a line
 * before the request that asked for it returns, so its event claims the oldest.
 */
const asked = [];

/** Note a preview's id, from whichever arrives first: the reply or the event. */
function claim(id, voice) {
  if (previews.has(id)) return;
  const i = asked.indexOf(voice);
  if (i >= 0) asked.splice(i, 1);
  previews.set(id, voice);
}

// ---- Dropdowns -------------------------------------------------------------------------

/**
 * One dropdown open at a time, after Fluid Functionalism's: the popup lies over the page
 * under its trigger, its rows share one gliding hover (fluid.js), the chosen row reads
 * semibold with a check, and a pick stays on screen a beat so the check is seen moving.
 * Escape, a click elsewhere, a scroll or a resize close it.
 *
 * spec: { key, items: [{ value, label, note, group }] or a function giving them,
 *         value (or a function), onPick(value, item), onOpen(), foot(), width, align,
 *         class, label, title, disabled }
 */
const drop = { key: null, spec: null, el: null };
const valueOf = (spec) => (typeof spec.value === "function" ? spec.value() : spec.value);

function dropdown(spec, ...children) {
  const open = drop.key === spec.key;
  return h("button", {
    class: `${spec.class || ""}${open ? " open" : ""}`,
    type: "button",
    "data-drop": spec.key,
    "aria-haspopup": "menu",
    "aria-expanded": String(open),
    "aria-label": spec.label,
    title: spec.title,
    disabled: spec.disabled,
    onclick: (e) => {
      e.stopPropagation();
      if (drop.key === spec.key) closeDrop();
      else openDrop(spec, e.detail === 0);
    },
    onkeydown: (e) => {
      if (e.key === "ArrowDown" && drop.key !== spec.key) {
        e.preventDefault();
        openDrop(spec, true);
      }
    },
  }, children);
}

const dropTrigger = () => drop.key && document.querySelector(`[data-drop="${CSS.escape(drop.key)}"]`);

function openDrop(spec, byKeyboard) {
  closeDrop(true);
  drop.key = spec.key;
  drop.spec = spec;
  drop.el = h("div", { class: "menu drop", role: "menu", onclick: (e) => e.stopPropagation(), onkeydown: dropKeys });
  const t = dropTrigger();
  t?.classList.add("open");
  t?.setAttribute("aria-expanded", "true");
  spec.onOpen?.();
  drawDrop();
  document.body.append(drop.el);
  placeDrop();
  const start = drop.el.querySelector(".menu-item.on") || drop.el.querySelector(".menu-item");
  if (byKeyboard && start) {
    start.focus();
    fluid.light(start, "appear");
  }
}

/** Draw the rows again: a list that arrived, or a pick. */
function drawDrop() {
  const { spec, el } = drop;
  if (!el) return;
  const items = typeof spec.items === "function" ? spec.items() : spec.items;
  const value = valueOf(spec);
  let group;
  const rows = [];
  for (const it of items || []) {
    if (it.group && it.group !== group) {
      group = it.group;
      rows.push(h("div", { class: "menu-label" }, group));
    }
    const on = it.value === value;
    rows.push(h("button", {
      class: `menu-item${on ? " on" : ""}`,
      type: "button",
      role: "menuitemradio",
      "aria-checked": String(on),
      tabindex: "-1",
      onclick: () => pickDrop(it),
    },
      h("span", { class: "value ellipsis" }, it.label),
      it.note && h("span", { class: "note ellipsis" }, it.note),
      h("span", { class: "check" }, on && icon.check(16)),
    ));
  }
  if (!items) rows.push(h("div", { class: "menu-label" }, "Loading…"));
  fill(el, rows, spec.foot?.());
}

function placeDrop() {
  const { el, spec } = drop;
  const t = dropTrigger();
  if (!el || !t) return;
  const r = t.getBoundingClientRect();
  el.style.minWidth = `${Math.max(r.width, 180)}px`;
  if (spec.width) el.style.width = `${spec.width}px`;
  const room = innerHeight - r.bottom - 14;
  const up = room < 220 && r.top > room;
  el.style.maxHeight = `${Math.min(420, up ? r.top - 14 : room)}px`;
  const w = el.offsetWidth;
  const left = spec.align === "right" ? r.right - w : r.left;
  el.style.left = `${Math.round(Math.min(Math.max(8, left), innerWidth - w - 8))}px`;
  el.style.top = up ? `${Math.round(r.top - 6 - el.offsetHeight)}px` : `${Math.round(r.bottom + 6)}px`;
  el.classList.toggle("up", up);
}

function pickDrop(it) {
  const spec = drop.spec;
  spec.value = it.value;
  drawDrop();
  spec.onPick(it.value, it);
  setTimeout(() => drop.spec === spec && closeDrop(), 180);
}

function closeDrop(instant) {
  const { el } = drop;
  if (!el) return;
  const t = dropTrigger();
  t?.classList.remove("open");
  t?.setAttribute("aria-expanded", "false");
  if (el.contains(document.activeElement)) t?.focus({ preventScroll: true });
  drop.key = drop.spec = drop.el = null;
  if (instant) return el.remove();
  el.classList.add("closing");
  setTimeout(() => el.remove(), 60);
}

/** In a menu the lit row is the focus: arrows move both. */
function dropKeys(e) {
  const rows = [...drop.el.querySelectorAll(".menu-item")];
  const at = rows.indexOf(document.activeElement);
  let to = null;
  if (e.key === "ArrowDown") to = rows[Math.min(at + 1, rows.length - 1)];
  else if (e.key === "ArrowUp") to = rows[Math.max(at - 1, 0)];
  else if (e.key === "Home") to = rows[0];
  else if (e.key === "End") to = rows[rows.length - 1];
  else if (e.key === "Tab") closeDrop();
  if (to) {
    e.preventDefault();
    to.focus();
    fluid.light(to);
  }
}

document.addEventListener("click", () => closeDrop());
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && drop.el) {
    e.stopImmediatePropagation();
    closeDrop();
  }
}, true);
addEventListener("resize", () => closeDrop(true));
document.addEventListener("scroll", (e) => {
  if (drop.el && !drop.el.contains(e.target)) closeDrop(true);
}, true);

/** "bytedance-seed/seed-tts-3-0" → "Seed TTS 3.0": a model yap has no name for yet. */
function modelName(id) {
  const words = id.split("/").pop().split("-");
  const out = [];
  for (const w of words) {
    const prev = out[out.length - 1];
    if (/^\d+$/.test(w) && prev && /^\d+(\.\d+)*$/.test(prev)) out[out.length - 1] = `${prev}.${w}`;
    else if (/^(tts|ai|v\d.*)$/i.test(w)) out.push(/^v\d/i.test(w) ? w.toLowerCase() : w.toUpperCase());
    else out.push(w.charAt(0).toUpperCase() + w.slice(1));
  }
  return out.join(" ");
}

/** A service's models as dropdown rows: yap's own picks, then the ones not tried yet. */
function modelItems(p) {
  const listed = ui.models[p];
  if (!listed) return null;
  return listed.items.map((m) => m.new
    ? { value: m.id, label: modelName(m.id), note: p === "openrouter" ? m.id.split("/")[0] : null, group: "Not tried with yap yet" }
    : { value: m.id, label: m.name, note: m.note?.split(" · ")[0] });
}

const ui = {
  viewing: null, // the service shown in the detail panel
  editingKey: false,
  savingKey: false,
  keyMessage: null, // { text, problem }
  models: {}, // provider → Listed<Model>
  modelsAsked: new Set(),
  modelsLoading: false,
  mine: {}, // provider → Listed<Voice>
  busyAgents: new Set(),
  playing: null, // voice id being previewed
  tryText: TRY_LINE,
  modelVoices: {}, // OpenRouter model → its voices, for models not in use
  shortlist: {}, // provider → the ids under "Also in your library", in order
  naming: new Set(), // services whose voice name was asked for
  skill: "",
};

const panel = {
  open: false,
  p: null, // the service being browsed
  shelf: "mine",
  query: "",
  sort: "official",
  picks: {},
  selected: null, // a Voice
  speed: 1,
  library: null, // Listed<Voice> for the current query
  loading: false,
  sample: localStorage.getItem("yap.sample") || "",
};

const provider = () => state?.provider || "elevenlabs";
const service = (p = provider()) => state?.services?.[p] || {};
const hasKey = (p = provider()) => !!service(p).key?.saved;

function voiceInfo(p, id) {
  return ui.mine[p]?.items?.find((v) => v.id === id) || null;
}

// ---- Loading lists ---------------------------------------------------------------------

async function loadMine(p = provider(), fresh = false) {
  if (!hasKey(p) && p !== "openrouter") return;
  try {
    ui.mine[p] = await api("GET", `/api/voices?provider=${p}&shelf=mine${fresh ? "&fresh=true" : ""}`);
  } catch (e) {
    ui.mine[p] = { items: ui.mine[p]?.items || [], source: "offline", error: e.message };
  }
  renderVoice();
  if (panel.open) renderPanel();
  // The saved list shows at once; the user may have added voices since, so ask again.
  if (!fresh && ui.mine[p].source === "cached") loadMine(p, true);
}

async function loadModels(p, fresh = false) {
  ui.modelsLoading = true;
  renderDetail();
  try {
    ui.models[p] = await api("GET", `/api/models?provider=${p}${fresh ? "&fresh=true" : ""}`);
  } catch (e) {
    toast(e.message);
  }
  ui.modelsLoading = false;
  renderDetail();
  drawDrop();
}

// The skill is hard-wrapped for terminals. Here the column decides: join each wrapped
// line back onto its paragraph or list item, and let the browser wrap.
function unwrap(text) {
  const out = [];
  for (const line of text.split("\n")) {
    const prev = out[out.length - 1];
    const starts = /^\s*$|^#|^\s*[-*] |^\s*\d+\. |^```/.test(line);
    if (prev && prev.trim() && !prev.startsWith("#") && !starts) {
      out[out.length - 1] = `${prev} ${line.trim()}`;
    } else {
      out.push(line);
    }
  }
  return out.join("\n");
}

async function loadSkill() {
  try {
    ui.skill = (await api("GET", "/api/skill")).skill;
    $("skill").textContent = unwrap(ui.skill);
  } catch {}
}



// ---- Voice card ------------------------------------------------------------------------

/** An agent is speaking, not a preview from this page. */
function nowSpeaking() {
  return live.speaking && !previews.has(live.id);
}

/** "Say it" is playing the line in the box. */
const sayingIt = () => live.speaking && previews.get(live.id) === "";

const renderVoice = keepFocus(function () {
  if (!state) return;
  const el = $("voice");
  const p = provider();
  const s = service(p);
  const firstRun = !hasKey(p) || !s.voice;

  const top = h("div", { class: "top" },
    h("div", { class: "card-title" }, "Voice"),
    h("button", { class: "chip", type: "button", disabled: !hasKey(p), onclick: () => openPanel() }, "All voices"),
  );

  let body;
  if (firstRun) {
    const agentsOn = (state.agents || []).some((a) => a.connected);
    const steps = [
      ["Paste a speech service key", hasKey(p)],
      ["Pick a voice", hasKey(p) && !!s.voice],
      ["Turn on the agents you use", agentsOn],
    ];
    const now = steps.findIndex(([, done]) => !done);
    body = h("div", { class: "body-row" },
      h("div", { class: "current welcome" },
        h("div", {},
          h("div", { class: "voice-name" }, "No voice yet"),
          h("div", { class: "voice-about" }, hasKey(p)
            ? "Now pick a voice. Press play on any of them to hear it."
            : "Add a key for a speech service below, then pick a voice here."),
        ),
        h("div", { class: "steps" }, steps.map(([label, done], i) =>
          h("div", { class: `step${i === now ? " now" : done ? " done" : ""}` },
            h("div", { class: "dot" }, done ? icon.check(12, "#fff") : String(i + 1)),
            label),
        )),
      ),
      icon.live(200, 157, "#FFFFFF3D", "#FFFFFF1F"),
    );
    body.lastChild.classList.add("welcome-mark");
    body.lastChild.classList.remove("live-mark");
  } else {
    const info = voiceInfo(p, s.voice);
    // A voice chosen without its name (from the command line): ask the service once.
    if (!info && !s.voice_name && s.voice && !ui.naming.has(p)) {
      ui.naming.add(p);
      api("POST", "/api/voices/name", { provider: p }).catch(() => {});
    }
    const about = info ? [tone(info.description), info.accent].filter(Boolean).join(" · ") : "";
    const others = shortlist(p, s.voice);
    if (!ui.models[p] && !ui.modelsAsked.has(p)) {
      ui.modelsAsked.add(p);
      loadModels(p);
    }
    body = h("div", { class: "body-row" },
      h("div", { class: "current" },
        // The service it speaks through, then the voice, then what tunes it.
        dropdown({
          key: "card-service",
          class: "service-pick",
          label: "Speech service",
          width: 280,
          items: serviceItems,
          value: p,
          onPick: pickService,
        }, s.name, icon.chevron()),
        h("div", {},
          h("div", { class: "voice-name ellipsis" }, info?.name || s.voice_name || "Your voice"),
          // Always a line here, so switching services never moves the rows below.
          h("div", { class: "voice-about ellipsis" }, about || (info ? `In your ${s.name} library` : `From ${s.name}`)),
        ),
        h("div", { class: "chips" },
          dropdown({
            key: "card-model",
            class: "chip tune",
            label: "Model",
            width: 300,
            items: () => modelItems(p),
            value: s.model,
            onPick: (model) => change({ service: p, model }),
          }, h("span", { class: "what" }, "Model"), h("span", { class: "ellipsis" }, s.model_name || modelName(s.model || "")), icon.chevron()),
          dropdown({
            key: "card-speed",
            class: "chip tune",
            label: "Speed",
            items: SPEEDS.map((sp) => ({ value: sp, label: speedLabel(sp), note: sp === 1 ? "As recorded" : null })),
            value: state.speed,
            onPick: (speed) => change({ speed }),
          }, h("span", { class: "what" }, "Speed"), speedLabel(state.speed), icon.chevron()),
        ),
      ),
      others.length > 0 && h("div", { class: "others" },
        h("div", { class: "label" }, "Also in your library"),
        // The row picks the voice; the play mark at its start plays it.
        others.map((v) => h("div", { class: `other${ui.playing === v.id ? " playing" : ""}` },
          h("button", { class: "hear", type: "button", "aria-label": `Hear ${v.name}`, onclick: () => preview(v) },
            ui.playing === v.id ? icon.live(16, 13, "#fff", "#FFFFFF80") : icon.play16()),
          h("button", { class: "choose", type: "button", "aria-label": `Use ${v.name}`, onclick: () => useOther(v) },
            h("span", { class: "name ellipsis" }, v.name),
            h("span", { class: "about ellipsis" }, short(tone(v.description))),
          ),
        )),
      ),
    );
  }

  let bottom;
  if (nowSpeaking()) {
    const who = [live.speaking, live.project].filter(Boolean).join(" · ");
    const waiting = live.waiting ? ` · ${live.waiting} waiting` : "";
    bottom = h("div", { class: "try" },
      h("div", { class: "now-text" }, icon.live(20, 16, "#fff", "#FFFFFF80"),
        h("span", { class: "ellipsis" }, `${who} is speaking${waiting}`)),
      h("button", { class: "button-light", type: "button", onclick: stop }, icon.stop(), "Stop"),
    );
  } else {
    ui.tryInput ||= h("input", {
      type: "text",
      "aria-label": "A line to hear in this voice",
      placeholder: TRY_LINE,
      oninput: (e) => (ui.tryText = e.target.value),
      onkeydown: (e) => e.key === "Enter" && sayIt(),
    });
    if (document.activeElement !== ui.tryInput) ui.tryInput.value = ui.tryText;
    // While the line plays it stays in the box, and the button stops it.
    bottom = h("div", { class: `try${firstRun ? " off" : ""}` },
      ui.tryInput,
      sayingIt()
        ? h("button", { class: "button-light", type: "button", onclick: stop }, icon.stop(), "Stop")
        : h("button", { class: "button-light", type: "button", onclick: sayIt }, icon.playButton(), "Say it"),
    );
  }
  fill(el, top, body, bottom);
});

/** The voice card's services, each with the voice it would use. */
function serviceItems() {
  return PROVIDER_ORDER.filter((id) => state.services[id]).map((id) => {
    const s = service(id);
    return {
      value: id,
      label: s.name,
      note: !hasKey(id) ? "Add a key"
        : voiceInfo(id, s.voice)?.name || s.voice_name || (id === "openrouter" && s.voice) || (s.voice ? "" : "Pick a voice"),
    };
  });
}

function pickService(id) {
  const s = service(id);
  if (!hasKey(id)) goTo(`#key-${id}`);
  else if (!s.voice) openPanel(id);
  else if (id !== provider()) change({ provider: id });
}

/**
 * Three other voices from the account. The list keeps its order: picking one puts
 * the voice it replaces in its place, so nothing jumps under the pointer.
 */
function shortlist(p, current) {
  const items = ui.mine[p]?.items || [];
  const byId = new Map(items.map((v) => [v.id, v]));
  let ids = (ui.shortlist[p] || []).filter((id) => byId.has(id) && id !== current);
  if (ids.length < 3) {
    for (const v of items) {
      if (ids.length >= 3) break;
      if (v.id !== current && !ids.includes(v.id)) ids.push(v.id);
    }
  }
  ui.shortlist[p] = ids;
  return ids.map((id) => byId.get(id));
}

/** Switch to a voice from the short list, at the current speed. */
async function useOther(v) {
  const p = provider();
  const list = ui.shortlist[p] || [];
  const before = service(p).voice;
  // The voice in use takes the picked one's place.
  if (before && list.includes(v.id)) list[list.indexOf(v.id)] = before;
  try {
    state = await api("POST", "/api/voices/use", { provider: provider(), voice: v, speed: state.speed });
    renderAll();
  } catch (e) {
    toast(e.message);
  }
}

/** "Deep, resonant and comforting" → "Deep, resonant": short enough for a side list. */
function short(description = "") {
  const parts = description.split(/,\s*|\s+and\s+/).filter(Boolean);
  return parts.slice(0, 2).join(", ");
}

async function sayIt() {
  const text = (ui.tryText || "").trim() || TRY_LINE;
  asked.push("");
  try {
    const said = await api("POST", "/api/preview", { text });
    if (said.status === "sound_off") toast("Sound is off. Turn it on above.");
    else claim(said.id, "");
  } catch (e) {
    toast(e.message);
  }
  const i = asked.indexOf("");
  if (i >= 0) asked.splice(i, 1);
  renderVoice();
}

async function stop() {
  try { await api("POST", "/api/stop", {}); } catch (e) { toast(e.message); }
}

/** Hear a voice say the sample line (or its own hello). */
async function preview(v, p = provider()) {
  ui.playing = v.id;
  renderVoice();
  if (panel.open) renderPanel();
  asked.push(v.id);
  try {
    const said = await api("POST", "/api/preview", {
      provider: p,
      voice: v.id,
      name: v.name,
      text: panel.sample.trim() || undefined,
      speed: panel.open ? panel.speed : undefined,
    });
    if (said.status === "sound_off") {
      toast("Sound is off. Turn it on above.");
      ui.playing = null;
    } else {
      claim(said.id, v.id);
    }
  } catch (e) {
    ui.playing = null;
    toast(e.message);
  }
  const i = asked.indexOf(v.id);
  if (i >= 0) asked.splice(i, 1);
  renderVoice();
  if (panel.open) renderPanel();
}

// ---- How often -------------------------------------------------------------------------

function renderOften() {
  if (!state) return;
  $("often-hint").textContent = hasKey()
    ? "A hint, not a rule. Each agent still decides when something is worth saying."
    : "A hint, not a rule. Balanced is a good start.";
  fill($("often"), OFTEN.map(([id, name, what, marks]) => {
    const on = state.how_often === id;
    return h("button", {
      class: `option${on ? " on" : ""}`,
      type: "button",
      role: "radio",
      "aria-checked": String(on),
      onclick: () => change({ how_often: id }),
    },
      h("span", { class: "radio" }),
      h("span", { class: "words" }, h("span", { class: "name" }, name), h("span", { class: "what" }, what)),
      svg(`<svg width="88" height="12" viewBox="0 0 88 12" aria-hidden="true"><path d="M0 6H88" stroke="#D6D9DF" stroke-dasharray="2 3"/>${marks.map(([x, w]) => `<rect x="${x}" y="2" width="${w}" height="8" rx="4"/>`).join("")}</svg>`),
    );
  }));
}

// Other apps fade while yap speaks. The first time, macOS asks for permission; turning it
// on plays a short dip at once so the question comes now, not mid-sentence.
function renderLower() {
  if (!state) return;
  const on = !!state.lower_others;
  fill($("lower"),
    h("span", { class: "words" },
      h("span", { class: "name", id: "lower-title" }, "Lower other sounds while speaking"),
      h("span", { class: "what" }, on ? "Music keeps playing, quieter, while an agent talks." : "Music keeps playing, quieter. macOS asks once.")),
    h("button", {
      class: "switch",
      type: "button",
      role: "switch",
      "aria-checked": String(on),
      "aria-labelledby": "lower-title",
      onclick: () => change({ lower_others: !on }),
    }),
  );
}

async function change(patch) {
  try {
    state = await api("POST", "/api/settings", patch);
    renderAll();
  } catch (e) {
    toast(e.message);
  }
}

// ---- Agents ----------------------------------------------------------------------------

function renderAgents() {
  if (!state) return;
  const byId = new Map((state.agents || []).map((a) => [a.id, a]));
  const known = AGENTS.filter(([id]) => byId.has(id));
  // Anything new the server knows and this page doesn't, at the end.
  for (const a of state.agents || []) if (!AGENTS.some(([id]) => id === a.id)) known.push([a.id, "", a.name[0]]);
  const rows = known
    .map(([id, kinds, mark]) => ({ a: byId.get(id), kinds, mark }))
    .sort((x, y) => Number(y.a.installed) - Number(x.a.installed));

  const ready = rows.filter((r) => r.a.connected).length;
  const found = rows.filter((r) => r.a.installed).length;
  $("agents-count").textContent = ready
    ? `${ready} ready · ${found} found on this Mac`
    : `${found} found on this Mac · none on yet`;

  const half = Math.ceil(rows.length / 2);
  const column = (list) => h("div", { class: "column" }, list.map(agentRow));
  fill($("agents"), column(rows.slice(0, half)), column(rows.slice(half)));
}

function agentRow({ a, kinds, mark }) {
  const cls = a.connected ? " on" : a.installed ? "" : " absent";
  const markEl = agentIcons[mark]
    ? svg(agentIcons[mark])
    : h("span", { class: "letter" }, mark);
  let status;
  let control;
  if (!a.installed && !a.connected) {
    status = h("span", { class: "status" }, "Not on this Mac");
  } else {
    status = a.note
      ? h("span", { class: "status problem", title: a.note }, "Needs a look")
      : h("span", { class: "status" }, a.connected ? "Ready" : "Off");
    const busy = ui.busyAgents.has(a.id);
    control = h("button", {
      class: `switch${busy ? " busy" : ""}`,
      type: "button",
      role: "switch",
      "aria-checked": String(a.connected),
      "aria-label": `${a.name}: speak through yap`,
      disabled: busy,
      onclick: () => switchAgent(a, !a.connected),
    });
  }
  return h("div", { class: `agent${cls}` },
    h("div", { class: "who" },
      h("span", { class: "icon" }, markEl),
      h("span", { class: "name" }, a.name),
      kinds && h("span", { class: "kinds" }, kinds),
    ),
    status,
    control,
  );
}

async function switchAgent(a, on) {
  ui.busyAgents.add(a.id);
  // Show the switch moving at once; the server's answer settles it.
  a.connected = on;
  renderAgents();
  try {
    const done = await api("POST", `/api/agents/${a.id}`, { on });
    if (done.message) toast(done.message);
  } catch (e) {
    a.connected = !on;
    toast(e.message);
  }
  ui.busyAgents.delete(a.id);
  renderAgents();
}

// ---- Speech service --------------------------------------------------------------------

function renderProviders() {
  if (!state) return;
  const viewing = ui.viewing || provider();
  fill($("providers"), PROVIDER_ORDER.filter((p) => state.services[p]).map((p) => {
    const s = service(p);
    const inUse = p === provider();
    return h("button", {
      class: `provider${p === viewing ? " on" : ""}`,
      type: "button",
      onclick: () => viewProvider(p),
    },
      h("span", { class: "words" },
        h("span", { class: "name" }, s.name),
        h("span", { class: "what" }, PROVIDERS[p].what + (inUse ? " · in use" : "")),
      ),
      inUse ? icon.check() : h("span", { class: "state" }, s.key?.saved ? "Key saved" : "No key"),
    );
  }));
}

function viewProvider(p) {
  ui.viewing = p;
  ui.editingKey = false;
  ui.keyMessage = null;
  if (hasKey(p) && p !== provider()) change({ provider: p });
  if (!ui.models[p]) loadModels(p);
  if (!ui.mine[p]) loadMine(p);
  renderProviders();
  renderDetail();
}

const renderDetail = keepFocus(function () {
  if (!state) return;
  const p = ui.viewing || provider();
  const s = service(p);
  const key = s.key || {};
  const editing = !key.saved || ui.editingKey;

  // Key field
  let box;
  if (editing) {
    ui.keyInput ||= h("input", {
      type: "password",
      autocomplete: "off",
      spellcheck: "false",
      "aria-label": "API key",
      onkeydown: (e) => {
        if (e.key === "Enter") saveKey();
        if (e.key === "Escape" && hasKey(ui.viewing || provider())) {
          ui.editingKey = false;
          ui.keyMessage = null;
          renderDetail();
        }
      },
      onpaste: () => setTimeout(saveKey, 0),
    });
    ui.keyInput.placeholder = key.saved ? "Paste a new key" : `Paste your ${s.name} key`;
    ui.keyInput.disabled = ui.savingKey;
    box = h("label", { class: "box" },
      ui.keyInput,
      ui.savingKey
        ? h("span", { class: "note" }, "Checking…")
        : key.saved && h("button", { class: "small-button", type: "button", onclick: removeKey }, "Remove key"),
    );
  } else {
    const check = key.check;
    box = h("button", {
      class: "box",
      type: "button",
      title: "Replace this key",
      onclick: () => {
        ui.editingKey = true;
        renderDetail();
        ui.keyInput?.focus();
      },
    },
      h("span", { class: "key" }, key.masked),
      check?.works && icon.check(14),
      check?.works && h("span", { class: "note", style: "color: var(--color-ink)" }, "Works"),
      check && !check.works && h("span", { class: "note", style: "color: #c2410c" }, "Doesn't work"),
    );
  }
  const keyMessage = ui.keyMessage || (key.check && !key.check.works && !editing
    ? { text: key.check.problem || "The service turned this key down.", problem: true }
    : key.problem ? { text: key.problem, problem: true } : null);

  const keyField = h("div", { class: "field" },
    h("div", { class: "label" },
      h("span", {}, "API key"),
      h("a", { href: PROVIDERS[p].keys, target: "_blank", rel: "noopener" }, "Get a key ↗"),
    ),
    box,
    keyMessage && h("div", { class: `message${keyMessage.problem ? " problem" : ""}` }, keyMessage.text),
  );

  // Model field
  const models = ui.models[p];
  const current = models?.items?.find((m) => m.id === s.model);
  const note = current?.note?.split(" · ")[0] || "";
  const modelBox = dropdown({
    key: `detail-model-${p}`,
    class: "box",
    label: "Model",
    disabled: !key.saved,
    items: () => modelItems(p),
    value: s.model,
    onOpen: () => !ui.models[p] && loadModels(p),
    onPick: (model) => change({ service: p, model }),
    foot: () => ui.models[p] && h("div", { class: `source${ui.modelsLoading ? " loading" : ""}` },
      h("button", { type: "button", title: "Ask again", onclick: () => loadModels(p, true) },
        icon.refresh(), sourceText(ui.models[p], s.name))),
  },
    h("span", { class: "value ellipsis" }, s.model_name || modelName(s.model || "")),
    note && h("span", { class: "note" }, note),
    icon.chevron(),
  );
  const modelField = h("div", { class: "field" },
    h("div", { class: "label" }, h("span", {}, "Model")),
    modelBox,
  );

  fill($("detail"), keyField, modelField);
  if (editing && !key.saved && !ui.savingKey && document.activeElement === document.body) {
    // First run: the key is the one thing to do.
    ui.keyInput.focus({ preventScroll: true });
  }
});

function sourceText(listed, name) {
  switch (listed.source) {
    case "live": return `Live from ${name} · updated just now`;
    case "cached": return `From ${name} · updated ${ago(listed.age_secs)}`;
    case "offline": return `Offline · the list from ${ago(listed.age_secs)}`;
    default: return `yap's own list · couldn't reach ${name}`;
  }
}

async function saveKey() {
  const p = ui.viewing || provider();
  const key = ui.keyInput.value.trim();
  if (!key || ui.savingKey) return;
  ui.savingKey = true;
  ui.keyMessage = null;
  renderDetail();
  try {
    await api("PUT", `/api/keys/${p}`, { key });
    ui.keyInput.value = "";
    ui.editingKey = false;
    ui.keyMessage = null;
    // The first key, or a key for the service being looked at, puts that service in use.
    if (p !== provider()) await change({ provider: p });
    loadMine(p, true);
    loadModels(p);
  } catch (e) {
    ui.keyMessage = { text: e.message, problem: true };
  }
  ui.savingKey = false;
  renderDetail();
}

async function removeKey() {
  const p = ui.viewing || provider();
  try {
    await api("DELETE", `/api/keys/${p}`);
    ui.editingKey = false;
    delete ui.mine[p];
  } catch (e) {
    toast(e.message);
  }
}

// ---- Voice panel -----------------------------------------------------------------------
// Any service with a key can be browsed here; using a voice from another service
// switches to that service. "Yours" is the account's voices (for OpenRouter, the
// model's); "Discover" browses the service's library by order and filters, so nobody
// has to guess what to search for.

const SORTS = [["official", "Official"], ["trending", "Trending"], ["popular", "Most used"], ["newest", "Newest"]];
// [what the chip says while unset, options]
const PICKS = {
  gender: ["Gender", [["female", "Female"], ["male", "Male"], ["neutral", "Neutral"]]],
  age: ["Age", [["young", "Young"], ["middle_aged", "Middle aged"], ["old", "Old"]]],
  language: ["Language", [["en", "English"], ["zh", "Chinese"], ["ja", "Japanese"], ["ko", "Korean"],
    ["es", "Spanish"], ["fr", "French"], ["de", "German"], ["pt", "Portuguese"], ["it", "Italian"],
    ["hi", "Hindi"], ["ru", "Russian"], ["ar", "Arabic"]]],
  use_case: ["Use", [["conversational", "Conversational"], ["narration", "Narration"],
    ["characters", "Characters"], ["educational", "Educational"], ["social_media", "Social media"]]],
};
const NO_PICKS = { gender: "", age: "", language: "", use_case: "" };

/** Discover leads; OpenRouter has only the model's voices. */
const firstShelf = (p) => (p === "openrouter" ? "mine" : "library");

function openPanel(p = provider()) {
  panel.open = true;
  panel.p = p;
  panel.shelf = firstShelf(p);
  panel.query = "";
  panel.sort = "official";
  panel.picks = { ...NO_PICKS };
  panel.library = null;
  panel.model = service("openrouter").model;
  panel.speed = state.speed;
  panel.selected = voiceInfo(p, service(p).voice) || null;
  renderPanel();
  loadMine(p);
  if (panel.shelf === "library") loadLibrary();
  document.addEventListener("keydown", panelKeys);
  requestAnimationFrame(() => panel.searchInput?.focus());
}

function closePanel() {
  panel.open = false;
  document.removeEventListener("keydown", panelKeys);
  fill($("panel-root"));
}

function panelKeys(e) {
  if (e.key === "Escape") closePanel();
}

/** Browse another service. */
function browse(p) {
  if (p === panel.p) return;
  panel.p = p;
  panel.shelf = firstShelf(p);
  panel.query = "";
  panel.library = null;
  panel.selected = voiceInfo(p, service(p).voice) || null;
  if (!ui.mine[p]) loadMine(p);
  if (p === "openrouter" && !ui.models.openrouter) loadModels("openrouter");
  if (panel.shelf === "library") loadLibrary();
  renderPanel();
}

/** OpenRouter: the voices of another model, to choose both at once. */
async function showModel(model) {
  panel.model = model;
  panel.selected = null;
  renderPanel();
  if (ui.modelVoices[model]) return;
  try {
    ui.modelVoices[model] = await api("GET", `/api/voices?provider=openrouter&shelf=mine&model=${encodeURIComponent(model)}`);
  } catch (e) {
    ui.modelVoices[model] = { items: [], error: e.message };
  }
  renderPanel();
}

let searchTimer;
function onSearch(value) {
  panel.query = value;
  if (panel.shelf === "library") {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => loadLibrary(), 350);
  }
  renderPanel();
}

/** What the library is asked: the same question gets the same answer. */
function libraryAsk() {
  const ask = new URLSearchParams({ provider: panel.p, shelf: "library", sort: panel.sort });
  const q = panel.query.trim();
  if (q) ask.set("q", q);
  for (const [k, v] of Object.entries(panel.picks)) if (v) ask.set(k, v);
  return ask.toString();
}

/** Load the library's first page, or with `more` the next one. */
async function loadLibrary({ fresh = false, more = false } = {}) {
  const ask = libraryAsk();
  const page = more ? (panel.library?.page ?? 0) + 1 : 0;
  panel.loading = true;
  if (!more && panel.library?.ask !== ask) panel.library = { items: [], ask };
  renderPanel();
  try {
    const listed = await api("GET", `/api/voices?${ask}&page=${page}${fresh ? "&fresh=true" : ""}`);
    // Only the answer to the latest question counts.
    if (ask === libraryAsk()) {
      const items = more ? [...(panel.library?.items || []), ...listed.items] : listed.items;
      panel.library = { ...listed, items, ask, page, more: listed.items.length >= 30 };
    }
  } catch (e) {
    if (ask === libraryAsk()) panel.library = { items: more ? panel.library?.items || [] : [], error: e.message, ask, page };
  }
  panel.loading = false;
  renderPanel();
}

/** Your voices, narrowed by the search and the same filters the library takes. */
function shown() {
  const p = panel.p;
  if (panel.shelf === "library") return { listed: panel.library, items: panel.library?.items || [] };
  const listed = p === "openrouter" && panel.model !== service(p).model ? ui.modelVoices[panel.model] : ui.mine[p];
  const q = panel.query.trim().toLowerCase();
  const { gender, age, language, use_case } = panel.picks;
  const has = (field, want) => !want || (field || "").toLowerCase().replace(/[\s-]/g, "_").startsWith(want);
  const items = (listed?.items || []).filter((v) =>
    (!q || `${v.name} ${v.description} ${v.accent || ""} ${v.language || ""}`.toLowerCase().includes(q))
    && has(v.gender, gender) && has(v.age, age) && has(v.use_case, use_case)
    && (!language || (v.language || "").toLowerCase().includes(language)));
  return { listed, items };
}

/** 1234567 → "1.2M". */
function count(n) {
  if (n == null) return null;
  if (n >= 1e6) return `${Number((n / 1e6).toFixed(1))}M`;
  if (n >= 1e3) return `${Math.round(n / 1e3)}K`;
  return String(n);
}

/** A select that looks like a chip: it reads as set once it has a value. */
/** A filter chip. Unset, it names what it filters and opens its choices; set, it shows
 * the choice, and its × takes it off. */
function pick(name) {
  const [label, options] = PICKS[name];
  const value = panel.picks[name];
  const set = (v) => {
    panel.picks[name] = v;
    if (panel.shelf === "library") loadLibrary();
    renderPanel();
  };
  return h("span", { class: `pick${value ? " on" : ""}` },
    dropdown({
      key: `pick-${name}`,
      class: "pick-open",
      label,
      items: [{ value: "", label: `Any ${label.toLowerCase()}` }, ...options.map(([v, text]) => ({ value: v, label: text }))],
      value,
      onPick: set,
    }, options.find(([v]) => v === value)?.[1] || label, !value && icon.chevron()),
    value && h("button", { class: "pick-clear", type: "button", "aria-label": `Any ${label.toLowerCase()}`, onclick: () => set("") }, icon.x()),
  );
}

/**
 * The chosen segment's fill travels to the new choice instead of jumping (Fluid
 * Functionalism's tabs, on the moderate tier). Rows are drawn afresh each time, so the
 * last place is kept by name and the fill starts there.
 */
const pills = new Map();
const still = matchMedia("(prefers-reduced-motion: reduce)");
function slidePill(box, key) {
  if (!box) return;
  const on = box.querySelector(":scope > .on");
  if (!on) return;
  box.classList.add("slides");
  let pill = box.querySelector(":scope > .pill");
  if (!pill) box.prepend(pill = h("span", { class: "pill", "aria-hidden": "true" }));
  const to = { x: on.offsetLeft, y: on.offsetTop, w: on.offsetWidth, h: on.offsetHeight };
  const from = pills.get(key);
  pills.set(key, to);
  const put = (r) => {
    pill.style.transform = `translate(${r.x}px, ${r.y}px)`;
    pill.style.width = `${r.w}px`;
    pill.style.height = `${r.h}px`;
  };
  if (from && !still.matches && (from.x !== to.x || from.w !== to.w)) {
    pill.style.transition = "none";
    put(from);
    pill.getBoundingClientRect();
    pill.style.transition = "";
  }
  put(to);
}

/** Text that turns semibold without moving its neighbours: a hidden semibold copy
 * holds the width. */
function steady(text) {
  return h("span", { class: "steady" }, h("span", { class: "ghost", "aria-hidden": "true" }, text), h("span", {}, text));
}

function clearPicks() {
  panel.picks = { ...NO_PICKS };
  if (panel.shelf === "library") loadLibrary();
  renderPanel();
}

const renderPanel = keepFocus(function () {
  if (!panel.open || !state) return;
  const p = panel.p;
  const s = service(p);
  const mine = ui.mine[p];
  const onlyMine = p === "openrouter"; // its voices come with the model
  if (onlyMine) panel.shelf = "mine";
  const { listed, items } = shown();

  // The fields are made once and kept, so typing never redraws their boxes.
  panel.searchInput ||= h("input", {
    type: "search",
    "aria-label": "Search voices",
    oninput: (e) => onSearch(e.target.value),
  });
  panel.searchBox ||= h("label", { class: "search" }, icon.search(), panel.searchInput);
  panel.searchInput.placeholder = panel.shelf === "mine"
    ? `Search ${mine?.items?.length ?? ""} voices`.replace("  ", " ")
    : "Search, like “calm narrator”";
  if (document.activeElement !== panel.searchInput) panel.searchInput.value = panel.query;

  panel.sampleInput ||= h("input", {
    type: "text",
    "aria-label": "Test line",
    placeholder: "Leave empty and each voice says hello",
    oninput: (e) => {
      panel.sample = e.target.value;
      localStorage.setItem("yap.sample", panel.sample);
      panel.sampleReset.hidden = !panel.sample;
    },
  });
  panel.sampleReset ||= h("button", {
    class: "small-button",
    type: "button",
    onclick: () => {
      panel.sample = "";
      panel.sampleInput.value = "";
      localStorage.removeItem("yap.sample");
      panel.sampleReset.hidden = true;
    },
  }, "Clear");
  panel.sampleBox ||= h("label", { class: "sample" },
    h("span", { class: "label" }, "Test line"), panel.sampleInput, panel.sampleReset);
  panel.sampleReset.hidden = !panel.sample;
  if (document.activeElement !== panel.sampleInput) panel.sampleInput.value = panel.sample;

  const picked = Object.entries(panel.picks).filter(([, v]) => v)
    .map(([k, v]) => PICKS[k][1].find(([id]) => id === v)?.[1].toLowerCase());

  /** OpenRouter's voices come with a model: pick the model here too. */
  const modelPick = () => {
    const now = ui.models.openrouter?.items?.find((m) => m.id === panel.model);
    return dropdown({
      key: "panel-model",
      class: "box model-pick",
      label: "Model",
      items: () => modelItems("openrouter"),
      value: panel.model,
      onOpen: () => !ui.models.openrouter && loadModels("openrouter"),
      onPick: showModel,
    },
      h("span", { class: "label" }, "Model"),
      h("span", { class: "value ellipsis" }, now ? (now.new ? modelName(now.id) : now.name) : s.model_name || modelName(panel.model || "")),
      icon.chevron(),
    );
  };

  const services = h("div", { class: "segments services", role: "tablist", "aria-label": "Speech service" },
    PROVIDER_ORDER.filter((id) => state.services[id]).map((id) => {
      const keyed = hasKey(id);
      return h("button", {
        class: `segment${id === p ? " on" : ""}${keyed ? "" : " faint"}`,
        type: "button",
        role: "tab",
        "aria-selected": String(id === p),
        title: keyed ? null : `Add a ${service(id).name} key first`,
        onclick: () => (keyed ? browse(id) : (closePanel(), goTo(`#key-${id}`))),
      }, steady(service(id).name), !keyed && h("span", { class: "count" }, "Add key"));
    }));

  const shelf = (id, label, n) => h("button", {
    class: `tab${panel.shelf === id ? " on" : ""}`,
    type: "button",
    role: "tab",
    "aria-selected": String(panel.shelf === id),
    onclick: () => {
      if (panel.shelf === id) return;
      panel.shelf = id;
      panel.query = "";
      if (id === "library" && panel.library?.ask !== libraryAsk()) loadLibrary();
      renderPanel();
    },
  }, steady(label), n != null && h("span", { class: "count" }, n));

  const head = [
    h("div", { class: "card-head" },
      h("div", { class: "card-title", id: "panel-title" }, "Choose a voice"),
      h("button", { class: "close", type: "button", "aria-label": "Close", onclick: closePanel }, icon.close()),
    ),
    services,
    onlyMine
      ? modelPick()
      : h("div", { class: "shelves" },
        h("div", { class: "tabs", role: "tablist" },
          shelf("library", "Discover"),
          shelf("mine", "Yours", mine?.items?.length),
        ),
        panel.shelf === "library" && dropdown({
          key: "panel-sort",
          class: "sort",
          label: "Order",
          align: "right",
          items: SORTS.map(([id, label]) => ({ value: id, label })),
          value: panel.sort,
          onPick: (id) => {
            panel.sort = id;
            loadLibrary();
          },
        }, SORTS.find(([id]) => id === panel.sort)[1], icon.chevron()),
      ),
    h("div", { class: "tools" },
      h("div", { class: "picks" },
        (onlyMine ? ["gender"] : Object.keys(PICKS)).map(pick),
        picked.length > 0 && h("button", { class: "clear", type: "button", onclick: clearPicks }, "Clear"),
      ),
    ),
  ];

  let caption;
  if (panel.shelf === "mine") {
    caption = h("div", { class: `list-caption${!mine ? " loading" : ""}` },
      h("span", {}, onlyMine ? "Voices this model has" : "Yours, newest first"),
      mine && !onlyMine && h("button", { class: "right", type: "button", title: "Ask again", onclick: () => loadMine(p, true) },
        icon.refresh(), mine.source === "live" ? "Updated just now" : `Updated ${ago(mine.age_secs)}`),
    );
  } else {
    const order = { official: `From ${s.name}`, trending: "Trending", popular: "Most used", newest: "Newest" }[panel.sort];
    const what = panel.query.trim() ? `Results for “${panel.query.trim()}”` : [order, ...picked].join(", ");
    caption = h("div", { class: `list-caption${panel.loading ? " loading" : ""}` },
      h("span", { class: "ellipsis" }, what),
      h("span", { class: "right" }, panel.sort === "official" && !panel.query.trim()
        ? `${s.name}'s own voices` : "Includes community voices"),
    );
  }

  const sameModel = p !== "openrouter" || panel.model === service(p).model;
  const current = p === provider() && sameModel ? service(p).voice : null;
  // The voice in use starts out chosen, once its list has arrived.
  if (!panel.selected && current) panel.selected = items.find((v) => v.id === current) || null;
  const rows = items.map((v) => {
    const playing = ui.playing === v.id;
    const selected = panel.selected?.id === v.id;
    // A short description leads ("Warm, captivating storyteller"); a long one, as
    // community voices often write, goes after the facts. Links say nothing here.
    const said = /^https?:\/\//.test(v.description || "") ? "" : tone(v.description);
    const facts = [
      v.gender, v.age, v.accent || v.language?.toUpperCase(), v.use_case,
      v.uses != null && `${count(v.uses)} ${panel.p === "elevenlabs" ? "users" : "uses"}`,
    ];
    const about = (said.length <= 40 ? [said, ...facts] : [...facts, said]).filter(Boolean).join(" · ");
    return h("div", {
      class: `voice-row${selected ? " on" : ""}${playing ? " playing" : ""}`,
      role: "option",
      "aria-selected": String(selected),
      tabindex: "0",
      onclick: () => {
        panel.selected = v;
        renderPanel();
      },
      ondblclick: () => useVoice(v),
      onkeydown: (e) => {
        if (e.key === "Enter") useVoice(v);
        if (e.key === " ") {
          e.preventDefault();
          preview(v, p);
        }
      },
    },
      h("button", {
        class: "play",
        type: "button",
        "aria-label": `Hear ${v.name}`,
        onclick: (e) => {
          e.stopPropagation();
          panel.selected = v;
          preview(v, p);
        },
      }, playing ? icon.live(20, 16, "#314DE9", "#314DE980") : icon.play20()),
      h("span", { class: "words" },
        h("span", { class: "name" }, v.name),
        about && h("span", { class: "about" }, about),
      ),
      h("span", { class: "check" }, v.id === current && icon.check()),
    );
  });

  let empty = null;
  const busy = panel.shelf === "library" && panel.loading;
  if (busy && !items.length) empty = h("div", { class: "empty faint" }, "Finding voices…");
  else if (listed && !items.length) {
    empty = h("div", { class: "empty" }, panel.shelf === "mine"
      ? (panel.query || picked.length ? "No voices match." : `No voices in your ${s.name} account yet. Find one in Discover.`)
      : "Nothing found. Try another filter or other words.");
  }
  const more = panel.shelf === "library" && panel.library?.more && h("button", {
    class: "more-voices",
    type: "button",
    disabled: busy,
    onclick: () => loadLibrary({ more: true }),
  }, busy ? "Loading…" : "Show more");

  const list = [
    caption,
    listed?.error && h("div", { class: "problem" }, listed.error),
    rows,
    empty,
    more,
  ];

  const chosen = panel.selected;
  const same = chosen && chosen.id === current && panel.speed === state.speed;
  const controls = [
      h("div", { class: "speed" },
        h("span", {}, "Speed"),
        h("div", { class: "segments" }, SPEEDS.map((sp) => h("button", {
          class: `segment${panel.speed === sp ? " on" : ""}`,
          type: "button",
          onclick: () => {
            panel.speed = sp;
            renderPanel();
          },
        }, steady(speedLabel(sp))))),
      ),
      h("button", {
        class: "button-dark",
        type: "button",
        disabled: !chosen || same || panel.using,
        title: chosen ? `Use ${chosen.name}` : null,
        onclick: () => useVoice(chosen),
      }, panel.using ? "Adding…" : chosen ? `Use ${chosen.name}` : "Pick a voice"),
  ];

  // The panel's frame is made once. Each draw refills its parts; the search and the
  // test line stay where they are, so focus and typing (an IME's too) are never cut.
  const root = $("panel-root");
  if (!root.firstChild) {
    panel.headEl = h("div", { class: "head" });
    panel.listEl = h("div", { class: "list", role: "listbox", "aria-labelledby": "panel-title" });
    panel.controlsEl = h("div", { class: "controls" });
    root.append(
      h("div", { class: "scrim", onclick: closePanel }),
      h("aside", { class: "panel", role: "dialog", "aria-modal": "true", "aria-labelledby": "panel-title" },
        panel.headEl,
        h("div", { class: "find" }, panel.searchBox),
        panel.listEl,
        h("div", { class: "foot" }, panel.sampleBox, panel.controlsEl),
      ),
    );
  }
  fill(panel.headEl, head);
  fill(panel.listEl, list);
  // Another list starts at its top.
  const which = `${p} ${panel.shelf} ${panel.shelf === "library" ? libraryAsk() : panel.model}`;
  if (panel.which !== which) panel.listEl.scrollTop = 0;
  panel.which = which;
  fill(panel.controlsEl, controls);
  slidePill(panel.headEl.querySelector(".services"), "services");
  slidePill(panel.headEl.querySelector(".tabs"), "tabs");
  slidePill(panel.controlsEl.querySelector(".segments"), "speed");
});

async function useVoice(v) {
  if (!v) return;
  const p = panel.p;
  panel.using = true;
  renderPanel();
  try {
    state = await api("POST", "/api/voices/use", {
      provider: p,
      voice: v,
      speed: panel.speed,
      // An OpenRouter voice belongs to the model it was listed under.
      model: p === "openrouter" ? panel.model : undefined,
    });
    if (v.owner) loadMine(p, true);
    panel.using = false;
    closePanel();
    renderAll();
  } catch (e) {
    panel.using = false;
    renderPanel();
    toast(e.message);
  }
}

// ---- Header ----------------------------------------------------------------------------

// Updates install themselves; the button looks now and says how it went.
let updateAsked = 0;
function renderUpdate() {
  const u = state?.update;
  const asked = Date.now() - updateAsked < 6000;
  let text = "Check for updates";
  switch (u?.status) {
    case "downloading": case "ready": text = `Updating to ${u.version}…`; break;
    case "installing": text = "Restarting…"; break;
    case "available": text = `${u.version} is out`; break;
    case "checking": if (asked) text = "Checking…"; break;
    case "up_to_date": if (asked) text = "Up to date"; break;
    case "failed": if (asked) text = "Couldn't check"; break;
  }
  $("update-label").textContent = text;
  $("update").classList.toggle("checking", u?.status === "checking" && asked);
}
$("update").addEventListener("click", () => {
  updateAsked = Date.now();
  if (state) state.update = { status: "checking" };
  renderUpdate();
  api("POST", "/api/update", {}).catch((e) => toast(e.message));
  setTimeout(renderUpdate, 6100);
});

// Copy, then a tick where the copy icon was, for a moment. Both icons share one cell.
fill($("copy-skill"), h("span", { class: "swap" }, icon.copy(), icon.tick()), h("span", { class: "steady" }, h("span", { class: "ghost", "aria-hidden": "true" }, "Copied"), h("span", { class: "word" }, "Copy")));
let copiedTimer;
$("copy-skill").addEventListener("click", async (e) => {
  const button = e.currentTarget;
  try {
    await navigator.clipboard.writeText(ui.skill);
    button.classList.add("done");
    button.querySelector(".word").textContent = "Copied";
    clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      button.classList.remove("done");
      button.querySelector(".word").textContent = "Copy";
    }, 1600);
  } catch {
    toast("Couldn't copy. Select the text instead.");
  }
});

// ---- Live updates ----------------------------------------------------------------------

// Sound is turned off from the menu bar; here it only shows while it's off, with a
// way back, the way the menu bar's card looks when it's off.
function renderSound() {
  const box = $("sound-off");
  const off = state.sound === false;
  box.hidden = !off;
  if (!off) return;
  if (box.childElementCount) return;
  fill(box,
    icon.live(36, 28, "#fff", "#ffffff80"),
    h("span", { class: "words" },
      h("b", {}, "Sound off"),
      h("span", {}, "Agents stay quiet")),
    h("button", { class: "button-light", type: "button", onclick: () => change({ sound: true }) }, "Turn on"),
  );
}

function renderAll() {
  if (!state) return;
  renderSound();
  renderUpdate();
  renderVoice();
  renderOften();
  renderLower();
  renderAgents();
  renderProviders();
  renderDetail();
  if (panel.open) renderPanel();
}

function onState(next) {
  // Kept for the next visit in this window (back from the guide), so the page draws
  // at once instead of empty until yap answers.
  try { sessionStorage.setItem("yap.state", JSON.stringify(next)); } catch {}
  const first = !state;
  const before = state;
  state = next;
  if (first) {
    live.speaking = next.speaking;
    live.project = next.project;
    live.waiting = next.waiting;
    ui.viewing = next.provider;
    loadMine(next.provider);
    loadModels(next.provider);
    // Earn the "Works" mark: the service is asked once per visit.
    if (next.services[next.provider]?.key?.saved && !next.services[next.provider].key.check) {
      api("POST", `/api/keys/${next.provider}/check`, {}).catch(() => {});
    }
  } else if (before.provider !== next.provider) {
    if (!ui.mine[next.provider]) loadMine(next.provider);
  }
  if (first || ["provider", "how_often"].some((k) => before[k] !== next[k])
    || before.services[next.provider]?.model !== next.services[next.provider]?.model) {
    loadSkill();
  }
  renderAll();
  if (first) goTo(location.hash);
}

// The menu bar opens settings at a place: #key (the key field of the service in use),
// #key-fish (another service's), or #voices (the voice panel).
function goTo(hash) {
  if (!state) return;
  if (hash === "#voices") {
    if (!panel.open) openPanel();
  } else if (hash === "#key" || hash.startsWith("#key-")) {
    if (panel.open) closePanel();
    const p = hash.slice(5);
    ui.viewing = PROVIDERS[p] ? p : provider();
    if (hasKey(ui.viewing)) ui.editingKey = true;
    renderAll();
    requestAnimationFrame(() => {
      $("detail").scrollIntoView({ block: "center" });
      ui.keyInput?.focus({ preventScroll: true });
    });
  }
  if (hash) history.replaceState(null, "", location.pathname);
}
addEventListener("hashchange", () => goTo(location.hash));

function onSpeaker(e) {
  switch (e.event) {
    case "queued":
      live.waiting = e.waiting;
      break;
    case "speaking":
      if (!previews.has(e.id) && asked.length) claim(e.id, asked[0]);
      live.speaking = e.agent;
      live.project = e.project || null;
      live.waiting = e.waiting;
      live.id = e.id;
      break;
    case "finished":
      if (previews.has(e.id)) {
        if (ui.playing === previews.get(e.id)) ui.playing = null;
        previews.delete(e.id);
      }
      if (e.outcome?.kind === "failed") toast(e.outcome.message);
      break;
    case "idle":
      live.speaking = null;
      live.project = null;
      live.waiting = 0;
      live.id = null;
      ui.playing = null;
      previews.clear();
      break;
  }
  renderVoice();
  if (panel.open) renderPanel();
}

try {
  const kept = JSON.parse(sessionStorage.getItem("yap.state") || "null");
  if (kept) onState(kept);
} catch {}

let lostTimer;
function connect() {
  const events = new EventSource("/api/events");
  events.addEventListener("state", (m) => {
    clearTimeout(lostTimer);
    document.querySelector(".toast.lost")?.remove();
    onState(JSON.parse(m.data));
  });
  events.addEventListener("speaker", (m) => onSpeaker(JSON.parse(m.data)));
  events.onerror = () => {
    // The browser tries again by itself; say so only if yap stays away.
    clearTimeout(lostTimer);
    lostTimer = setTimeout(() => {
      toast("yap isn't running. Start it from the menu bar, or run yap serve.");
      document.querySelector(".toast")?.classList.add("lost");
    }, 3000);
  };
}

connect();
