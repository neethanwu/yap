"use strict";
document.getElementById("guide-link").classList.add("on");

for (const tab of document.querySelectorAll(".tab")) {
  tab.addEventListener("click", () => {
    for (const t of document.querySelectorAll(".tab")) t.classList.toggle("on", t === tab);
    for (const p of document.querySelectorAll("[data-panel]")) p.hidden = p.dataset.panel !== tab.dataset.tab;
  });
}

for (const button of document.querySelectorAll("[data-copy]")) {
  button.addEventListener("click", async () => {
    const code = button.closest(".way").querySelector(".code").textContent;
    // Only the settings themselves, not the comment naming the file.
    const body = code.split("\n").filter((l) => !/^(\/\/|#) ~/.test(l)).join("\n");
    try {
      await navigator.clipboard.writeText(body);
      button.textContent = "Copied";
      setTimeout(() => (button.textContent = "Copy"), 1400);
    } catch {}
  });
}

document.getElementById("update").addEventListener("click", () => {
  const label = document.getElementById("update-label");
  label.textContent = "Updates arrive on their own";
  setTimeout(() => (label.textContent = "Check for updates"), 2400);
});

// Light up the section being read.
const links = [...document.querySelectorAll(".toc a[href^='#']")];
const seen = new IntersectionObserver((entries) => {
  for (const e of entries) {
    if (!e.isIntersecting) continue;
    for (const a of links) a.classList.toggle("on", a.getAttribute("href") === `#${e.target.id}`);
  }
}, { rootMargin: "-20% 0px -70% 0px" });
for (const a of links) seen.observe(document.querySelector(a.getAttribute("href")));
