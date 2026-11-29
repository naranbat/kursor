"use strict";

const byId = id => document.getElementById(id);
const board = byId("board");
const items = byId("items");
const drop = byId("drop");
const log = byId("log");
const pending = [];
let sending = false;

for (let number = 1; number <= 100; number += 1) {
  const button = document.createElement("button");
  button.id = `target-${number}`;
  button.type = "button";
  button.textContent = number;
  button.addEventListener("click", event => {
    byId("last").textContent = `Button ${number} received click ${event.detail}.`;
  });
  board.append(button);
}

for (let number = 1; number <= 80; number += 1) {
  const item = document.createElement("li");
  item.textContent = `Row ${number} · Pin the pointer here and scroll vertically or horizontally.`;
  items.append(item);
}

byId("source").addEventListener("dragstart", event => {
  event.dataTransfer.setData("text/plain", "Kursor test source");
  drop.className = "";
  drop.textContent = "Drop here";
});
drop.addEventListener("dragover", event => {
  event.preventDefault();
  drop.className = "ready";
});
drop.addEventListener("dragleave", () => { drop.className = ""; });
drop.addEventListener("drop", event => {
  event.preventDefault();
  drop.className = "done";
  drop.textContent = "Dropped";
});

function record(event) {
  if (event.target.closest("#log, #clear")) return;
  const item = {
    kind: event.type, target: event.target.id || event.target.tagName.toLowerCase(),
    at: performance.timeOrigin + event.timeStamp,
    x: Math.round(event.clientX), y: Math.round(event.clientY),
    screenX: Math.round(event.screenX), screenY: Math.round(event.screenY),
    button: event.button, buttons: event.buttons, count: event.detail,
    modifiers: [event.shiftKey, event.ctrlKey, event.altKey, event.metaKey],
    deltaX: event.deltaX ?? 0, deltaY: event.deltaY ?? 0, deltaMode: event.deltaMode ?? 0,
  };
  pending.push(item);
  if (pending.length > 4096) pending.shift();
  const node = document.createElement("div");
  const mods = ["Shift", "Ctrl", "Alt", "Command"].filter((_, index) => item.modifiers[index]).join("+");
  node.textContent = `${item.kind} ${item.target} · (${item.screenX}, ${item.screenY}) · button ${item.button} · count ${item.count}`
    + (mods ? ` · ${mods}` : "")
    + (item.kind === "wheel" ? ` · wheel (${item.deltaX}, ${item.deltaY})` : "");
  log.prepend(node);
  if (log.childElementCount > 100) log.lastElementChild.remove();
}

for (const kind of ["pointerdown", "pointerup", "pointermove", "click", "dblclick", "auxclick", "contextmenu", "wheel", "drop"]) {
  document.addEventListener(kind, record, {passive: true});
}

// Keep back/forward tests on this page even if the browser normally navigates.
document.addEventListener("auxclick", event => event.preventDefault());
document.addEventListener("contextmenu", event => event.preventDefault());

const post = (path, data) => fetch(path, {
  method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(data),
});

window.setInterval(async () => {
  if (!pending.length || sending) return;
  sending = true;
  const batch = pending.splice(0, 256);
  try { await post("log", batch); }
  catch { /* The on-screen log remains available if the server has exited. */ }
  finally { sending = false; }
}, 60);
window.setInterval(() => fetch("alive").catch(() => {}), 60_000);

byId("clear").addEventListener("click", async () => {
  pending.length = 0;
  log.replaceChildren();
  try { await post("clear", {}); }
  catch { /* The on-screen log was still cleared. */ }
});
