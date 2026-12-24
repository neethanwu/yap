// The first-run checklist the menu bar shows under its icon, on ultramarine glass. Links with the yap:
// scheme are handled by the app: open settings, or close this.
"use strict";

const steps = document.getElementById("steps");
const open = document.getElementById("open");
const sub = document.getElementById("welcome-sub");
const CHECK = '<svg width="10" height="10" viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8.5L6.5 11.5L12.5 4.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>';

// "Claude Code", "Claude Code and Codex", "Claude Code, Codex and 2 more" (one line,
// cut short if it must be).
function names(list) {
  const n = list.map((a) => a.name);
  if (n.length <= 2) return n.join(" and ");
  return `${n[0]}, ${n[1]} and ${n.length - 2} more`;
}

function render(s) {
  const agents = s.agents || [];
  const found = agents.filter((a) => a.installed).length;
  const connected = agents.filter((a) => a.installed && a.connected);
  const on = connected.length;
  const keyed = !!s.services?.[s.provider]?.key?.saved;
  const list = [
    [on ? `Connected ${names(connected)}` : found ? `Found ${found} agent${found === 1 ? "" : "s"} on this Mac` : "No agents found on this Mac yet", found > 0],
    ["Add a speech service key", keyed],
    [on ? "Hear a voice, then pick one" : "Turn on your agents", keyed && on > 0],
  ];
  const current = list.findIndex(([, done]) => !done);
  sub.textContent = !keyed
    ? "One key and your agents can speak."
    : on ? "All set. New agent sessions can speak." : "Almost there: turn on an agent.";
  steps.replaceChildren(...list.map(([text, done], i) => {
    const li = document.createElement("li");
    li.className = done ? "done" : i === current ? "current" : "next";
    const mark = document.createElement("span");
    mark.className = "welcome-mark";
    if (done) mark.innerHTML = CHECK;
    else mark.textContent = String(i + 1);
    const label = document.createElement("span");
    label.className = "ellipsis";
    label.style.minWidth = "0";
    label.textContent = text;
    li.append(mark, label);
    return li;
  }));
  // The button says what happens next.
  if (!keyed) {
    open.textContent = "Add a key";
    open.href = "yap://settings?at=key";
  } else if (!on) {
    open.textContent = "Turn on agents";
    open.href = "yap://settings?at=agents";
  } else {
    open.textContent = "Pick a voice";
    open.href = "yap://settings?at=voices";
  }
}

function connect() {
  const events = new EventSource("/api/events");
  events.addEventListener("state", (e) => render(JSON.parse(e.data)));
  events.onerror = () => { events.close(); setTimeout(connect, 2000); };
}
connect();

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") location.href = "yap://close";
});
