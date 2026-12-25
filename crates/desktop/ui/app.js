// spacehound's window. It only draws what the Rust side sends and asks it to
// act. Every path it sends back is one the Rust side listed, and the Rust side
// checks it again. Removing needs a token the Rust side handed out for that
// confirmation, so an old dialog cannot act on something else.
"use strict";

// A script error shows up on the page instead of leaving it blank.
window.addEventListener("error", (event) => {
  const line = document.getElementById("subtitle");
  if (line) line.textContent = t("web.crashed", { error: event.message });
});

const invoke = window.__TAURI__.core.invoke;
// Polling: quick while something moves, slow once nothing has changed for a
// while, slower still while the window is hidden. A command polls at once.
const POLL_FAST_MS = 150;
const POLL_IDLE_MS = 1000;
const POLL_HIDDEN_MS = 5000;
const QUIET_POLLS = 10; // unchanged polls before slowing down (1.5 s)

let view = null;
let stamp = null;        // stamp of the view on screen, sent back with each poll
let quietPolls = 0;      // polls in a row that brought nothing new
let pollTimer = null;
let pollAgain = false;   // a command finished while a poll was on its way
let drawAfterCall = false; // a command finished: draw once even if the view is the same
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
let asMap = false;       // the item list is drawn as a map
let findCalls = 0;       // searches sent and not answered yet
let findQuiet = true;    // the view on screen was asked for with no search on its way
let sentQuery = "";      // the search last sent, or last set by the Rust side
let themeChoice = "system"; // the theme setting: "system", "light" or "dark"
let tourOffered = false; // the first-run tour was shown this session
let tourPage = 0;
let lastStatus = "";     // last line read out by screen readers
let strings = {};        // every text the page shows itself, in the language spoken now
let stringsLang = "";    // the language `strings` is in
let sortLabels = "";     // the order choices the sort menu holds, to fill it again in another language

const $ = (id) => document.getElementById(id);

// ---- words ---------------------------------------------------------------------
// The page's own words come from the same catalog as the Rust side's (one
// source of truth); what the Rust side sends is already in the language.

/** A text by id, with each {name} filled in; the id itself if it is missing, so a slip shows. */
function t(id, params) {
  const template = strings[id] || id;
  if (!params) return template;
  let out = "";
  let rest = template;
  for (let start = rest.indexOf("{"); start >= 0; start = rest.indexOf("{")) {
    out += rest.slice(0, start);
    const end = rest.indexOf("}", start);
    const name = end > start ? rest.slice(start + 1, end) : "";
    if (end > start && name in params) {
      const value = String(params[name]);
      out = elide(out, value);
      out += value;
      rest = rest.slice(end + 1);
    } else {
      out += "{";
      rest = rest.slice(start + 1);
    }
  }
  return out + rest;
}

/** The id's .one or .other text for a count of n, with {n} filled in. French counts 0 as one. */
function tn(id, n, params) {
  const one = stringsLang === "fr" ? n === 0 || n === 1 : n === 1;
  return t(id + (one ? ".one" : ".other"), { ...params, n });
}

/** French writes "d'Opera", not "de Opera", as the Rust side does. */
function elide(out, value) {
  const vowel = value.length > 0 && "aeiouAEIOUéÉèÈêÊàÀâÂîÎôÔûÛ".includes(value[0]);
  if (!vowel || !(out.endsWith("de ") || out.endsWith("De "))) return out;
  const before = out.slice(0, -3);
  if (before && !" '(".includes(before[before.length - 1])) return out;
  return out.slice(0, -1).slice(0, -1) + "'";
}

/** Puts the page's fixed words in the language: data-t is the text, the others its attributes. */
function translatePage() {
  for (const node of document.querySelectorAll("[data-t]")) node.textContent = t(node.dataset.t);
  for (const node of document.querySelectorAll("[data-t-title]")) node.title = t(node.dataset.tTitle);
  for (const node of document.querySelectorAll("[data-t-label]")) node.setAttribute("aria-label", t(node.dataset.tLabel));
  for (const node of document.querySelectorAll("[data-t-hint]")) node.placeholder = t(node.dataset.tHint);
}

/** Fetches the words for `lang` and redraws the fixed parts of the page in them. */
async function loadStrings(lang) {
  strings = await invoke("strings");
  stringsLang = lang;
  document.documentElement.lang = lang;
  translatePage();
  if (!$("tour").hidden) showTourPage(tourPage);
}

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
  // A style, not an attribute, so a theme's colour token works too.
  svg.style.stroke = color;
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG, "path");
  path.setAttribute("d", ICONS[name]);
  svg.appendChild(path);
  return svg;
}

// ---- theme -----------------------------------------------------------------------
// Light or dark as chosen in the settings, or as Windows is. The page's
// colours are tokens in style.css; this only says which set applies.

const lightWindows = window.matchMedia("(prefers-color-scheme: light)");

function applyTheme() {
  const theme = themeChoice === "system" ? (lightWindows.matches ? "light" : "dark") : themeChoice;
  document.documentElement.dataset.theme = theme;
}
lightWindows.addEventListener("change", applyTheme);
applyTheme();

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
    drawAfterCall = true;
    wake();
  }
}

let polling = false;
async function refresh() {
  if (polling) return;
  polling = true;
  // Taken now: a command that finishes during this poll draws on the next one.
  const drawAnyway = drawAfterCall;
  drawAfterCall = false;
  // A view asked for while a search is on its way may not know it yet.
  const quiet = findCalls === 0;
  try {
    const reply = await invoke("poll", { since: stamp });
    const next = reply.view;
    if (!next) {
      quietPolls++;
      // Its error, or a closed note coming back, is drawn even if the view is the same.
      if (drawAnyway && view) render();
    } else {
      quietPolls = 0;
      // A language just chosen, or the first view: the words come before the drawing.
      if (next.settings.language !== stringsLang) await loadStrings(next.settings.language);
      stamp = reply.stamp;
      view = next;
      findQuiet = quiet;
      if (view.note && view.note.text === localError) localError = "";
      render();
    }
  } catch (error) {
    localError = t("web.lost", { error: String(error) });
    if (view) render();
    else $("subtitle").textContent = localError;
  } finally {
    polling = false;
  }
}

function pollDelay() {
  if (document.hidden) return POLL_HIDDEN_MS;
  return quietPolls < QUIET_POLLS ? POLL_FAST_MS : POLL_IDLE_MS;
}

function loop() {
  clearTimeout(pollTimer);
  pollTimer = null;
  refresh().finally(() => {
    const delay = pollAgain ? 0 : pollDelay();
    pollAgain = false;
    pollTimer = setTimeout(loop, delay);
  });
}

/** Something happened: poll now, and quickly for a while. */
function wake() {
  quietPolls = 0;
  if (polling) {
    pollAgain = true;
  } else {
    clearTimeout(pollTimer);
    pollTimer = setTimeout(loop, 0);
  }
}

document.addEventListener("visibilitychange", () => {
  if (!document.hidden) wake();
});

// ---- drawing -------------------------------------------------------------------

function render() {
  if (!view) return;
  if (view.settings.theme !== themeChoice) {
    themeChoice = view.settings.theme;
    applyTheme();
  }
  renderSidebar();
  renderHeader();
  renderBanners();
  renderBar();
  renderCategories();
  renderDetail();
  renderBasket();
  renderResult();
  renderStatus();
  if (!$("settings").hidden) renderKept();
  offerTour();
  restoreFocus();
}

const OVERLAYS = ["dialog", "result", "settings", "tour"];

/** True while a dialog is over the app. */
function dialogOpen() {
  return OVERLAYS.some((id) => !$(id).hidden);
}

/** Reads out a note, an error or a result once, for screen readers; the banners show them. */
function renderStatus() {
  let line = localError || (view.note ? view.note.text : "");
  if (view.result && view.result.id !== hiddenResult) line = view.result.title + ". " + view.result.line;
  if (line && line !== lastStatus) $("status").textContent = line;
  lastStatus = line;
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

/** How full a drive's meter looks: its colours are the theme's. */
function meterClass(share) {
  if (share >= 0.8) return "full";
  if (share >= 0.6) return "high";
  return "";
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
    fill.className = meterClass(drive.share);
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
  label.title = view.dry_run_forced ? t("web.dry_forced") : "";
  $("rescan").disabled = !!view.busy;
  $("rescan-label").textContent = view.drive ? t("web.rescan_drive", { drive: view.drive }) : t("web.rescan");
  $("version").textContent = "spacehound " + view.version;
}

function renderHeader() {
  const title = $("title");
  title.replaceChildren(document.createTextNode(view.title));
  if (view.dry_run && !view.demo) title.appendChild(el("span", "badge dry", t("mode.dry")));
  $("subtitle").textContent = view.subtitle;
  $("subtitle").title = view.subtitle;
  $("growth").textContent = view.growth || "";
  $("growth").hidden = !view.growth;

  const safe = $("safe");
  safe.replaceChildren();
  safe.className = "";
  if (view.safe) {
    safe.className = "safe-box";
    const words = el("span");
    words.append(el("span", "safe-size", view.safe.total), el("span", "safe-word", " " + t("web.safe_to_clear")));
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
  if (kind.startsWith("scan")) box.appendChild(el("span", "sweep"));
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
    close.setAttribute("aria-label", t("web.close"));
    box.appendChild(close);
  }
  return box;
}

function renderBanners() {
  const box = $("banners");
  box.replaceChildren();
  if (view.dry_run_text) box.appendChild(banner("dry", view.dry_run_text, null));
  if (view.look_only) box.appendChild(banner("warn", t("web.look_only", { why: view.look_only }), null));
  if (view.busy) box.appendChild(banner("work", view.busy, view.busy_path));
  // A scan kept from an earlier run is on screen while the fresh one runs: said apart, in amber.
  else if (view.scanning) box.appendChild(banner(view.kept ? "scan kept" : "scan", view.progress, view.current));
  if (localError) {
    box.appendChild(banner("error", localError, null, () => { localError = ""; render(); }));
  } else if (view.note && view.note.text !== hiddenNote) {
    const text = view.note.text;
    box.appendChild(banner(view.note.error ? "error" : "info note", text, null, () => { hiddenNote = text; render(); }));
  }
  if (view.bin && view.bin.text !== hiddenBin) {
    const text = view.bin.text;
    const empty = { label: t("web.empty_bin"), cls: "danger", disabled: !view.bin.can_empty, onClick: () => askClear(["trash"]) };
    box.appendChild(banner("warn bin", text, null, () => { hiddenBin = text; render(); }, empty));
  }
  if (view.unreadable && view.unreadable !== hiddenUnreadable) {
    const text = view.unreadable;
    const restart = view.can_elevate ? { label: t("web.restart_admin"), disabled: !!view.busy, onClick: () => call("restart_as_admin") } : null;
    box.appendChild(banner("info", text, null, () => { hiddenUnreadable = text; render(); }, restart));
  }
  if (view.freed && !view.busy) box.appendChild(el("div", "hint", view.freed));
}

function renderBar() {
  const bar = $("bar");
  bar.replaceChildren();
  bar.setAttribute("aria-label", t("web.bar_label", { free: view.free_text }));
  const shown = view.categories.filter((cat) => cat.share >= 0.0005);
  // One Tab stop for the whole bar: the block with the focus, else the open category's, else the first.
  const held = wantFocus && wantFocus.startsWith("seg:") ? wantFocus.slice(4) : null;
  const stop = (shown.find((c) => c.id === held) || shown.find((c) => c.selected) || shown[0] || {}).id;
  for (const cat of shown) {
    const seg = button("seg" + (cat.selected ? " selected" : ""), null, () => call("select", { category: cat.id }));
    keyed(seg, "seg:" + cat.id);
    seg.tabIndex = cat.id === stop ? 0 : -1;
    seg.style.width = (cat.share * 100).toFixed(2) + "%";
    seg.style.background = cat.color;
    seg.title = cat.name + " " + cat.size;
    seg.setAttribute("aria-label", t("web.seg_label", { name: cat.name, size: cat.size, pct: Math.round(cat.share * 100) }));
    seg.setAttribute("aria-pressed", String(cat.selected));
    seg.addEventListener("mouseenter", () => { hover = cat.name + " · " + cat.size; renderHint(); });
    seg.addEventListener("mouseleave", () => { hover = null; renderHint(); });
    seg.addEventListener("focus", () => { hover = cat.name + " · " + cat.size; renderHint(); });
    seg.addEventListener("blur", () => { hover = null; renderHint(); });
    bar.appendChild(seg);
  }
  const free = el("div", "seg free");
  free.title = view.free_text;
  free.setAttribute("aria-hidden", "true");
  bar.appendChild(free);
  renderHint();
}

/** Left and Right move between the bar's blocks, Home and End to its ends. */
$("bar").addEventListener("keydown", (event) => {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key) || event.altKey || event.ctrlKey) return;
  const segs = [...$("bar").querySelectorAll("button.seg")];
  const i = segs.indexOf(document.activeElement);
  if (i < 0) return;
  event.preventDefault();
  const next = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: segs.length - 1 }[event.key];
  const target = segs[Math.min(Math.max(next, 0), segs.length - 1)];
  for (const seg of segs) seg.tabIndex = seg === target ? 0 : -1;
  target.focus();
});

function renderHint() {
  const hint = $("bar-hint");
  hint.textContent = hover || t("web.bar_hint");
  hint.title = hover ? "" : t("web.bar_hint_more");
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
    if (cat.safe) label.appendChild(el("span", "tag-safe", t("web.safe")));
    row.append(swatch, label, el("span", "cat-size", cat.size));
    box.appendChild(row);
  }
  // Not a category: files from all of them.
  const largest = view.detail.largest;
  const row = keyed(button("cat" + (largest ? " selected" : ""), null, () => call("largest")), "cat:largest");
  if (largest) row.setAttribute("aria-current", "true");
  row.append(icon("file", "var(--faint)"), el("span", "cat-name", t("largest.name")));
  box.append(el("div", "divider"), row);
}

function renderDetail() {
  const d = view.detail;
  const box = $("detail-head");
  box.replaceChildren();

  // Breadcrumb, then the title on one line with its facts in a smaller line
  // under it, then what this is on one line (all of it in the tooltip): the
  // item list below keeps its room even with long titles and blurbs.
  if (d.crumbs.length > 0) {
    const crumbs = el("nav", "crumbs");
    crumbs.setAttribute("aria-label", t("web.crumbs"));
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
  title.id = "detail-title";
  const words = el("span", "title-text", name);
  words.appendChild(el("span", "rest", " · " + d.size));
  words.title = name + " · " + d.size;
  title.appendChild(words);
  if (!d.crumbs.length && d.tier) {
    const tier = el("span", "tier " + d.tier_kind, d.tier);
    tier.title = d.tier_about;
    title.appendChild(tier);
  }
  const facts = el("div", "facts");
  facts.appendChild(el("span", null, d.share));
  if (d.junk) facts.append(" · ", el("span", "junk", t("web.junk_size", { size: d.junk })));
  if (d.unused) facts.append(" · ", el("span", "unused", t("web.unused_size", { size: d.unused })));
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
    filter.setAttribute("aria-label", t("web.filter"));
    const all = keyed(button(d.junk_only ? "" : "on", t("web.all"), () => call("filter", { junk: false })), "filter:all");
    const junk = keyed(button(d.junk_only ? "on" : "", t("web.junk_unused"), () => call("filter", { junk: true })), "filter:junk");
    all.setAttribute("aria-pressed", String(!d.junk_only));
    junk.setAttribute("aria-pressed", String(d.junk_only));
    filter.append(all, junk);
    actions.appendChild(filter);
  }
  head.append(left, actions);
  box.append(head);
  // What this is, and how many items, on one line, with the order and List or Map.
  $("about-text").textContent = d.about;
  $("about-text").title = d.about;
  $("count").textContent = d.count;

  renderFinder(d);

  // The list, in its own scrolling box. A different list starts at the top.
  const list = $("detail-list");
  const id = JSON.stringify([view.drive, d.category, d.largest, d.junk_only, d.crumbs, d.find.query, d.find.sort, d.find.kinds, asMap]);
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
  if (asMap && d.filters) {
    list.replaceChildren(map(d, list));
    return;
  }
  const items = el("div", "items");
  if (d.quick && !d.junk_only) items.appendChild(quickWins(d.quick, d.color));
  if (d.empty) items.appendChild(emptyLine(d));
  const cards = el("div", "items");
  cards.setAttribute("role", "list");
  cards.setAttribute("aria-label", d.count);
  for (const item of d.items) cards.appendChild(card(item, item.path === d.focus, d.color));
  if (d.items.length) items.appendChild(cards);
  if (d.more) items.appendChild(el("div", "more", d.more));
  list.replaceChildren(items);
}

/** Why the list is empty; a search that found nothing comes with the way out. */
function emptyLine(d) {
  const line = el("div", "empty", d.empty);
  if (d.find.narrows) line.appendChild(keyed(button("link", t("web.show_everything"), () => sendFind({ query: "", kinds: [] })), "find:reset"));
  return line;
}

// ---- finding things -----------------------------------------------------------------
// The search box, the kinds, the order and List or Map stay on the page across
// redraws; the Rust side narrows and orders the list, so what it may act on is
// what is shown.

/** Sends the search, the order and the kinds, changed by `change`. */
function sendFind(change) {
  const f = view.detail.find;
  const next = {
    query: $("search").value,
    sort: $("sort").value || f.sort,
    kinds: f.kinds.filter((k) => k.on).map((k) => k.id),
    ...change,
  };
  if (change && "query" in change) $("search").value = change.query;
  sentQuery = next.query;
  findCalls += 1;
  call("find", next).finally(() => { findCalls -= 1; });
}

function renderFinder(d) {
  $("finder").hidden = !d.filters;
  $("list-tools").hidden = !d.filters;
  if (!d.filters) return;
  // The Rust side starts a new list unsearched: take its search only when no search is on its way.
  if (findQuiet && findCalls === 0 && d.find.query !== sentQuery) {
    sentQuery = d.find.query;
    $("search").value = d.find.query;
  }
  const sort = $("sort");
  const labels = d.find.sorts.map((choice) => choice.label).join("\n");
  if (labels !== sortLabels) {
    sortLabels = labels;
    const chosen = sort.value;
    sort.replaceChildren(...d.find.sorts.map((choice) => new Option(choice.label, choice.id)));
    if (chosen) sort.value = chosen;
  }
  if (findCalls === 0 && sort.value !== d.find.sort) sort.value = d.find.sort;
  const chips = $("chips");
  chips.replaceChildren();
  for (const kind of d.find.kinds) {
    const chip = keyed(button("chip", kind.label, () => {
      const kinds = d.find.kinds.filter((k) => k.on !== (k.id === kind.id)).map((k) => k.id);
      sendFind({ kinds });
    }), "chip:" + kind.id);
    chip.setAttribute("aria-pressed", String(kind.on));
    chips.appendChild(chip);
  }
  $("as-list").setAttribute("aria-pressed", String(!asMap));
  $("as-map").setAttribute("aria-pressed", String(asMap));
}

$("search").addEventListener("input", () => sendFind({ query: $("search").value }));
$("sort").addEventListener("change", () => sendFind({ sort: $("sort").value }));
function showAs(map) {
  asMap = map;
  render();
}
$("as-list").addEventListener("click", () => showAs(false));
$("as-map").addEventListener("click", () => showAs(true));

// ---- the map ----------------------------------------------------------------------
// The items on screen as boxes sized by what they hold, laid out squarified
// (Bruls, Huizing and van Wijk) so the boxes stay close to square and easy
// to click. A folder's box opens it; a file's shows it in the list.

/** Rectangles for `sizes` (largest first) filling w by h, in the same order. */
function squarify(sizes, w, h) {
  const total = sizes.reduce((a, b) => a + b, 0);
  const out = [];
  if (!total || w <= 0 || h <= 0) return out;
  const scale = (w * h) / total;
  const areas = sizes.map((s) => s * scale);
  let free = { x: 0, y: 0, w, h };
  // The worst aspect ratio of a row of areas laid along a side.
  const worst = (row, side) => {
    const sum = row.reduce((a, b) => a + b, 0);
    return Math.max((side * side * Math.max(...row)) / (sum * sum), (sum * sum) / (side * side * Math.min(...row)));
  };
  // Lays a row along the shorter side of what is left, and returns what is left after it.
  const place = (row) => {
    const sum = row.reduce((a, b) => a + b, 0);
    if (free.w >= free.h) {
      const width = sum / free.h;
      let y = free.y;
      for (const a of row) { out.push({ x: free.x, y, w: width, h: a / width }); y += a / width; }
      free = { x: free.x + width, y: free.y, w: free.w - width, h: free.h };
    } else {
      const height = sum / free.w;
      let x = free.x;
      for (const a of row) { out.push({ x, y: free.y, w: a / height, h: height }); x += a / height; }
      free = { x: free.x, y: free.y + height, w: free.w, h: free.h - height };
    }
  };
  let row = [];
  for (let i = 0; i < areas.length;) {
    const side = Math.min(free.w, free.h);
    if (!row.length || worst([...row, areas[i]], side) <= worst(row, side)) {
      row.push(areas[i]);
      i += 1;
    } else {
      place(row);
      row = [];
    }
  }
  if (row.length) place(row);
  return out;
}

/** A box's colour says its label, as the tags do; else a folder has its category's colour. */
function tileColor(item, color) {
  const byTag = { junk: "var(--red)", unused: "var(--amber)", system: "var(--system)", app: "var(--link)" };
  return byTag[item.tag] || (item.dir ? color : "var(--faint)");
}

function map(d, list) {
  const box = el("div", "items");
  if (d.empty || !d.items.length) {
    box.appendChild(emptyLine(d));
    return box;
  }
  const note = el("div", "map-note", t("web.map_note") + (d.not_shown ? " · " + d.not_shown : ""));
  const style = getComputedStyle(list);
  const width = list.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  const height = Math.max(240, list.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom) - 30);
  const area = el("div", "map");
  area.setAttribute("role", "group");
  area.setAttribute("aria-label", t("web.map_of", { count: d.count }));
  area.style.height = height + "px";
  const items = d.items.filter((i) => i.bytes > 0).sort((a, b) => b.bytes - a.bytes);
  const rects = squarify(items.map((i) => i.bytes), width, height);
  items.forEach((item, i) => {
    const r = rects[i];
    if (!r || r.w < 3 || r.h < 3) return;
    const label = item.name + (item.dir ? "\\" : "") + " · " + item.size + " · " + item.pct;
    const tile = keyed(button("tile" + (item.path === d.focus ? " open" : ""), null, () => {
      if (item.dir) {
        call("open", { path: item.path });
      } else {
        asMap = false;
        call("focus", { path: item.path });
      }
    }), "tile:" + item.path);
    tile.style.left = r.x + "px";
    tile.style.top = r.y + "px";
    tile.style.width = r.w + "px";
    tile.style.height = r.h + "px";
    tile.style.background = "color-mix(in srgb, " + tileColor(item, d.color) + " 30%, var(--panel))";
    tile.title = label;
    tile.setAttribute("aria-label", t(item.dir ? "web.tile_folder" : "web.tile_file", { label }));
    // Too small to read or to aim at: drawn, but left out of Tab.
    if (r.w < 24 || r.h < 16) tile.tabIndex = -1;
    if (r.w >= 48 && r.h >= 20) tile.appendChild(el("span", "tile-name", item.name + (item.dir ? "\\" : "")));
    if (r.w >= 56 && r.h >= 36) tile.appendChild(el("span", "tile-size", item.size));
    area.appendChild(tile);
  });
  box.append(area, note);
  return box;
}

// The map is laid out for the list's size: lay it out again when that changes.
// The tiles are new nodes, so the focused one is found again by its key.
new ResizeObserver(() => {
  if (!asMap || !view) return;
  renderDetail();
  restoreFocus();
}).observe($("detail-list"));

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
  // Not from a scan kept from an earlier run: what it lists may be gone.
  box.disabled = !view.can_pick && !picked;
  if (view.kept && !picked) box.title = t("web.after_scan");
  box.setAttribute("aria-label", t(picked ? "web.in_basket_of" : "web.add_of", { name: label }));
  if (!box.title) box.title = picked ? t("web.in_basket") : t("web.add");
  box.addEventListener("click", (event) => event.stopPropagation());
  box.addEventListener("change", () => call("pick", { path, on: box.checked }));
  return box;
}

/** Developer quick wins: project folders that rebuild, to pick, and WSL and Docker disks, with how to shrink them. */
function quickWins(q, color) {
  const box = el("section", "quick");
  box.setAttribute("aria-label", t("web.quick_wins"));
  const head = el("div", "quick-head");
  head.append(el("span", "quick-title", t("web.quick_wins")), el("span", "faint", q.title));
  box.appendChild(head);
  for (const f of q.folders) {
    const row = el("div", "quick-row");
    if (f.why_not) row.appendChild(el("span", "pick-space"));
    else row.appendChild(pickBox(f.path, f.picked, f.name));
    row.appendChild(icon("folder", color));
    const words = el("div", "quick-words");
    const line = el("div", "row");
    line.append(el("span", "name", f.name + "\\"), el("span", "place", f.place));
    const why = el("div", "small", f.why_not ? t("web.cant_remove", { why: f.why_not }) : f.reason);
    if (f.used) why.append(" · ", el("span", f.stale ? "stale" : null, f.used));
    words.append(line, why);
    row.append(words, el("span", "size", f.size));
    box.appendChild(row);
  }
  if (q.disks_title) box.appendChild(el("div", "quick-sub faint", q.disks_title));
  for (const disk of q.disks) {
    const row = el("div", "quick-row disk");
    row.appendChild(el("span", "pick-space"));
    row.appendChild(icon("file", "var(--faint)"));
    const words = el("div", "quick-words");
    const line = el("div", "row");
    line.append(el("span", "name", disk.name), el("span", "tag system", disk.kind));
    const open = openSteps.has(disk.path);
    const how = keyed(button("link", open ? t("web.hide_steps") : t("web.how_to_shrink"), () => {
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
      words.appendChild(el("div", "small", t("web.runs_none")));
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
  const empty = keyed(button("link", t("web.empty_basket"), () => call("clear_basket")), "basket:clear");
  empty.disabled = !!view.busy;
  const go = keyed(button("btn warn", t("web.review_remove"), () => askBasket()), "basket:go");
  go.disabled = !view.can_act;
  if (!view.can_act) go.title = view.scanning ? t("web.after_scan") : t("refuse.wait_removal");
  bar.append(empty, go);
}

function card(item, open, color) {
  const box = el("div", "card" + (open ? " open" : "") + (item.removing ? " gone" : ""));
  // Every card takes the focus, the open one too, so the arrow keys can walk the list.
  keyed(box, "item:" + item.path);
  box.tabIndex = 0;
  box.setAttribute("role", "listitem");
  // What a screen reader says on reaching it; the open one's buttons follow inside.
  const said = [item.dir ? t("web.folder_named", { name: item.name }) : item.name, item.size, item.tag_text, item.used, item.picked ? t("web.in_basket_said") : ""];
  box.setAttribute("aria-label", said.filter(Boolean).join(", "));
  if (open) box.setAttribute("aria-current", "true");
  if (!open) box.addEventListener("click", () => call("focus", { path: item.path }));
  box.addEventListener("keydown", (event) => {
    if (event.target !== box || (event.key !== "Enter" && event.key !== " ")) return;
    event.preventDefault();
    if (!open) call("focus", { path: item.path });
  });
  if (item.dir) box.addEventListener("dblclick", () => call("open", { path: item.path }));

  const top = el("div", "row item-row");
  if (item.pickable && !view.look_only) top.appendChild(pickBox(item.path, item.picked, item.name));
  top.appendChild(icon(item.dir ? "folder" : "file", item.dir ? color : "var(--faint)"));
  const shown = el("span", "name", item.name + (item.dir ? "\\" : ""));
  shown.title = item.name;
  top.appendChild(shown);
  if (item.place) {
    const place = el("span", "place", item.place);
    place.title = item.place;
    top.appendChild(place);
  }
  if (item.tag) top.appendChild(el("span", "tag " + item.tag, item.tag_text));
  if (!open && item.used) top.appendChild(el("span", "small" + (item.stale ? " stale" : ""), item.used));
  // Size and share stay together, so a long row never leaves the share alone on a line.
  const amount = el("span", "amount");
  amount.append(el("span", "size", item.size), el("span", "pct", item.pct));
  top.appendChild(amount);
  box.appendChild(top);

  if (open) {
    // The reason leaves out the date; the usage line gives it.
    if (item.reason) box.appendChild(el("div", "small", item.reason));
    if (item.used) box.appendChild(el("div", "small" + (item.stale ? " stale" : ""), item.used));
    if (item.grew) box.appendChild(el("div", "small", item.grew));
  }
  if (item.culprit && (open || item.telling)) box.appendChild(culpritLine(item, open));
  if (open) box.appendChild(actionRow(item));
  return box;
}

/** The word for a tag the Rust side names by its colour: "junk", "unused", "system", "app". */
function tagWord(tag) {
  const words = { junk: t("tag.junk"), unused: t("tag.unused"), system: t("tag.system"), app: t("tag.app") };
  return words[tag] || tag;
}

/** "└ mostly in app\node_modules\  31.2 GB · 77%  junk  Go there". */
function culpritLine(item, open) {
  const c = item.culprit;
  const line = el("div", "culprit");
  if (c.pending) {
    line.appendChild(el("span", "faint", "└ " + t("ui.finding_culprit")));
    return line;
  }
  if (c.spread.length) {
    line.appendChild(el("span", "faint", "└ " + t("ui.spread_out")));
    line.appendChild(el("span", null, c.spread.join("  ·  ")));
    return line;
  }
  line.appendChild(el("span", "faint", "└ " + t("ui.mostly_in")));
  line.appendChild(el("span", null, c.path));
  line.appendChild(el("span", null, c.size + " · " + c.pct));
  if (c.tag) line.appendChild(el("span", c.tag, tagWord(c.tag)));
  if (open) line.appendChild(keyed(button("link", t("web.go_there"), () => call("culprit", { path: item.path })), "item-act:culprit:" + item.path));
  return line;
}

function actionRow(item) {
  const row = el("div", "actions");
  if (item.removing) {
    row.appendChild(el("span", "why", item.for_good ? t("web.deleting") : t("web.moving_to_bin")));
    return row;
  }
  if (item.dir) row.appendChild(keyed(button("btn", t("web.open"), () => call("open", { path: item.path })), "item-act:open:" + item.path));
  row.appendChild(keyed(button("btn", t("web.show_in_explorer"), () => call("reveal", { path: item.path })), "item-act:reveal:" + item.path));
  if (view.look_only) return row;
  if (item.removable) {
    const remove = button("btn " + (item.for_good ? "danger" : "warn"), item.remove_label, () => askRemove(item.path));
    keyed(remove, "item-act:remove:" + item.path);
    remove.disabled = !view.can_act;
    if (!view.can_act) remove.title = view.scanning ? t("web.after_scan") : t("refuse.wait_removal");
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
    row.appendChild(el("span", "why", t("web.cant_remove", { why: item.why_not })));
  }
  // null: this item cannot go on the list of what to always keep.
  if (item.keep !== null) {
    const keep = item.keep
      ? button("btn", t("button.unkeep"), () => call("stop_keeping", { path: item.path }))
      : button("btn", t("button.keep"), () => call("keep", { path: item.path }));
    keep.disabled = !!view.busy;
    row.appendChild(keyed(keep, "item-act:keep:" + item.path));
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
    const kind = target.failed ? "failed" : target.went;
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
  // Waits for any other dialog to close.
  const other = ["dialog", "settings", "tour"].some((id) => !$(id).hidden);
  if (!r || r.id === hiddenResult || other) {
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

// ---- settings ----------------------------------------------------------------------

let shownKept = null; // the list of what to always keep, as last drawn
let settingsOpener = null; // the button that opened the settings, to go back to

function openSettings() {
  if (!view || dialogOpen()) return;
  settingsOpener = document.activeElement;
  const s = view.settings;
  for (const radio of document.querySelectorAll('input[name="theme"]')) radio.checked = radio.value === s.theme;
  const language = $("language");
  language.replaceChildren(...s.languages.map((l) => new Option(l.label, l.id)));
  language.value = s.language;
  renderKept();
  $("settings").hidden = false;
  $("app").inert = true;
  (document.querySelector('input[name="theme"]:checked') || $("settings-done")).focus();
}

/** What to always keep, each with a button to stop: redrawn only when the list changed. */
function renderKept() {
  const kept = view.settings.kept;
  const now = JSON.stringify([kept, !!view.busy, t("button.unkeep")]);
  if (now === shownKept) return;
  shownKept = now;
  const list = $("kept");
  const hadFocus = list.contains(document.activeElement);
  list.replaceChildren(...kept.map((k) => {
    const line = el("li");
    const path = el("span", "path", k.text);
    path.title = k.path;
    const stop = button("btn small-btn", t("button.unkeep"), () => call("stop_keeping", { path: k.path }));
    stop.setAttribute("aria-label", t("web.unkeep_named", { name: k.text }));
    stop.disabled = !!view.busy;
    line.append(path, stop);
    return line;
  }));
  $("kept-none").hidden = kept.length > 0;
  // The button pressed went with its line.
  if (hadFocus) $("settings-done").focus();
}

function closeSettings() {
  if ($("settings").contains(document.activeElement)) document.activeElement.blur();
  $("settings").hidden = true;
  $("app").inert = false;
  if (settingsOpener && settingsOpener.isConnected) settingsOpener.focus();
  else restoreFocus();
}

for (const radio of document.querySelectorAll('input[name="theme"]')) {
  radio.addEventListener("change", () => {
    if (!radio.checked) return;
    // At once, before the Rust side answers.
    themeChoice = radio.value;
    applyTheme();
    call("set_theme", { theme: radio.value });
  });
}
$("language").addEventListener("change", () => call("set_language", { language: $("language").value }));
$("open-settings").addEventListener("click", openSettings);
$("settings-done").addEventListener("click", closeSettings);
$("settings").addEventListener("click", (event) => {
  if (event.target === $("settings")) closeSettings();
});

// ---- the tour --------------------------------------------------------------------
// Three short screens on the first start, and whenever the ? button asks:
// what the labels mean, what is never touched, and what dry run does.

let tourOpener = null;

function tourPages() {
  return [...$("tour").querySelectorAll(".tour-page")];
}

function showTourPage(page) {
  const pages = tourPages();
  tourPage = Math.min(Math.max(page, 0), pages.length - 1);
  pages.forEach((p, i) => { p.hidden = i !== tourPage; });
  $("tour").querySelector(".dialog").setAttribute("aria-labelledby", "tour-title-" + tourPage);
  $("tour-step").textContent = t("web.tour_step", { at: tourPage + 1, total: pages.length });
  [...$("tour-dots").children].forEach((dot, i) => dot.classList.toggle("on", i === tourPage));
  $("tour-back").disabled = tourPage === 0;
  const last = tourPage === pages.length - 1;
  $("tour-next").textContent = last ? t("web.done") : t("web.next");
  $("tour-skip").hidden = last;
}

function openTour() {
  if (dialogOpen()) return;
  tourOffered = true;
  tourOpener = document.activeElement;
  showTourPage(0);
  $("tour").hidden = false;
  $("app").inert = true;
  $("tour-next").focus();
}

/** Closes the tour, skipped or finished: it is not shown again on its own. */
function closeTour() {
  if ($("tour").contains(document.activeElement)) document.activeElement.blur();
  $("tour").hidden = true;
  $("app").inert = false;
  if (view && view.settings.tour) call("tour_seen");
  if (tourOpener && tourOpener.isConnected && tourOpener !== document.body) tourOpener.focus();
  else restoreFocus();
}

/** Shows the tour on the first start, once. */
function offerTour() {
  if (!tourOffered && view.settings.tour && !dialogOpen()) openTour();
}

$("open-tour").addEventListener("click", openTour);
$("tour-skip").addEventListener("click", closeTour);
$("tour-back").addEventListener("click", () => {
  showTourPage(tourPage - 1);
  // Back is disabled on the first page: the focus moves on rather than being lost.
  if ($("tour-back").disabled) $("tour-next").focus();
});
$("tour-next").addEventListener("click", () => {
  if (tourPage === tourPages().length - 1) closeTour();
  else showTourPage(tourPage + 1);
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
  if (!$("settings").hidden) {
    if (event.key === "Escape") closeSettings();
    return;
  }
  if (!$("tour").hidden) {
    if (event.key === "Escape") closeTour();
    else if (event.key === "ArrowRight" && !event.altKey) $("tour-next").click();
    else if (event.key === "ArrowLeft" && !event.altKey && tourPage > 0) $("tour-back").click();
    return;
  }
  // Ctrl+F goes to the search box above the list.
  if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === "f" && !$("finder").hidden) {
    event.preventDefault();
    $("search").focus();
    $("search").select();
    return;
  }
  // Typing in the search box is typing, not moving around.
  if (event.target === $("search")) return;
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
