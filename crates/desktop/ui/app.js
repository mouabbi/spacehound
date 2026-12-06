// spacehound's window. It only draws what the Rust side sends and asks it to
// act. Every path it sends back is one the Rust side listed, and the Rust side
// checks it again. Removing needs a token the Rust side handed out for that
// confirmation, so an old dialog cannot act on something else.
"use strict";

// A script error shows up on the page instead of leaving it blank.
window.addEventListener("error", (event) => {
  const line = document.getElementById("subtitle");
  if (line) line.textContent = "Something went wrong in the window: " + event.message;
});

const invoke = window.__TAURI__.core.invoke;
const POLL_MS = 150;

let view = null;
let lastText = "";
let hover = null;        // category under the mouse in the usage bar
let hiddenNote = "";     // note the user closed
let hiddenUnreadable = ""; // "folders unreadable" line the user closed
let hiddenBin = "";      // Recycle Bin line the user closed
let hiddenResult = 0;    // id of the basket result the user closed
let openSteps = new Set(); // virtual disks whose "How to shrink" steps are open
let localError = "";     // error that never reached the Rust side
let pendingToken = null; // confirmation on screen
let wantFocus = null;    // data-key of the element to keep focused across redraws
let listId = "";         // which list the item list shows, to scroll a new one to the top

const $ = (id) => document.getElementById(id);

/** An element with an optional class and text. */
function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined && text !== null) node.textContent = text;
  return node;
}

/** Names a control so the focus can find it again after a redraw. */
function keyed(node, key) {
  node.dataset.key = key;
  return node;
}

function button(cls, text, onClick) {
  const node = el("button", cls, text);
  node.type = "button";
  node.addEventListener("click", (event) => {
    event.stopPropagation();
    onClick(event);
  });
  return node;
}

const SVG = "http://www.w3.org/2000/svg";
const ICONS = {
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  file: "M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5",
};

function icon(name, color) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("width", "18");
  svg.setAttribute("height", "18");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", color);
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG, "path");
  path.setAttribute("d", ICONS[name]);
  svg.appendChild(path);
  return svg;
}

// ---- talking to the Rust side ------------------------------------------------

/** Runs a command; refusals come back as text and are shown inline. */
async function call(command, args) {
  hiddenNote = "";
  try {
    const result = await invoke(command, args || {});
    localError = "";
    return { ok: true, value: result };
  } catch (error) {
    localError = String(error);
    return { ok: false, error: localError };
  } finally {
    refresh();
  }
}

let polling = false;
async function refresh() {
  if (polling) return;
  polling = true;
  try {
    const next = await invoke("poll");
    const text = JSON.stringify(next);
    if (text !== lastText) {
      lastText = text;
      view = next;
      if (view.note && view.note.text === localError) localError = "";
      render();
    }
  } catch (error) {
    localError = "Lost touch with spacehound: " + String(error);
    if (view) render();
    else $("subtitle").textContent = localError;
  } finally {
    polling = false;
  }
}

function loop() {
  refresh().finally(() => setTimeout(loop, POLL_MS));
}

// ---- drawing -------------------------------------------------------------------

function render() {
  if (!view) return;
  renderSidebar();
  renderHeader();
  renderBanners();
  renderBar();
  renderCategories();
  renderDetail();
  renderBasket();
  renderResult();
  restoreFocus();
}

/** True while a dialog is over the app. */
function dialogOpen() {
  return !$("dialog").hidden || !$("result").hidden;
}

// ---- focus across redraws --------------------------------------------------------
// The page is redrawn whenever the Rust side's view changes, several times a
// second while scanning. Redrawing replaces the controls, so the one that had
// the focus is put back by its key; without this, the arrow keys and Tab would
// start over from the top after every poll.

document.addEventListener("focusin", (event) => {
  // The dialog is outside the app; focus comes back from it to where it was.
  if (!$("app").contains(event.target)) return;
  wantFocus = (event.target.dataset && event.target.dataset.key) || null;
});
// Focus left a control that is still on the page: the user moved on, so a
// redraw must not pull it back. A control a redraw removed is no longer on the
// page, and the window losing the focus to another app keeps it too.
document.addEventListener("focusout", (event) => {
  const from = event.target;
  if (event.relatedTarget || !$("app").contains(from)) return;
  setTimeout(() => {
    if (from.isConnected && document.hasFocus() && document.activeElement === document.body && wantFocus === from.dataset.key) {
      wantFocus = null;
    }
  }, 0);
});

function byKey(key) {
  for (const node of document.querySelectorAll("[data-key]")) {
    if (node.dataset.key === key) return node;
  }
  return null;
}

function restoreFocus() {
  if (!wantFocus || dialogOpen()) return;
  const active = document.activeElement;
  if (active && active !== document.body && active.isConnected) return;
  const node = byKey(wantFocus);
  if (node) {
    node.focus({ preventScroll: true });
    return;
  }
  // The item is gone (removed, or a folder was opened): stay in the list, on the open item.
  if (wantFocus.startsWith("item")) {
    const open = $("detail-list").querySelector(".card.open");
    if (open) {
      open.focus({ preventScroll: true });
      open.scrollIntoView({ block: "nearest" });
    }
  }
}

function meterColor(share) {
  if (share >= 0.8) return "#f87171";
  if (share >= 0.6) return "#fbbf24";
  return "#4ade80";
}

function renderSidebar() {
  const list = $("drives");
  list.replaceChildren();
  for (const drive of view.drives) {
    const item = button("drive" + (drive.current ? " current" : ""), null, () => call("open_drive", { id: drive.id }));
    keyed(item, "drive:" + drive.id);
    item.disabled = !!view.busy && !drive.current;
    if (drive.current) item.setAttribute("aria-current", "true");
    const top = el("span", "drive-top");
    top.append(el("span", "drive-name", drive.title), el("span", "drive-tag", drive.tag));
    const meter = el("span", "meter");
    const fill = el("span");
    fill.style.width = (drive.share * 100).toFixed(1) + "%";
    fill.style.background = meterColor(drive.share);
    meter.appendChild(fill);
    item.append(top, meter, el("span", "drive-usage", drive.usage));
    list.appendChild(item);
  }
  $("demo").hidden = !view.demo;
  const toggle = $("dry-run");
  toggle.checked = view.dry_run;
  toggle.disabled = !!view.busy || view.dry_run_forced;
  const label = $("dry-run-toggle");
  label.classList.toggle("on", view.dry_run);
  label.title = view.dry_run_forced ? "Started with --dry-run: stays on until spacehound is restarted without it" : "";
  $("rescan").disabled = !!view.busy;
  $("rescan-label").textContent = view.drive ? "Rescan " + view.drive : "Rescan";
  $("version").textContent = "spacehound " + view.version;
}

function renderHeader() {
  const title = $("title");
  title.replaceChildren(document.createTextNode(view.title));
  if (view.dry_run && !view.demo) title.appendChild(el("span", "badge dry", "Dry run"));
  $("subtitle").textContent = view.subtitle;
  $("subtitle").title = view.subtitle;

  const safe = $("safe");
  safe.replaceChildren();
  safe.className = "";
  if (view.safe) {
    safe.className = "safe-box";
    const words = el("span");
    words.append(el("span", "safe-size", view.safe.total), el("span", "safe-word", " safe to clear"));
    const go = keyed(button("btn-green", view.safe.label, () => askClear(view.safe.ids)), "safe");
    go.disabled = !view.can_act;
    safe.append(words, go);
  } else if (view.safe_text) {
    safe.appendChild(el("span", "safe-none", view.safe_text));
  }
}

/**
 * One line across the top. Kept to a single line so the item list keeps its
 * room; the whole text is in the tooltip. Errors and notes may wrap: they are
 * read once and closed.
 */
function banner(kind, text, path, closable, action) {
  const box = el("div", "banner " + kind);
  // A scan has no honest percent: a moving bar says it is working, the text says how far.
  if (kind === "scan") box.appendChild(el("span", "sweep"));
  else if (kind === "work") box.appendChild(el("span", "spinner"));
  const grow = el("div", "grow");
  grow.appendChild(el("span", "text", text));
  if (path) grow.appendChild(el("span", "path", path));
  box.title = path ? text + "\n" + path : text;
  box.appendChild(grow);
  // The way out of what the line says, right beside it.
  if (action) {
    const act = keyed(button("btn small-btn " + (action.cls || ""), action.label, action.onClick), "banner-act:" + kind);
    act.disabled = !!action.disabled;
    box.appendChild(act);
  }
  if (closable) {
    const close = keyed(button("close", "×", closable), "close:" + kind);
    close.setAttribute("aria-label", "Close");
    box.appendChild(close);
  }
  return box;
}

function renderBanners() {
  const box = $("banners");
  box.replaceChildren();
  if (view.dry_run_text) box.appendChild(banner("dry", view.dry_run_text, null));
  if (view.look_only) box.appendChild(banner("warn", "Look only: " + view.look_only, null));
  if (view.busy) box.appendChild(banner("work", view.busy, view.busy_path));
  else if (view.scanning) box.appendChild(banner("scan", view.progress, view.current));
  if (localError) {
    box.appendChild(banner("error", localError, null, () => { localError = ""; render(); }));
  } else if (view.note && view.note.text !== hiddenNote) {
    const text = view.note.text;
    box.appendChild(banner(view.note.error ? "error" : "info note", text, null, () => { hiddenNote = text; render(); }));
  }
  if (view.bin && view.bin.text !== hiddenBin) {
    const text = view.bin.text;
    const empty = { label: "Empty Recycle Bin", cls: "danger", disabled: !view.bin.can_empty, onClick: () => askClear(["trash"]) };
    box.appendChild(banner("warn bin", text, null, () => { hiddenBin = text; render(); }, empty));
  }
  if (view.unreadable && view.unreadable !== hiddenUnreadable) {
    const text = view.unreadable;
    const restart = view.can_elevate ? { label: "Restart as administrator", disabled: !!view.busy, onClick: () => call("restart_as_admin") } : null;
    box.appendChild(banner("info", text, null, () => { hiddenUnreadable = text; render(); }, restart));
  }
  if (view.freed && !view.busy) box.appendChild(el("div", "hint", view.freed));
}

function renderBar() {
  const bar = $("bar");
  bar.replaceChildren();
  for (const cat of view.categories) {
    if (cat.share < 0.0005) continue;
    const seg = button("seg" + (cat.selected ? " selected" : ""), null, () => call("select", { category: cat.id }));
    keyed(seg, "seg:" + cat.id);
    seg.style.width = (cat.share * 100).toFixed(2) + "%";
    seg.style.background = cat.color;
    seg.title = cat.name + " " + cat.size;
    seg.setAttribute("aria-label", cat.name + " " + cat.size);
    seg.addEventListener("mouseenter", () => { hover = cat.name + " · " + cat.size; renderHint(); });
    seg.addEventListener("mouseleave", () => { hover = null; renderHint(); });
    bar.appendChild(seg);
  }
  const free = el("div", "seg free");
  free.title = view.free_text;
  bar.appendChild(free);
  renderHint();
}

function renderHint() {
  const hint = $("bar-hint");
  hint.textContent = hover || "Click a block to open it";
  hint.title = hover ? "" : "Hover a block for its size · click it to open that category";
}

function renderCategories() {
  const box = $("cats");
  box.replaceChildren();
  for (const cat of view.categories) {
    if (cat.id === "caches") box.appendChild(el("div", "divider"));
    const row = button("cat" + (cat.selected ? " selected" : ""), null, () => call("select", { category: cat.id }));
    keyed(row, "cat:" + cat.id);
    if (cat.selected) row.setAttribute("aria-current", "true");
    const swatch = el("span", "swatch");
    swatch.style.background = cat.color;
    const label = el("span", "cat-name", cat.name);
    if (cat.safe) label.appendChild(el("span", "tag-safe", "safe"));
    row.append(swatch, label, el("span", "cat-size", cat.size));
    box.appendChild(row);
  }
}

function renderDetail() {
  const d = view.detail;
  $("detail").setAttribute("aria-label", d.name);
  const box = $("detail-head");
  box.replaceChildren();

  // Breadcrumb, then the title on one line with its facts in a smaller line
  // under it, then what this is on one line (all of it in the tooltip): the
  // item list below keeps its room even with long titles and blurbs.
  if (d.crumbs.length > 0) {
    const crumbs = el("div", "crumbs");
    crumbs.appendChild(keyed(button("link", d.name, () => call("crumb", { level: null })), "crumb:top"));
    d.crumbs.forEach((name, i) => {
      crumbs.appendChild(el("span", null, "›"));
      if (i + 1 < d.crumbs.length) crumbs.appendChild(keyed(button("link", name, () => call("crumb", { level: i })), "crumb:" + i));
      else crumbs.appendChild(el("span", null, name));
    });
    box.appendChild(crumbs);
  }
  const head = el("div", "detail-head");
  const left = el("div", "title-block");
  const name = d.crumbs.length ? d.crumbs[d.crumbs.length - 1] : d.name;
  const title = el("h2");
  const words = el("span", "title-text", name);
  words.appendChild(el("span", "rest", " · " + d.size));
  words.title = name + " · " + d.size;
  title.appendChild(words);
  if (!d.crumbs.length) {
    const tier = el("span", "tier " + d.tier_kind, d.tier);
    tier.title = d.tier_about;
    title.appendChild(tier);
  }
  const facts = el("div", "facts");
  facts.appendChild(el("span", null, d.share));
  if (d.junk) facts.append(" · ", el("span", "junk", d.junk + " junk"));
  if (d.unused) facts.append(" · ", el("span", "unused", d.unused + " probably unused"));
  left.append(title, facts);

  const actions = el("div", "head-actions");
  if (d.clear && !view.look_only) {
    const clear = keyed(button("btn danger", d.clear, () => askClear([d.category])), "clear");
    clear.disabled = !view.can_act;
    actions.appendChild(clear);
  }
  if (d.filters) {
    const filter = el("div", "filter");
    filter.setAttribute("role", "group");
    filter.setAttribute("aria-label", "Filter");
    const all = keyed(button(d.junk_only ? "" : "on", "All", () => call("filter", { junk: false })), "filter:all");
    const junk = keyed(button(d.junk_only ? "on" : "", "Junk & unused", () => call("filter", { junk: true })), "filter:junk");
    all.setAttribute("aria-pressed", String(!d.junk_only));
    junk.setAttribute("aria-pressed", String(d.junk_only));
    filter.append(all, junk);
    actions.appendChild(filter);
  }
  head.append(left, actions);
  // What this is, and how many items, on one line.
  const about = el("div", "about");
  const what = el("span", "about-text", d.about);
  what.title = d.about;
  about.append(what, el("span", "count", d.count));
  box.append(head, about);

  // The list, in its own scrolling box. A different list starts at the top.
  const list = $("detail-list");
  const id = JSON.stringify([view.drive, d.category, d.junk_only, d.crumbs]);
  if (id !== listId) {
    listId = id;
    list.scrollTop = 0;
  }
  if (d.system) {
    const parts = el("div", "items");
    d.system.forEach((part, i) => parts.appendChild(partCard(part, i)));
    list.replaceChildren(parts);
    return;
  }
  const items = el("div", "items");
  if (d.quick && !d.junk_only) items.appendChild(quickWins(d.quick, d.color));
  if (d.empty) items.appendChild(el("div", "empty", d.empty));
  for (const item of d.items) items.appendChild(card(item, item.path === d.focus, d.color));
  if (d.more) items.appendChild(el("div", "more", d.more));
  list.replaceChildren(items);
}

/** One part of System data: what it is, its size, and how Windows shrinks it. No removal here. */
function partCard(part, i) {
  const box = el("div", "card part");
  const top = el("div", "row");
  top.appendChild(el("span", "name", part.name));
  top.appendChild(el("span", "size" + (part.known ? "" : " unknown"), part.size));
  if (part.pct) top.appendChild(el("span", "pct", part.pct));
  box.appendChild(top);
  box.appendChild(el("div", "small", part.about));
  if (part.shrink || part.tools.length) {
    const how = el("div", "actions how");
    if (part.shrink) how.appendChild(el("span", "shrink", part.shrink));
    for (const tool of part.tools) {
      how.appendChild(keyed(button("btn small-btn", tool.label, () => call("open_tool", { tool: tool.id })), "tool:" + i + ":" + tool.id));
    }
    box.appendChild(how);
  }
  return box;
}

/** A checkbox that puts an item in the basket or takes it out. */
function pickBox(path, picked, label) {
  const box = keyed(el("input", "pick"), "pick:" + path);
  box.type = "checkbox";
  box.checked = picked;
  box.disabled = !!view.busy;
  box.setAttribute("aria-label", (picked ? "In the basket: " : "Add to the basket: ") + label);
  box.title = picked ? "In the basket" : "Add to the basket";
  box.addEventListener("click", (event) => event.stopPropagation());
  box.addEventListener("change", () => call("pick", { path, on: box.checked }));
  return box;
}

/** Developer quick wins: project folders that rebuild, to pick, and WSL and Docker disks, with how to shrink them. */
function quickWins(q, color) {
  const box = el("section", "quick");
  box.setAttribute("aria-label", "Quick wins");
  const head = el("div", "quick-head");
  head.append(el("span", "quick-title", "Quick wins"), el("span", "faint", q.title));
  box.appendChild(head);
  for (const f of q.folders) {
    const row = el("div", "quick-row");
    if (f.why_not) row.appendChild(el("span", "pick-space"));
    else row.appendChild(pickBox(f.path, f.picked, f.name));
    row.appendChild(icon("folder", color));
    const words = el("div", "quick-words");
    const line = el("div", "row");
    line.append(el("span", "name", f.name + "\\"), el("span", "place", f.place));
    const why = el("div", "small", f.why_not ? "Can't remove: " + f.why_not : f.reason);
    if (f.used) why.append(" · ", el("span", f.stale ? "stale" : null, f.used));
    words.append(line, why);
    row.append(words, el("span", "size", f.size));
    box.appendChild(row);
  }
  if (q.disks_title) box.appendChild(el("div", "quick-sub faint", q.disks_title));
  for (const disk of q.disks) {
    const row = el("div", "quick-row disk");
    row.appendChild(el("span", "pick-space"));
    row.appendChild(icon("file", "#9a9a9a"));
    const words = el("div", "quick-words");
    const line = el("div", "row");
    line.append(el("span", "name", disk.name), el("span", "tag system", disk.kind));
    const open = openSteps.has(disk.path);
    const how = keyed(button("link", open ? "Hide the steps" : "How to shrink", () => {
      if (openSteps.has(disk.path)) openSteps.delete(disk.path);
      else openSteps.add(disk.path);
      render();
    }), "steps:" + disk.path);
    how.setAttribute("aria-expanded", String(open));
    line.appendChild(how);
    const where = el("div", "small mono", disk.path);
    where.title = disk.path;
    words.append(line, where);
    if (open) {
      const steps = el("ol", "steps");
      for (const step of disk.steps) steps.appendChild(el("li", null, step));
      words.appendChild(steps);
      words.appendChild(el("div", "small", "spacehound runs none of this for you."));
    }
    row.append(words, el("span", "size", disk.size));
    box.appendChild(row);
  }
  return box;
}

/** The basket bar under the list: how much is picked, and the one button that removes it all. */
function renderBasket() {
  const bar = $("basket");
  const b = view.basket;
  bar.hidden = !b;
  bar.replaceChildren();
  if (!b) return;
  bar.appendChild(el("span", "basket-text", b.text));
  const empty = keyed(button("link", "Empty the basket", () => call("clear_basket")), "basket:clear");
  empty.disabled = !!view.busy;
  const go = keyed(button("btn warn", "Review and remove", () => askBasket()), "basket:go");
  go.disabled = !view.can_act;
  if (!view.can_act) go.title = view.scanning ? "Available once the scan finishes" : "Wait for the current removal to finish";
  bar.append(empty, go);
}

function card(item, open, color) {
  const box = el("div", "card" + (open ? " open" : "") + (item.removing ? " gone" : ""));
  // Every card takes the focus, the open one too, so the arrow keys can walk the list.
  keyed(box, "item:" + item.path);
  box.tabIndex = 0;
  if (!open) box.addEventListener("click", () => call("focus", { path: item.path }));
  box.addEventListener("keydown", (event) => {
    if (event.target !== box || (event.key !== "Enter" && event.key !== " ")) return;
    event.preventDefault();
    if (!open) call("focus", { path: item.path });
  });
  if (item.dir) box.addEventListener("dblclick", () => call("open", { path: item.path }));

  const top = el("div", "row");
  if (item.pickable && !view.look_only) top.appendChild(pickBox(item.path, item.picked, item.name));
  top.appendChild(icon(item.dir ? "folder" : "file", item.dir ? color : "#9a9a9a"));
  top.appendChild(el("span", "name", item.name + (item.dir ? "\\" : "")));
  if (item.place) top.appendChild(el("span", "place", item.place));
  if (item.tag) top.appendChild(el("span", "tag " + item.tag, item.tag_text));
  if (!open && item.used) top.appendChild(el("span", "small" + (item.stale ? " stale" : ""), item.used));
  top.appendChild(el("span", "size", item.size));
  top.appendChild(el("span", "pct", item.pct));
  box.appendChild(top);

  if (open) {
    // The reason leaves out the date; the usage line gives it.
    if (item.reason) box.appendChild(el("div", "small", item.reason));
    if (item.used) box.appendChild(el("div", "small" + (item.stale ? " stale" : ""), item.used));
  }
  if (item.culprit && (open || item.telling)) box.appendChild(culpritLine(item, open));
  if (open) box.appendChild(actionRow(item));
  return box;
}

/** "└ mostly in app\node_modules\  31.2 GB · 77%  junk  Go there". */
function culpritLine(item, open) {
  const c = item.culprit;
  const line = el("div", "culprit");
  if (c.pending) {
    line.appendChild(el("span", "faint", "└ finding what is taking the space…"));
    return line;
  }
  if (c.spread.length) {
    line.appendChild(el("span", "faint", "└ spread out:"));
    line.appendChild(el("span", null, c.spread.join("  ·  ")));
    return line;
  }
  line.appendChild(el("span", "faint", "└ mostly in"));
  line.appendChild(el("span", null, c.path));
  line.appendChild(el("span", null, c.size + " · " + c.pct));
  if (c.tag) line.appendChild(el("span", c.tag, c.tag));
  if (open) line.appendChild(keyed(button("link", "Go there", () => call("culprit", { path: item.path })), "item-act:culprit:" + item.path));
  return line;
}

function actionRow(item) {
  const row = el("div", "actions");
  if (item.removing) {
    row.appendChild(el("span", "why", item.for_good ? "Deleting…" : "Moving to the Recycle Bin…"));
    return row;
  }
  if (item.dir) row.appendChild(keyed(button("btn", "Open", () => call("open", { path: item.path })), "item-act:open:" + item.path));
  row.appendChild(keyed(button("btn", "Show in Explorer", () => call("reveal", { path: item.path })), "item-act:reveal:" + item.path));
  if (view.look_only) return row;
  if (item.removable) {
    const remove = button("btn " + (item.for_good ? "danger" : "warn"), item.remove_label, () => askRemove(item.path));
    keyed(remove, "item-act:remove:" + item.path);
    remove.disabled = !view.can_act;
    if (!view.can_act) remove.title = view.scanning ? "Available once the scan finishes" : "Wait for the current removal to finish";
    row.appendChild(remove);
  } else if (item.why_not) {
    // A refusal that sends you elsewhere comes with the button that goes there.
    if (item.fix) {
      const fix = item.fix.uninstall
        ? button("btn warn", item.fix.label, () => askUninstall(item.path))
        : button("btn", item.fix.label, () => call("open_tool", { tool: item.fix.tool }));
      keyed(fix, "item-act:fix:" + item.path);
      fix.disabled = !!view.busy;
      row.appendChild(fix);
    }
    row.appendChild(el("span", "why", "Can't remove: " + item.why_not));
  }
  return row;
}

// ---- confirmations ---------------------------------------------------------------

async function askRemove(path) {
  const answer = await call("ask_remove", { path });
  if (answer.ok) showDialog(answer.value);
}

async function askClear(ids) {
  const answer = await call("ask_clear", { categories: ids });
  if (answer.ok) showDialog(answer.value);
}

async function askBasket() {
  const answer = await call("ask_basket");
  if (answer.ok) showDialog(answer.value);
}

async function askUninstall(path) {
  const answer = await call("ask_uninstall", { path });
  if (answer.ok) showDialog(answer.value);
}

/** One line of a list of what goes: a path in monospace or a category, what happens to it, its size. */
function targetLine(target) {
  const line = el("li", "target");
  line.appendChild(el("span", "target-text" + (target.path ? " mono" : ""), target.text));
  if (target.fate) {
    const kind = target.failed ? "failed" : target.fate.includes("deleted") ? "gone" : target.fate.includes("Recycle Bin") ? "bin" : "";
    line.appendChild(el("span", "fate " + kind, target.fate));
  }
  line.appendChild(el("span", "target-size", target.size));
  return line;
}

function showDialog(confirmation) {
  pendingToken = confirmation.token;
  $("dialog-title").textContent = confirmation.title;
  // What goes, one per line: a path in monospace, or a category, with its size.
  const targets = $("dialog-targets");
  targets.replaceChildren();
  for (const target of confirmation.targets) targets.appendChild(targetLine(target));
  $("dialog-body").textContent = confirmation.body;
  const notice = $("dialog-notice");
  notice.textContent = confirmation.notice || "";
  notice.hidden = !confirmation.notice;
  const ok = $("dialog-ok");
  ok.textContent = confirmation.button;
  ok.className = "btn " + (confirmation.for_good ? "danger" : "warn");
  $("dialog").hidden = false;
  // Nothing behind the dialog can be reached with Tab or clicked meanwhile.
  $("app").inert = true;
  // The safe answer has the focus.
  $("dialog-cancel").focus();
}

function closeDialog() {
  pendingToken = null;
  // Let go of the dialog's button first, or the focus would stay on a hidden button.
  if ($("dialog").contains(document.activeElement)) document.activeElement.blur();
  $("dialog").hidden = true;
  $("app").inert = false;
  // Back to the button that asked, or the open item if that is gone.
  restoreFocus();
}

$("dialog-cancel").addEventListener("click", closeDialog);
$("dialog-ok").addEventListener("click", () => {
  const token = pendingToken;
  closeDialog();
  if (token !== null) call("confirm", { token });
});
$("dialog").addEventListener("click", (event) => {
  if (event.target === $("dialog")) closeDialog();
});

// ---- what the basket did -------------------------------------------------------

let shownResult = 0; // id of the result on screen

function renderResult() {
  const r = view.result;
  if (!r || r.id === hiddenResult || !$("dialog").hidden) {
    if (!$("result").hidden && (!r || r.id === hiddenResult)) closeResult();
    return;
  }
  $("result-title").textContent = r.title;
  $("result-line").textContent = r.line;
  const items = $("result-items");
  items.replaceChildren(...r.items.map(targetLine));
  const notice = $("result-notice");
  notice.textContent = r.notice || "";
  notice.hidden = !r.notice;
  $("result-bin").hidden = !r.bin;
  $("result-bin-text").textContent = r.bin || "";
  $("result-empty").disabled = !r.can_empty;
  if (shownResult !== r.id) {
    shownResult = r.id;
    $("result").hidden = false;
    $("app").inert = true;
    $("result-done").focus();
  }
}

function closeResult() {
  if (view && view.result) hiddenResult = view.result.id;
  if ($("result").contains(document.activeElement)) document.activeElement.blur();
  $("result").hidden = true;
  $("app").inert = false;
  restoreFocus();
}

$("result-done").addEventListener("click", closeResult);
$("result-empty").addEventListener("click", () => {
  closeResult();
  askClear(["trash"]);
});
$("result").addEventListener("click", (event) => {
  if (event.target === $("result")) closeResult();
});

// ---- the rest --------------------------------------------------------------------

$("dry-run").addEventListener("change", (event) => call("set_dry_run", { on: event.target.checked }));
$("rescan").addEventListener("click", () => call("rescan"));

/** The card the focus is on or in, if any. */
function cardOf(node) {
  const card = node && node.closest ? node.closest(".card") : null;
  return card && $("detail-list").contains(card) ? card : null;
}

/** Up and Down walk the item list, Home and End jump to its ends. */
function walkList(event) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
  const cards = [...$("detail-list").querySelectorAll(".card")];
  if (!cards.length) return;
  const here = cardOf(event.target);
  let next;
  if (here) {
    const i = cards.indexOf(here);
    next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: cards.length - 1 }[event.key];
  } else if (event.target === document.body && event.key.startsWith("Arrow")) {
    // Nothing focused yet: start at the open item.
    next = Math.max(0, cards.findIndex((c) => c.classList.contains("open")));
  } else {
    return;
  }
  event.preventDefault();
  const target = cards[Math.min(Math.max(next, 0), cards.length - 1)];
  target.focus({ preventScroll: true });
  target.scrollIntoView({ block: "nearest" });
}

document.addEventListener("keydown", (event) => {
  if (!$("dialog").hidden) {
    if (event.key === "Escape") closeDialog();
    return;
  }
  if (!$("result").hidden) {
    if (event.key === "Escape") closeResult();
    return;
  }
  // Backspace or Alt+Left goes up one folder.
  const up = (event.key === "Backspace" && (event.target === document.body || cardOf(event.target))) || (event.altKey && event.key === "ArrowLeft");
  if (up && view && view.detail.crumbs.length) {
    event.preventDefault();
    const depth = view.detail.crumbs.length;
    call("crumb", { level: depth >= 2 ? depth - 2 : null });
    return;
  }
  walkList(event);
});

loop();
