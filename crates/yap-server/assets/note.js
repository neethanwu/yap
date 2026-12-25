// The note after an update: the mark drops out of the menu bar icon and its second sound
// wave opens into a bubble. The app shows the window, sends the words, and says where the
// pointer is and what was clicked: yap is never the active app here, so the page wouldn't
// hear it. The page reports where the bubble is, so the app can blur what is behind it.
"use strict";

const D = {
  ball: "M37.3 32.0C37.3 23.1 30.1 16.0 21.3 16.0C12.5 16.0 5.3 23.1 5.3 32.0C5.3 40.8 12.5 48.0 21.3 48.0C30.1 48.0 37.3 40.8 37.3 32.0ZM28.0 29.1C28.7 28.2 29.9 27.9 31.0 28.3C32.0 28.7 32.7 29.8 32.7 30.9C32.6 35.1 30.3 39.0 26.6 41.1C22.9 43.3 18.4 43.3 14.7 41.3C13.7 40.8 13.1 39.7 13.3 38.5C13.5 37.4 14.3 36.5 15.4 36.3C20.3 35.4 24.7 32.8 28.0 29.1Z",
  arc1: "M44.4 45.5C49.3 37.1 49.3 26.8 44.4 18.4C43.6 17.0 41.7 16.5 40.3 17.4C38.8 18.2 38.3 20.0 39.2 21.5C43.0 27.9 43.0 36.0 39.2 42.4C38.3 43.9 38.8 45.7 40.3 46.6C41.7 47.4 43.6 46.9 44.4 45.5Z",
  arc2: "M56.5 45.0C59.6 36.6 59.6 27.3 56.5 18.9C55.9 17.3 54.2 16.5 52.6 17.1C51.1 17.7 50.3 19.4 50.8 21.0C53.5 28.1 53.5 35.8 50.8 42.9C50.3 44.5 51.1 46.2 52.6 46.8C54.2 47.4 55.9 46.6 56.5 45.0Z" };
for (const k in D) document.querySelectorAll(`.d-${k}`).forEach((p) => p.setAttribute("d", D[k]));

const STAY = 6000; // on screen, once it has settled
const LINGER = 1500; // at least, after the pointer leaves
const READ = 10000; // after the pointer leaves an open one, unless a click elsewhere ends it
const $ = (id) => document.getElementById(id);
const note = $("note"), bubble = $("bubble"), words = $("words");
let running = [], timer = 0, left = 0, since = 0;
let over = false, leaving = false, shown = false;
let seen = false; // the user pointed at it, so the menu needn't mention it
let run = 0;

function tell(message) {
  window.webkit?.messageHandlers?.yap?.postMessage(JSON.stringify(message));
}

/** A spring as a CSS easing: settles within the duration, overshooting by `bounce`. */
const spring = (bounce) => {
  const n = 40, z = 1 - bounce, w = 9, wd = w * Math.sqrt(1 - z * z), at = [];
  for (let i = 0; i < n; i++) {
    const t = i / n;
    at.push((1 - Math.exp(-z * w * t) * (Math.cos(wd * t) + ((z * w) / wd) * Math.sin(wd * t))).toFixed(4));
  }
  return `linear(${at.join()}, 1)`;
};
const SOFT = spring(.28), LIVELY = spring(.45);
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

function play(el, frames, duration, delay = 0, easing = "linear") {
  const a = el.animate(frames, { duration, delay, easing, fill: "both" });
  running.push(a);
  return a;
}

const isOpen = () => bubble.classList.contains("open");
const closable = () => !leaving && (over || isOpen());

/** Tell the app where things are, whenever they moved. */
let last = "";
function report() {
  if (!shown) return;
  const box = (el) => { const r = el.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; };
  const style = getComputedStyle(bubble);
  const now = JSON.stringify({
    note: "shape", bubble: box(bubble),
    // Where the pointer counts as being on the note.
    parts: [$("mark"), ...(style.opacity > 0.5 ? [bubble] : []), ...(closable() ? [$("close")] : [])].map(box),
    opacity: style.opacity * getComputedStyle(note).opacity, open: isOpen(),
  });
  if (now !== last) { last = now; tell(JSON.parse(now)); }
  requestAnimationFrame(report);
}

function enter() {
  const mine = ++run;
  shown = true;
  note.style.visibility = "visible";
  bubble.style.height = `${words.offsetHeight}px`;
  requestAnimationFrame(report);
  if (calm) {
    play(note, { opacity: [0, 1] }, 200).finished.then(() => mine === run && hold(STAY), () => {});
    return;
  }
  // It lets go of the icon and falls, gathering speed; lands, gives a little, comes back.
  tell({ note: "icon", does: "drop" });
  play($("ball"), [
    { transform: "translateY(-44px) scale(.3,.34)", easing: "cubic-bezier(.5,0,.9,.6)" },
    { transform: "translateY(-14px) scale(.8,1.08)", offset: .24, easing: "cubic-bezier(.4,.3,.8,.8)" },
    { transform: "translateY(0) scale(1.1,.88)", offset: .36, easing: "cubic-bezier(.2,.6,.4,1)" },
    { transform: "translateY(-3px) scale(.96,1.05)", offset: .6, easing: "cubic-bezier(.4,0,.6,1)" },
    { transform: "translateY(0) scale(1.02,.98)", offset: .82, easing: "ease-out" },
    { transform: "none" }], 620);
  // Two sound waves leave from behind it, and the second one opens into the bubble.
  play($("arc1"), { transform: ["translateX(-14px) scale(.7)", "none"] }, 420, 250, LIVELY);
  play($("arc1"), { opacity: [0, 1] }, 60, 250);
  play($("arc2"), { transform: ["translateX(-20px) scale(.7)", "none"] }, 440, 340, LIVELY);
  play($("arc2"), { opacity: [0, 1] }, 60, 340);
  play(bubble, { width: ["30px", "276px"], transform: ["translateX(-12px)", "none"] }, 460, 420, SOFT);
  play(bubble, { opacity: [0, 1] }, 90, 420);
  play(words, { opacity: [0, 1], transform: ["translateX(-6px)", "none"] }, 200, 560, "cubic-bezier(.2,0,0,1)").finished.then(() => mine === run && hold(STAY), () => {});
}
function hold(ms) {
  left = ms;
  if (over) return;
  since = performance.now();
  timer = setTimeout(leave, left);
}

function gone() {
  shown = false;
  note.style.visibility = "hidden";
  tell({ note: "gone", seen });
}

function leave() {
  if (leaving || !shown) return;
  leaving = true;
  const mine = ++run;
  clearTimeout(timer);
  note.classList.add("leaving");
  if (calm) { play(note, { opacity: [1, 0] }, 160).finished.then(gone, gone); return; }
  const IN = "cubic-bezier(.5,0,.9,.5)";
  play(words, { opacity: [1, 0] }, 70);
  play(bubble, { width: ["276px", "30px"], transform: ["none", "translateX(-12px)"] }, 170, 30, "cubic-bezier(.4,0,.7,.3)");
  play(bubble, { opacity: [1, 0] }, 60, 140);
  play($("arc2"), { transform: ["none", "translateX(-20px) scale(.7)"], opacity: [1, 1, 0] }, 110, 150, IN);
  play($("arc1"), { transform: ["none", "translateX(-14px) scale(.7)"], opacity: [1, 1, 0] }, 110, 185, IN);
  play($("ball"), [{ transform: "none" }, { transform: "scale(1.08,.9)", offset: .3 }, { transform: "translateY(-44px) scale(.3,.36)" }], 210, 230, "ease-in-out").finished.then(gone, gone);
  setTimeout(() => mine === run && tell({ note: "icon", does: "back" }), 420);
}

function open() {
  if (isOpen() || !note.classList.contains("has-more")) return;
  bubble.classList.add("open");
  note.classList.add("opened");
  bubble.style.height = `${words.offsetHeight}px`;
}

// What the app calls.
window.yapNote = {
  show({ version, line, detail, more }) {
    $("title").textContent = `Updated to ${version}`;
    $("line").textContent = line;
    $("detail").textContent = detail && ` ${detail}`;
    $("more").replaceChildren(...more.map((text) => Object.assign(document.createElement("div"), { textContent: text })));
    note.classList.toggle("has-more", !!detail || more.length > 0);
    enter();
  },
  over(is) {
    over = is;
    note.classList.toggle("over", is);
    if (leaving) return;
    if (is) {
      seen = true;
      if (timer) { clearTimeout(timer); timer = 0; left -= performance.now() - since; }
    } else if (left) hold(Math.max(isOpen() ? READ : LINGER, left));
  },
  click(x, y) {
    if (leaving) return;
    const r = $("close").getBoundingClientRect();
    if (x >= r.left - 3 && x <= r.right + 3 && y >= r.top - 3 && y <= r.bottom + 3) leave();
    else if (x >= bubble.getBoundingClientRect().left) open();
  },
  /** A click somewhere else puts an open one away, like a menu. A closed one leaves by itself. */
  outside() { if (isOpen()) leave(); },
  /** The menu opened over it. */
  leave() { seen = true; leave(); },
};

// Only once the letters are there: nothing may shift while it moves.
Promise.all([document.fonts.load('700 15px "Allo"'), document.fonts.load('13px "Geist"')])
  .finally(() => tell({ note: "ready" }));
