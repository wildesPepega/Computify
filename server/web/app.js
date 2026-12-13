// cctyt web dashboard. All text from the server is inserted with textContent (no HTML).
// Live updates come as Server-Sent Events (/api/web/events); clicks change the page at once
// (optimistic) and the next event from the computer confirms or corrects it.
"use strict";
const $ = (id) => document.getElementById(id);
const enc = encodeURIComponent;

// ------------------------------------------------------------------ icons --
const ICONS = {
  play: "M8 5v14l11-7z",
  pause: "M6 19h4V5H6v14zm8-14v14h4V5h-4z",
  next: "M6 18l8.5-6L6 6v12zM16 6v12h2V6h-2z",
  prev: "M6 6h2v12H6zm3.5 6l8.5 6V6z",
  shuffle: "M10.59 9.17L5.41 4 4 5.41l5.17 5.17 1.42-1.41zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4h-5.5zm.33 9.41l-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04-3.13-3.13z",
  repeat: "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z",
  repeatOne: "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z",
  heart: "M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z",
  heartO: "M16.5 3c-1.74 0-3.41.81-4.5 2.09C10.91 3.81 9.24 3 7.5 3 4.42 3 2 5.42 2 8.5c0 3.78 3.4 6.86 8.55 11.54L12 21.35l1.45-1.32C18.6 15.36 22 12.28 22 8.5 22 5.42 19.58 3 16.5 3zm-4.4 15.55l-.1.1-.1-.1C7.14 14.24 4 11.39 4 8.5 4 6.5 5.5 5 7.5 5c1.54 0 3.04.99 3.57 2.36h1.87C13.46 5.99 14.96 5 16.5 5c2 0 3.5 1.5 3.5 3.5 0 2.89-3.14 5.74-7.9 10.05z",
  queue: "M15 6H3v2h12V6zm0 4H3v2h12v-2zM3 16h8v-2H3v2zM17 6v8.18c-.31-.11-.65-.18-1-.18-1.66 0-3 1.34-3 3s1.34 3 3 3 3-1.34 3-3V8h3V6h-5z",
  addq: "M14 10H3v2h11v-2zm0-4H3v2h11V6zm4 8v-4h-2v4h-4v2h4v4h2v-4h4v-2h-4zM3 16h7v-2H3v2z",
  next1: "M3 10h11v2H3zm0-4h11v2H3zm0 8h7v2H3zm13-1v8l6-4z",
  mic: "M12 14c1.66 0 3-1.34 3-3V5c0-1.66-1.34-3-3-3S9 3.34 9 5v6c0 1.66 1.34 3 3 3zm5.3-3c0 3-2.54 5.1-5.3 5.1S6.7 14 6.7 11H5c0 3.41 2.72 6.23 6 6.72V21h2v-3.28c3.28-.48 6-3.3 6-6.72h-1.7z",
  vol: "M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z",
  disc: "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 14.5c-2.49 0-4.5-2.01-4.5-4.5S9.51 7.5 12 7.5s4.5 2.01 4.5 4.5-2.01 4.5-4.5 4.5zm0-5.5c-.55 0-1 .45-1 1s.45 1 1 1 1-.45 1-1-.45-1-1-1z",
  search: "M15.5 14h-.79l-.28-.27A6.471 6.471 0 0016 9.5 6.5 6.5 0 109.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z",
  library: "M4 6H2v14c0 1.1.9 2 2 2h14v-2H4V6zm16-4H8c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm-2 5h-3v5.5a2.5 2.5 0 01-5 0 2.5 2.5 0 012.5-2.5c.57 0 1.08.19 1.5.51V5h4v2z",
  history: "M13 3a9 9 0 00-9 9H1l3.89 3.89.07.14L9 12H6c0-3.87 3.13-7 7-7s7 3.13 7 7-3.13 7-7 7c-1.93 0-3.68-.79-4.94-2.06l-1.42 1.42A8.954 8.954 0 0013 21a9 9 0 000-18zm-1 5v5l4.28 2.54.72-1.21-3.5-2.08V8H12z",
  group: "M16 11c1.66 0 2.99-1.34 2.99-3S17.66 5 16 5c-1.66 0-3 1.34-3 3s1.34 3 3 3zm-8 0c1.66 0 2.99-1.34 2.99-3S9.66 5 8 5C6.34 5 5 6.34 5 8s1.34 3 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5c0-2.33-4.67-3.5-7-3.5zm8 0c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z",
  tune: "M3 17v2h6v-2H3zM3 5v2h10V5H3zm10 16v-2h8v-2h-8v-2h-2v6h2zM7 9v2H3v2h4v2h2V9H7zm14 4v-2H11v2h10zm-6-4h2V7h4V5h-4V3h-2v6z",
  plus: "M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6v2z",
  more: "M6 10c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm12 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm-6 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z",
  close: "M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z",
  menu: "M3 18h18v-2H3v2zm0-5h18v-2H3v2zm0-7v2h18V6H3z",
  note: "M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z",
  devices: "M4 6h18V4H4c-1.1 0-2 .9-2 2v11H0v3h14v-3H4V6zm19 2h-6c-.55 0-1 .45-1 1v10c0 .55.45 1 1 1h6c.55 0 1-.45 1-1V9c0-.55-.45-1-1-1zm-1 9h-4v-7h4v7z",
  speaker: "M17 2H7c-1.1 0-2 .9-2 2v16c0 1.1.9 1.99 2 1.99L17 22c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm-5 2c1.1 0 2 .9 2 2s-.9 2-2 2c-1.11 0-2-.9-2-2s.89-2 2-2zm0 16c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5zm0-8c-1.66 0-3 1.34-3 3s1.34 3 3 3 3-1.34 3-3-1.34-3-3-3z",
};
const NS = "http://www.w3.org/2000/svg";
function icon(name) {
  const s = document.createElementNS(NS, "svg");
  s.setAttribute("viewBox", "0 0 24 24");
  s.setAttribute("class", "i");
  s.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(NS, "path");
  p.setAttribute("d", ICONS[name] || "");
  s.append(p);
  return s;
}
function setIcon(btn, name) {
  if (btn.dataset.icon === name) return;
  btn.dataset.icon = name;
  btn.replaceChildren(icon(name));
}

// ---------------------------------------------------------------- helpers --
function el(tag, props, ...kids) {
  const e = document.createElement(tag);
  const { dataset, ...rest } = props || {};
  Object.assign(e, rest);
  if (dataset) Object.assign(e.dataset, dataset);
  for (const k of kids) if (k != null) e.append(k);
  return e;
}
function iconBtn(name, title, fn, cls) {
  const b = el("button", { type: "button", className: `icon-btn ${cls || ""}`, title, onclick: (ev) => { ev.stopPropagation(); fn(ev); } });
  b.setAttribute("aria-label", title);
  b.append(icon(name));
  return b;
}
function playBtn(title, fn, playing) {
  const b = el("button", { type: "button", className: "play-btn lg", title, onclick: fn });
  b.setAttribute("aria-label", title);
  b.append(icon(playing ? "pause" : "play"));
  return b;
}
const fmt = (t) => {
  if (t == null || !isFinite(t)) return "--:--";
  t = Math.max(0, Math.floor(t));
  const h = Math.floor(t / 3600), m = Math.floor(t / 60) % 60, s = String(t % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
};
const fmtLong = (t) => {
  t = Math.round(t || 0);
  const h = Math.floor(t / 3600), m = Math.floor(t / 60) % 60;
  return h ? `${h} h ${m} min` : `${m} min`;
};
const ago = (unix) => {
  const d = Math.max(0, Date.now() / 1000 - unix);
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)} min ago`;
  if (d < 86400) return `${Math.floor(d / 3600)} h ago`;
  return `${Math.floor(d / 86400)} d ago`;
};
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const thumbUrl = (id, big) => `https://i.ytimg.com/vi/${enc(id)}/${big ? "hqdefault" : "mqdefault"}.jpg`;
const msg = (node, text, isErr) => { node.textContent = text || ""; node.classList.toggle("err", !!isErr); };
const slim = (t) => ({ id: t.id, title: t.title || "", author: t.author || "", duration: t.duration || undefined });
const ytUrl = (id) => `https://www.youtube.com/watch?v=${enc(id)}`;

// Covers: a box with a placeholder icon; the picture lies on top and is removed when it fails,
// so an empty or broken cover never shows a browser frame.
function setThumb(box, id, big, placeholder, lazy) {
  const want = id || "";
  if (box.dataset.id === want && box.firstChild) return;
  box.dataset.id = want;
  box.replaceChildren(icon(placeholder || "note"));
  if (!id) return;
  const img = el("img", { alt: "", loading: lazy ? "lazy" : "eager", draggable: false });
  img.onerror = () => img.remove();
  // YouTube answers unknown or deleted videos with a grey 120x90 picture: show the placeholder instead
  img.onload = () => { if (img.naturalWidth <= 120) img.remove(); };
  img.src = thumbUrl(id, big);
  box.append(img);
}
function thumbBox(id, cls, placeholder) {
  const d = el("div", { className: `thumb ${cls || ""}` });
  setThumb(d, id, false, placeholder, true);
  return d;
}

let toastTimer = 0;
function toast(text, isErr) {
  const t = $("toast");
  t.textContent = text;
  t.classList.toggle("err", !!isErr);
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, isErr ? 4500 : 2200);
}

async function call(method, url, body) {
  const opt = { method, headers: { "X-CCYT-Web": "1" }, credentials: "same-origin" };
  if (body !== undefined) {
    opt.headers["Content-Type"] = "application/json";
    opt.body = JSON.stringify(body);
  }
  const r = await fetch(url, opt);
  let data = {};
  try { data = await r.json(); } catch (_) { /* empty */ }
  if (!r.ok) {
    const e = new Error(data.error || r.statusText);
    e.status = r.status;
    throw e;
  }
  return data;
}

// ------------------------------------------------------------------ state --
const G = {
  me: "", computers: [], pc: localStorage.getItem("ccyt_pc") || "",
  info: null, // last "state" event: computer, role, rights, multiroom, votes
  st: null, // player state of the computer
  queue: [], shownAt: 0,
  groups: [], colors: [], admin: false,
  playlists: [], favs: new Set(), history: [],
  view: "now", pl: null, results: [], qsel: new Set(), psel: new Set(),
};
const can = (f) => !!(G.info && G.info.online && (G.info.role === "open" || (G.info.flags || []).includes(f)));
const pcLabel = () => (G.info && G.info.label) || (G.computers.find((c) => c.cid === G.pc) || {}).label || "";
const curTrack = () => {
  if (!G.st) return null;
  const t = G.queue[(G.st.idx || 0) - 1];
  if (t && (!G.st.track || t.id === G.st.track)) return t;
  return G.st.track ? (G.queue.find((x) => x.id === G.st.track) || t || null) : null;
};
const curPos = () => {
  const s = G.st;
  if (!s) return 0;
  const p = (s.pos || 0) + (s.playing && !s.buffering ? (Date.now() - G.shownAt) / 1000 : 0);
  const d = s.dur || 0;
  return d ? Math.min(p, d) : p;
};

// Optimistic changes: until the computer reports back (or 3 s pass), a report that still
// shows the old value is overridden with the new one, so nothing flickers back.
const guards = {};
function guard(key, oldVal, newVal) {
  guards[key] = { old: JSON.stringify(oldVal), val: newVal, until: Date.now() + 3000 };
}
function applyGuards(st) {
  for (const k of Object.keys(guards)) {
    const g = guards[k];
    if (k === "queue") continue;
    if (Date.now() > g.until) { delete guards[k]; continue; }
    if (JSON.stringify(st[k]) === g.old) st[k] = g.val;
    else delete guards[k];
  }
}
const qsig = (q) => q.map((t) => t.id).join(",");
// CC:Tweaked sends an empty Lua table as {}: treat anything but an array as an empty list
const asList = (x) => (Array.isArray(x) ? x : []);

// commands to the selected computer; on an error the page reloads the true state
async function cmd(c) {
  try {
    return await call("POST", "/api/web/cmd", Object.assign({ cid: G.pc || undefined }, c));
  } catch (e) {
    toast(e.message, true);
    for (const k of Object.keys(guards)) delete guards[k];
    resync();
    throw e;
  }
}
const cmdQ = (c) => cmd(c).catch(() => {});

async function resync() {
  try {
    const r = await call("GET", `/api/web/state${G.pc ? `?cid=${enc(G.pc)}` : ""}`);
    const q = asList(r.state && r.state.queue);
    if (r.state) delete r.state.queue;
    onState(r);
    onQueue({ cid: r.cid, queue: q });
  } catch (e) { if (e.status === 401) signedOut(); }
}

// ------------------------------------------------------------ live events --
let es = null, esRetry = 0;
function connect() {
  if (es) es.close();
  clearTimeout(esRetry);
  es = new EventSource(`/api/web/events${G.pc ? `?cid=${enc(G.pc)}` : ""}`);
  const on = { computers: onComputers, state: onState, queue: onQueue, groups: onGroups, playlists: onPlaylists, history: onHistory };
  for (const [kind, fn] of Object.entries(on)) {
    es.addEventListener(kind, (ev) => {
      let d;
      try { d = JSON.parse(ev.data); } catch (_) { return; }
      try { fn(d); } catch (e) { console.error(kind, e); }
    });
  }
  es.onerror = () => {
    if (es && es.readyState === EventSource.CLOSED) {
      // the server refused the stream (signed out?) or it is down: check, then try again
      es = null;
      esRetry = setTimeout(async () => {
        try { await call("GET", "/api/web/computers"); connect(); }
        catch (e) { if (e.status === 401) signedOut(); else esRetry = setTimeout(connect, 5000); }
      }, 1500);
    }
  };
}
// fallback when events do not get through (old proxies): poll now and then
setInterval(() => { if (!$("app").hidden && (!es || es.readyState !== EventSource.OPEN)) resync(); }, 8000);

function onComputers(d) {
  G.me = d.player || "";
  G.computers = d.computers || [];
  $("who").textContent = G.me;
  $("avatar").textContent = G.me.slice(0, 1).toUpperCase();
  if (!G.computers.some((c) => c.cid === G.pc)) {
    const next = G.computers.length ? G.computers[0].cid : "";
    if (next !== G.pc) { selectPc(next); return; }
  }
  renderDevice();
  renderAll();
}
function onState(d) {
  if (d.error) { G.info = null; G.st = null; renderAll(); return; }
  if (G.pc && d.cid && d.cid !== G.pc) return;
  G.info = d;
  const st = d.online ? Object.assign({ online: true }, d.state || {}) : { online: false };
  applyGuards(st);
  G.st = st;
  G.shownAt = Date.now();
  renderAll();
}
function onQueue(d) {
  if (G.pc && d.cid && d.cid !== G.pc) return;
  const q = asList(d.queue);
  const g = guards.queue;
  if (g && Date.now() < g.until && qsig(q) === g.old) return;
  delete guards.queue;
  G.queue = q;
  renderAll();
}
function onGroups(d) {
  G.groups = d.groups || [];
  G.admin = !!d.admin;
  G.colors = d.colors || Object.keys(CC_COLORS);
  renderGroups();
  renderRights();
}
function onPlaylists(d) {
  const old = new Map(G.playlists.map((p) => [p.id, p.updated]));
  G.playlists = d.playlists || [];
  G.favs = new Set(d.favs || []);
  renderPlaylists();
  renderFavs();
  if (G.pl && G.view === "playlist") {
    const p = G.playlists.find((x) => x.id === G.pl.id);
    if (!p) { location.hash = "#/playlists"; return; }
    if (old.get(p.id) !== p.updated && p.updated !== G.pl.updated) openPlaylist(p.id);
  }
  renderAlarmForm();
}
function onHistory(d) {
  if (G.pc && d.cid && d.cid !== G.pc) return;
  G.history = d.history || [];
  renderHistory();
}

function selectPc(cid) {
  G.pc = cid;
  localStorage.setItem("ccyt_pc", cid);
  G.info = null; G.st = null; G.queue = []; G.history = [];
  G.qsel.clear();
  for (const k of Object.keys(guards)) delete guards[k];
  lyr = { id: null };
  renderDevice();
  renderAll();
  connect();
}

// ------------------------------------------------------------------ login --
let loginName = "";
$("f-name").onsubmit = async (ev) => {
  ev.preventDefault();
  loginName = $("player").value.trim();
  try {
    const r = await call("POST", "/api/web/login", { player: loginName });
    msg($("login-msg"), r.msg);
    $("f-name").hidden = true;
    $("f-code").hidden = false;
    $("code").focus();
  } catch (e) { msg($("login-msg"), e.message, true); }
};
$("f-code").onsubmit = async (ev) => {
  ev.preventDefault();
  try {
    await call("POST", "/api/web/verify", { player: loginName, code: $("code").value });
    $("code").value = "";
    msg($("login-msg"), "");
    start();
  } catch (e) { msg($("login-msg"), e.message, true); }
};
$("back").onclick = () => { $("f-code").hidden = true; $("f-name").hidden = false; msg($("login-msg"), ""); };
async function logout() {
  await call("POST", "/api/web/logout").catch(() => {});
  signedOut();
}
$("logout").onclick = logout;
$("logout2").onclick = logout;
function signedOut() {
  if (es) { es.close(); es = null; }
  clearTimeout(esRetry);
  G.info = null; G.st = null;
  $("login").hidden = false;
  $("app").hidden = true;
}
async function start() {
  try {
    const d = await call("GET", "/api/web/computers");
    $("login").hidden = true;
    $("app").hidden = false;
    onComputers(d);
    connect();
    route();
  } catch (e) {
    if (e.status === 401) signedOut();
    else setTimeout(start, 3000);
  }
}

// ----------------------------------------------------------------- routing --
const NAV = [
  ["now", "Now playing", "disc"], ["search", "Search", "search"], ["queue", "Queue", "queue"],
  ["playlists", "Playlists", "library"], ["history", "History", "history"],
  ["rights", "Rights & groups", "group"], ["settings", "Settings", "tune"],
];
const MNAV = [["now", "Playing", "disc"], ["search", "Search", "search"], ["queue", "Queue", "queue"], ["playlists", "Library", "library"], ["more", "More", "menu"]];
$("nav").replaceChildren(...NAV.map(([v, label, ic]) => el("a", { href: `#/${v}`, dataset: { v } }, icon(ic), label)));
$("mnav").replaceChildren(...MNAV.map(([v, label, ic]) => {
  const a = el("a", { href: v === "more" ? "#" : `#/${v}`, dataset: { v } }, icon(ic), label);
  if (v === "more") a.onclick = (ev) => { ev.preventDefault(); $("app").classList.toggle("drawer"); };
  return a;
}));
$("main").addEventListener("click", () => $("app").classList.remove("drawer"));

function route() {
  const h = location.hash.replace(/^#\/?/, "") || "now";
  let [view, arg] = h.split("/");
  if (view === "playlist" && arg) { G.view = "playlist"; openPlaylist(arg); }
  else { if (!NAV.some((n) => n[0] === view)) view = "now"; G.view = view; G.pl = null; }
  const section = G.view === "playlist" ? "playlists" : G.view;
  document.querySelectorAll(".view").forEach((v) => { v.hidden = v.dataset.view !== section; });
  $("pl-list").hidden = G.view === "playlist";
  $("pl-detail").hidden = G.view !== "playlist";
  document.querySelectorAll("#nav a, #mnav a").forEach((a) => a.classList.toggle("sel", a.dataset.v === section));
  $("app").classList.remove("drawer");
  $("main").scrollTop = 0;
  if (G.view === "search") setTimeout(() => $("q").focus(), 0);
  sigs.pls = "";
  renderPlaylists();
  renderAll();
}
window.addEventListener("hashchange", route);

// ------------------------------------------------------------- track rows --
// o: {index, cur, onPlay, buttons: [[icon, title, fn]], menu: [[label, fn]], sel: Set, key, drag: fn(from,to)}
function trackRow(t, o) {
  const li = el("li", { className: o.cur ? "cur" : "" });
  const num = el("div", { className: "num" }, el("span", { className: "n" }, String(o.index + 1)));
  if (o.sel) {
    const ck = el("input", { type: "checkbox", className: "ck", checked: o.sel.has(o.key), title: "Select" });
    ck.onclick = (ev) => ev.stopPropagation();
    ck.onchange = () => { if (ck.checked) o.sel.add(o.key); else o.sel.delete(o.key); o.onSel && o.onSel(); };
    num.append(ck);
    if (o.sel.has(o.key)) li.classList.add("selr");
  }
  const cover = thumbBox(t.id);
  const meta = el("div", { className: "meta" }, el("div", { className: "tt" }, t.title || t.id), el("div", { className: "ta" }, t.author || ""));
  if (o.onPlay) { meta.onclick = o.onPlay; meta.title = o.playTitle || "Play"; }
  const acts = el("div", { className: "acts" });
  const fav = G.favs.has(t.id);
  acts.append(iconBtn(fav ? "heart" : "heartO", fav ? "Remove from Favorites" : "Add to Favorites", () => toggleFav(t), fav ? "fav" : ""));
  for (const [ic, title, fn] of o.buttons || []) acts.append(iconBtn(ic, title, fn));
  acts.append(iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, trackMenu(t, o.menu))));
  li.append(num, cover, meta, el("div", { className: "dur" }, o.durText || fmt(t.duration)), acts);
  if (o.drag) { cover.classList.add("drag"); cover.title = "Drag to reorder"; dragHandle(cover, li, o.index, o.drag); }
  return li;
}
const trackMenu = (t, extra) => [
  ["Play now", () => playTracks([t], "now"), "queue"], ["Play next", () => playTracks([t], "next"), "queue"],
  ["Add to queue", () => playTracks([t], "queue"), "queue"], ["Add to playlist...", (b) => addToPlaylistMenu(b, [t])],
  ...(extra && extra.length ? ["-", ...extra] : []),
  "-", ["Open on YouTube", () => window.open(ytUrl(t.id), "_blank", "noopener,noreferrer")],
];
const emptyRow = (text) => el("li", { className: "empty" }, text);

// drag & drop on the cover (works with mouse and touch); fn(from, to) with 0-based positions
function dragHandle(handle, li, index, fn) {
  handle.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0) return;
    ev.preventDefault();
    const list = li.parentElement;
    const rows = [...list.children];
    const y0 = ev.clientY;
    let moved = false, target = index, scroller = 0;
    handle.setPointerCapture(ev.pointerId);
    const clear = () => rows.forEach((r) => r.classList.remove("drop-before", "drop-after"));
    const move = (e) => {
      if (!moved && Math.abs(e.clientY - y0) < 6) return;
      moved = true;
      li.classList.add("ghost");
      clear();
      let j = rows.findIndex((r) => { const b = r.getBoundingClientRect(); return e.clientY < b.top + b.height / 2; });
      if (j === -1) j = rows.length;
      target = j > index ? j - 1 : j;
      if (j < rows.length) rows[j].classList.add("drop-before"); else rows[rows.length - 1].classList.add("drop-after");
      // scroll the page while dragging near its edges
      const m = $("main").getBoundingClientRect();
      clearInterval(scroller);
      const dy = e.clientY < m.top + 60 ? -12 : e.clientY > m.bottom - 60 ? 12 : 0;
      if (dy) scroller = setInterval(() => { $("main").scrollTop += dy; }, 16);
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      clearInterval(scroller);
      clear();
      li.classList.remove("ghost");
      if (moved && target !== index) fn(index, target);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  });
}

// ----------------------------------------------------------------- popups --
function closePopup() { $("popup").hidden = true; $("popup").replaceChildren(); }
$("popup").onclick = (ev) => { if (ev.target === $("popup")) closePopup(); };
document.addEventListener("keydown", (ev) => { if (ev.key === "Escape" && !$("popup").hidden) closePopup(); });
function placeMenu(anchor, m) {
  const p = $("popup");
  p.className = "popup";
  p.replaceChildren(m);
  p.hidden = false;
  const r = anchor.getBoundingClientRect();
  const w = m.offsetWidth, h = m.offsetHeight;
  m.style.left = `${Math.max(8, Math.min(r.right - w, innerWidth - w - 8))}px`;
  m.style.top = `${r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6}px`;
}
// items: [label, fn(anchor), flag?, current?] or "-"
function popMenu(anchor, items) {
  const m = el("div", { className: "menu" });
  for (const it of items) {
    if (it === "-") { m.append(el("hr")); continue; }
    const [label, fn, flag, cur] = it;
    m.append(el("button", { type: "button", className: cur ? "cur" : "", textContent: label, disabled: !!flag && !can(flag),
      onclick: () => { closePopup(); fn(anchor); } }));
  }
  placeMenu(anchor, m);
}
function ask(title, value, okText) {
  return new Promise((resolve) => {
    const p = $("popup");
    p.className = "popup modal";
    const inp = el("input", { value: value || "", maxLength: 60, required: true });
    const f = el("form", { className: "box" }, el("h2", {}, title), inp,
      el("div", { className: "row" },
        el("button", { type: "button", className: "ghost", textContent: "Cancel", onclick: () => { closePopup(); resolve(null); } }),
        el("button", { type: "submit", className: "primary", textContent: okText || "OK" })));
    f.onsubmit = (ev) => { ev.preventDefault(); const v = inp.value.trim(); closePopup(); resolve(v || null); };
    p.replaceChildren(f);
    p.hidden = false;
    inp.focus();
    inp.select();
  });
}

// ---------------------------------------------------------------- devices --
// Like Spotify Connect: the computer being controlled is picked in the player bar.
function renderDevice() {
  const c = G.computers.find((x) => x.cid === G.pc);
  $("b-devicon").replaceChildren(icon("devices"));
  $("b-devname").textContent = c ? c.label : "No computer";
  $("b-device").classList.toggle("on", !!(c && c.playing));
  $("b-device").title = c ? `Controlling ${c.label}. Choose a computer` : "Choose a computer";
}
$("b-device").onclick = () => {
  const m = el("div", { className: "menu devices" });
  const row = (c, cur) => {
    const status = [c.playing ? "Playing" : "Idle", c.role === "member" ? "" : c.role].filter(Boolean).join(" · ");
    const b = el("button", { type: "button", className: `dev ${cur ? "cur" : ""}` }, icon(cur ? "devices" : "speaker"),
      el("span", { className: "ellip" }, el("div", { className: "t ellip" }, c.label), el("div", { className: "s" }, status)));
    if (!cur) b.onclick = () => { closePopup(); selectPc(c.cid); toast(`Now controlling ${c.label}`); };
    return b;
  };
  const cur = G.computers.find((x) => x.cid === G.pc);
  const others = G.computers.filter((x) => x.cid !== G.pc);
  if (cur) m.append(el("h3", {}, "Current computer"), row(cur, true));
  if (others.length) m.append(el("h3", {}, cur ? "Select another computer" : "Select a computer"), ...others.map((c) => row(c, false)));
  if (!G.computers.length) m.append(el("h3", {}, "Computers"), el("p", { className: "note" }, "No player computer you may control is online."));
  else if (!others.length) m.append(el("p", { className: "note" }, "No other computer you may control is online."));
  placeMenu($("b-device"), m);
};

// --------------------------------------------------------------- playback --
async function playTracks(tracks, mode) {
  if (!tracks.length) return;
  if (!can("queue")) return toast("You may not add tracks on this computer", true);
  const list = tracks.map(slim);
  // optimistic: show the tracks in the queue at once
  const old = G.queue.slice();
  const at = mode === "queue" ? G.queue.length : (G.st ? G.st.idx || 0 : 0);
  G.queue.splice(at, 0, ...list.slice(0, 500));
  guard("queue", old, null);
  renderAll();
  try {
    for (let i = 0; i < list.length; i += 500) {
      await cmd({ cmd: "add", mode: i === 0 ? mode : "queue", tracks: list.slice(i, i + 500) });
    }
    toast(mode === "now" ? `Playing ${list.length === 1 ? list[0].title : plural(list.length, "track")}`
      : `${list.length === 1 ? "Track" : plural(list.length, "track")} added ${mode === "next" ? "as next" : "to the queue"}`);
  } catch (_) { /* toast shown */ }
}

function togglePlay() {
  const s = G.st;
  if (!s || !s.online) return;
  const old = s.playing;
  s.pos = curPos();
  G.shownAt = Date.now();
  s.playing = !old;
  guard("playing", old, s.playing);
  renderAll();
  cmdQ({ cmd: "toggle" });
}
$("b-play").onclick = togglePlay;
$("b-next").onclick = () => cmdQ({ cmd: "next" });
$("b-prev").onclick = () => cmdQ({ cmd: "prev" });
function setOpt(key, value) {
  if (G.st) { guard(key, G.st[key], value); G.st[key] = value; renderAll(); }
  return cmdQ({ cmd: "set", key, value });
}
$("b-shuffle").onclick = () => G.st && setOpt("shuffle", !G.st.shuffle);
$("b-loop").onclick = () => G.st && setOpt("loop", { off: "all", all: "one", one: "off" }[G.st.loop] || "off");
$("b-vote").onclick = async () => {
  try {
    const r = await call("POST", "/api/web/cmd", { cid: G.pc, cmd: "vote" });
    toast(r.skipped ? "Vote passed: skipping" : `Vote counted (${r.count}/${r.need})`);
  } catch (e) { toast(e.message, true); }
};
$("b-queue").onclick = () => { location.hash = location.hash === "#/queue" ? "#/now" : "#/queue"; };
$("b-lyrics").onclick = () => {
  location.hash = "#/now";
  setTimeout(() => $("lyrics").closest(".card").scrollIntoView({ behavior: "smooth", block: "start" }), 50);
};
$("bar-cover").onclick = () => { location.hash = "#/now"; };
$("bar-fav").onclick = () => { const t = curTrack(); if (t) toggleFav(t); };
let seekDrag = false;
function seekAt(ev) {
  const s = G.st;
  if (!s || !s.dur || !can("play")) return null;
  const r = $("progress").getBoundingClientRect();
  const pos = Math.max(0, Math.min(1, (ev.clientX - r.left) / r.width)) * s.dur;
  s.pos = pos;
  G.shownAt = Date.now();
  tick();
  return pos;
}
$("progress").addEventListener("pointerdown", (ev) => { seekDrag = true; $("progress").setPointerCapture(ev.pointerId); seekAt(ev); });
$("progress").addEventListener("pointermove", (ev) => { if (seekDrag) seekAt(ev); });
$("progress").addEventListener("pointerup", (ev) => { if (!seekDrag) return; seekDrag = false; const p = seekAt(ev); if (p != null) cmdQ({ cmd: "seek", pos: p }); });
let dragVol = false;
$("volume").oninput = () => { dragVol = true; $("volv").textContent = `${$("volume").value}%`; };
$("volume").onchange = () => {
  dragVol = false;
  const v = $("volume").value / 100;
  if (G.st) { guard("volume", G.st.volume, v); G.st.volume = v; }
  cmdQ({ cmd: "volume", value: v });
};
document.addEventListener("keydown", (ev) => {
  const tag = (ev.target.tagName || "").toLowerCase();
  if (tag === "input" || tag === "select" || tag === "textarea" || ev.ctrlKey || ev.metaKey || ev.altKey || $("app").hidden) return;
  if (ev.key === " ") { ev.preventDefault(); $("b-play").click(); }
  else if (ev.key === "/") { ev.preventDefault(); location.hash = "#/search"; }
});

// -------------------------------------------------------------- favorites --
async function toggleFav(t) {
  const on = !G.favs.has(t.id);
  if (on) G.favs.add(t.id); else G.favs.delete(t.id);
  renderFavs();
  try {
    await call("POST", "/api/web/playlists", { action: "fav", track: slim(t) });
    toast(on ? "Added to Favorites" : "Removed from Favorites");
  } catch (e) {
    if (on) G.favs.delete(t.id); else G.favs.add(t.id);
    renderFavs();
    toast(e.message, true);
  }
}
function renderFavs() {
  renderFavsBar();
  renderNow();
  renderLists();
}
function renderFavsBar() {
  const t = curTrack();
  const on = !!t && G.favs.has(t.id);
  setIcon($("bar-fav"), on ? "heart" : "heartO");
  $("bar-fav").classList.toggle("fav", on);
  $("bar-fav").title = on ? "Remove from Favorites" : "Add to Favorites";
  $("bar-fav").disabled = !t;
}

// ---------------------------------------------------------------- render --
const sigs = {};
function renderAll() {
  renderBar();
  renderNow();
  renderLists();
  renderRights();
  renderOptions();
  const off = !!(G.info && G.info.online === false);
  const none = !G.computers.length;
  $("offline").hidden = !off && !none;
  $("offline").textContent = none ? "No player computer you may control is online. Ask its owner for rights, or sign in near an unclaimed computer."
    : `${pcLabel() || "This computer"} is offline.`;
}

function renderBar() {
  const s = G.st || {};
  const t = curTrack();
  $("bar-title").textContent = t ? t.title : "Nothing playing";
  $("bar-author").textContent = t ? t.author : "";
  setThumb($("bar-cover"), t && t.id);
  setIcon($("b-play"), s.playing ? "pause" : "play");
  setIcon($("b-prev"), "prev");
  setIcon($("b-next"), "next");
  setIcon($("b-shuffle"), "shuffle");
  setIcon($("b-loop"), s.loop === "one" ? "repeatOne" : "repeat");
  setIcon($("b-lyrics"), "mic");
  setIcon($("b-queue"), "queue");
  if (!$("b-volicon").firstChild) $("b-volicon").append(icon("vol"));
  $("b-shuffle").classList.toggle("on", !!s.shuffle);
  $("b-loop").classList.toggle("on", !!s.loop && s.loop !== "off");
  $("b-loop").title = `Repeat: ${s.loop || "off"}`;
  $("b-queue").classList.toggle("on", G.view === "queue");
  $("b-lyrics").classList.toggle("on", G.view === "now");
  if (!dragVol) { $("volume").value = Math.round((s.volume || 0) * 100); $("volv").textContent = `${$("volume").value}%`; }
  for (const f of FLAGS) $("app").classList.toggle(`lack-${f}`, !!G.info && !can(f));
  const v = G.info && G.info.votes;
  const vote = !!G.info && G.info.online && !can("play") && !!s.playing;
  $("b-vote").hidden = !vote;
  if (vote && v) {
    $("b-vote").textContent = `Vote skip ${v.count}/${v.need}`;
    $("b-vote").disabled = !!v.mine;
  }
  renderFavsBar();
  tick();
}

function tick() {
  const s = G.st || {};
  const t = curTrack();
  const pos = curPos();
  const dur = s.dur || (t && t.duration) || 0;
  $("pos").textContent = fmt(pos);
  $("dur").textContent = fmt(dur);
  $("fill").style.width = dur ? `${Math.min(100, (pos / dur) * 100)}%` : "0";
  if (G.view === "now") tickLyrics(pos);
}
setInterval(() => { if (G.st && G.st.playing && !$("app").hidden) tick(); }, 250);

// ---------------------------------------------------------- now playing --
function renderNow() {
  if (G.view !== "now") return;
  const t = curTrack();
  const s = G.st || {};
  setThumb($("now-cover"), t && t.id, true);
  $("now-title").textContent = t ? t.title : "Nothing playing";
  $("now-author").textContent = t ? t.author : (G.info && G.info.online ? "Search for something, or open a playlist." : "");
  $("now-pc").textContent = pcLabel() ? `${s.playing ? "Playing" : "Paused"} on ${pcLabel()}` : "";
  const sig = JSON.stringify([t && t.id, G.favs.has(t && t.id), !!s.playing, can("play"), can("queue")]);
  if (sigs.nowAct !== sig) {
    sigs.nowAct = sig;
    const acts = [];
    if (t) {
      const fav = G.favs.has(t.id);
      const pb = playBtn(s.playing ? "Pause" : "Play", togglePlay, s.playing);
      pb.disabled = !can("play");
      acts.push(pb,
        iconBtn(fav ? "heart" : "heartO", fav ? "Remove from Favorites" : "Add to Favorites", () => toggleFav(t), `lg ${fav ? "fav" : ""}`),
        iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, [
          ["Add to playlist...", (b) => addToPlaylistMenu(b, [t])],
          ["Open on YouTube", () => window.open(ytUrl(t.id), "_blank", "noopener,noreferrer")],
        ]), "lg"));
    }
    $("now-actions").replaceChildren(...acts);
  }
  const notes = [];
  const f = G.info && G.info.follow, fl = (G.info && G.info.followers) || [];
  if (f) notes.push(`Plays along with ${f.label || "another computer"}.`);
  else if (fl.length) notes.push(`Playing along: ${fl.map((x) => x.label || "?").join(", ")}.`);
  const v = G.info && G.info.votes;
  if (v && v.count) notes.push(`Skip votes: ${v.count} of ${v.need}.`);
  $("now-note").textContent = notes.join(" ");
  $("now-note").hidden = !notes.length;
  // up next
  const idx = s.idx || 0;
  const next = G.queue.slice(idx, idx + 5);
  const usig = JSON.stringify([idx, next.map((x) => x.id), [...G.favs].length]);
  if (sigs.upnext !== usig) {
    sigs.upnext = usig;
    $("upnext").replaceChildren(...next.map((x, i) => trackRow(x, { index: idx + i, onPlay: () => jumpTo(idx + i) })));
    if (!next.length) $("upnext").append(emptyRow("Nothing queued after this track."));
  }
  loadLyrics(t);
}

// lyrics, synced to the position where available
let lyr = { id: null };
const lyricNote = (text) => el("p", { className: "empty" }, text);
async function loadLyrics(t) {
  const box = $("lyrics");
  if (!t) { if (lyr.id !== "") { lyr = { id: "" }; box.replaceChildren(lyricNote("Nothing playing.")); } return; }
  if (lyr.id === t.id) return;
  lyr = { id: t.id, lines: null };
  box.replaceChildren(lyricNote("Looking for lyrics..."));
  const dur = (G.st && G.st.dur) || t.duration || "";
  try {
    const r = await call("GET", `/api/web/lyrics?id=${enc(t.id)}&title=${enc(t.title || "")}&author=${enc(t.author || "")}&dur=${enc(dur)}`);
    if (lyr.id !== t.id) return;
    if (r.synced && r.synced.length) {
      lyr.lines = r.synced;
      lyr.cur = -1;
      box.replaceChildren(...r.synced.map(([time, line]) => {
        const p = el("p", { textContent: line || "♪" });
        if (can("play")) { p.classList.add("click"); p.title = fmt(time); p.onclick = () => { if (G.st) { G.st.pos = time; G.shownAt = Date.now(); } cmdQ({ cmd: "seek", pos: time }); }; }
        return p;
      }));
      tickLyrics(curPos());
    } else if (r.plain) {
      box.replaceChildren(el("pre", { textContent: r.plain }));
    } else {
      box.replaceChildren(lyricNote("No lyrics found for this track."));
    }
  } catch (_) {
    if (lyr.id === t.id) box.replaceChildren(lyricNote("Lyrics could not be loaded."));
  }
}
function tickLyrics(pos) {
  if (!lyr.lines) return;
  let i = -1;
  for (let k = 0; k < lyr.lines.length; k++) { if (lyr.lines[k][0] <= pos + 0.3) i = k; else break; }
  if (i === lyr.cur) return;
  lyr.cur = i;
  const box = $("lyrics");
  [...box.children].forEach((p, k) => { p.classList.toggle("now", k === i); p.classList.toggle("past", k < i); });
  const p = box.children[i];
  if (p) box.scrollTop = p.offsetTop - box.clientHeight / 2 + p.clientHeight / 2;
}

// ------------------------------------------------------------------ lists --
function jumpTo(i) {
  const t = G.queue[i];
  if (!t || !can("play")) return;
  if (G.st) { guard("idx", G.st.idx, i + 1); G.st.idx = i + 1; G.st.pos = 0; G.shownAt = Date.now(); renderAll(); }
  cmdQ({ cmd: "jump", index: i + 1, id: t.id });
}
function removeQueue(items) {
  // items: [[index0, id]]; optimistic, in descending order like the computer does it
  const old = G.queue.slice();
  const st = G.st || {};
  const oldIdx = st.idx;
  for (const [i] of items.slice().sort((a, b) => b[0] - a[0])) {
    if (G.queue[i]) G.queue.splice(i, 1);
    if (i + 1 < st.idx) st.idx--;
  }
  if (st.idx > G.queue.length) st.idx = G.queue.length;
  guard("queue", old, null);
  if (G.st) guard("idx", oldIdx, st.idx);
  G.qsel.clear();
  renderAll();
  if (items.length === 1) cmdQ({ cmd: "remove", index: items[0][0] + 1, id: items[0][1] });
  else cmdQ({ cmd: "removemany", items: items.map(([i, id]) => ({ index: i + 1, id })) });
}
function moveQueue(from, to) {
  const t = G.queue[from];
  if (!t) return;
  const old = G.queue.slice();
  G.queue.splice(from, 1);
  G.queue.splice(to, 0, t);
  const st = G.st;
  if (st) {
    const oldIdx = st.idx, i = st.idx, f = from + 1, n = to + 1;
    if (i === f) st.idx = n;
    else if (f < i && n >= i) st.idx = i - 1;
    else if (f > i && n <= i) st.idx = i + 1;
    guard("idx", oldIdx, st.idx);
  }
  guard("queue", old, null);
  renderAll();
  cmdQ({ cmd: "move", from: from + 1, to: to + 1, id: t.id });
}

function renderLists() {
  if (G.view === "queue") renderQueue();
  if (G.view === "search") renderResults();
  if (G.view === "history") renderHistory();
  if (G.view === "playlist") renderPlDetail();
}

function renderQueue() {
  const q = G.queue, idx = (G.st && G.st.idx) || 0;
  const keys = new Set(q.map((t, i) => `${i}|${t.id}`));
  for (const k of [...G.qsel]) if (!keys.has(k)) G.qsel.delete(k);
  const sig = JSON.stringify([idx, qsig(q), [...G.qsel], can("queue"), can("play"), [...G.favs]]);
  $("qcount").textContent = q.length ? `${pcLabel()} · ${plural(q.length, "track")} · ${fmtLong(q.reduce((a, t) => a + (t.duration || 0), 0))}` : pcLabel();
  $("q-sel").hidden = !G.qsel.size;
  $("q-selcount").textContent = `${G.qsel.size} selected`;
  $("q-clear").disabled = !can("queue") || !q.length;
  $("q-save").disabled = !q.length;
  if (sigs.queue === sig) return;
  sigs.queue = sig;
  const edit = can("queue");
  $("queue").classList.toggle("selecting", G.qsel.size > 0);
  $("queue").replaceChildren(...q.map((t, i) => trackRow(t, {
    index: i, cur: i + 1 === idx, key: `${i}|${t.id}`, sel: edit ? G.qsel : null, onSel: renderQueue,
    onPlay: () => jumpTo(i), playTitle: "Play this track",
    buttons: edit ? [["close", "Remove from the queue", () => removeQueue([[i, t.id]])]] : [],
    drag: edit ? moveQueue : null,
  })));
  if (!q.length) $("queue").append(emptyRow("The queue is empty. Search for something or play a playlist."));
}
const selItems = (set) => [...set].map((k) => { const [i, id] = k.split("|"); return [Number(i), id]; });
$("q-selrm").onclick = () => removeQueue(selItems(G.qsel));
$("q-selnone").onclick = () => { G.qsel.clear(); renderQueue(); };
$("q-selpl").onclick = (ev) => addToPlaylistMenu(ev.currentTarget, selItems(G.qsel).map(([i]) => G.queue[i]).filter(Boolean));
$("q-clear").onclick = () => {
  if (!confirm("Remove all tracks from the queue?")) return;
  guard("queue", G.queue, null);
  G.queue = [];
  renderAll();
  cmdQ({ cmd: "clear" });
};
$("q-save").onclick = async () => {
  const name = await ask("Save the queue as a playlist", `${pcLabel() || "Queue"} mix`, "Save");
  if (name) createPlaylist(name, G.queue);
};

function renderHistory() {
  if (G.view !== "history") return;
  $("h-sub").textContent = pcLabel() ? `Recently played on ${pcLabel()}` : "";
  const sig = JSON.stringify([G.history.map((h) => h.id + h.t), [...G.favs]]);
  if (sigs.history === sig) return;
  sigs.history = sig;
  $("history").replaceChildren(...G.history.map((t, i) => trackRow(t, {
    index: i, onPlay: () => playTracks([t], "now"), playTitle: "Play now", durText: t.t ? ago(t.t) : null,
    buttons: [["addq", "Add to queue", () => playTracks([t], "queue")]],
  })));
  if (!G.history.length) $("history").append(emptyRow("Nothing played yet since the server started."));
}

// ----------------------------------------------------------------- search --
let sugTimer = 0, sugReq = 0, sugIdx = -1;
const isLink = (q) => /^\s*https?:\/\//i.test(q) || /^(www\.)?(youtu|open\.spotify|deezer|music\.apple)/i.test(q.trim());
$("q").addEventListener("input", () => {
  clearTimeout(sugTimer);
  const q = $("q").value.trim();
  if (q.length < 2 || isLink(q)) { $("suggest").hidden = true; return; }
  sugTimer = setTimeout(async () => {
    const n = ++sugReq;
    try {
      const r = await call("GET", `/api/web/suggest?q=${enc(q)}`);
      if (n !== sugReq || document.activeElement !== $("q")) return;
      showSuggest(r.suggestions || []);
    } catch (_) { /* ignore */ }
  }, 120);
});
function showSuggest(list) {
  sugIdx = -1;
  $("suggest").replaceChildren(...list.map((s) => {
    const li = el("li", { textContent: s });
    li.onmousedown = (ev) => { ev.preventDefault(); $("q").value = s; $("suggest").hidden = true; doSearch(s); };
    return li;
  }));
  $("suggest").hidden = !list.length;
}
$("q").addEventListener("keydown", (ev) => {
  const items = [...$("suggest").children];
  if ($("suggest").hidden || !items.length) return;
  if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
    ev.preventDefault();
    if (ev.key === "ArrowDown") sugIdx = sugIdx + 1 >= items.length ? -1 : sugIdx + 1;
    else sugIdx = sugIdx - 1 < -1 ? items.length - 1 : sugIdx - 1;
    items.forEach((li, i) => li.classList.toggle("sel", i === sugIdx));
    if (sugIdx >= 0) $("q").value = items[sugIdx].textContent;
  } else if (ev.key === "Escape") { $("suggest").hidden = true; }
});
$("q").addEventListener("blur", () => setTimeout(() => { $("suggest").hidden = true; }, 100));
$("f-search").onsubmit = (ev) => {
  ev.preventDefault();
  $("suggest").hidden = true;
  sugReq++;
  const q = $("q").value.trim();
  if (q) doSearch(q);
};

let searchN = 0;
async function doSearch(q) {
  const n = ++searchN;
  const link = isLink(q);
  msg($("search-msg"), link ? "Reading the link..." : "Searching...");
  $("search-head").hidden = true;
  try {
    const r = await call("GET", `/api/web/search?q=${enc(q)}`);
    if (n !== searchN) return;
    G.results = r.results || [];
    G.resultsKind = r.kind;
    G.resultsQ = q;
    sigs.results = "";
    renderResults();
    msg($("search-msg"), G.results.length ? "" : "Nothing found.");
    let more = r.more;
    while (more && n === searchN) {
      // long Spotify/Deezer lists come in parts
      msg($("search-msg"), `${plural(G.results.length, "track")} so far, loading the rest...`);
      const rest = await call("GET", `/api/web/search?more=${enc(more)}`);
      if (n !== searchN) return;
      G.results = G.results.concat(rest.results || []);
      more = rest.more;
      renderResults();
    }
    if (n === searchN && r.kind === "link") msg($("search-msg"), "");
  } catch (e) { if (n === searchN) msg($("search-msg"), e.message, true); }
}
function renderResults() {
  if (G.view !== "search") return;
  const list = G.results;
  const sig = JSON.stringify([list.map((t) => t.id), [...G.favs], can("queue")]);
  const link = G.resultsKind === "link";
  $("search-head").hidden = !list.length;
  $("search-title").textContent = link ? `${plural(list.length, "track")} from the link` : `Results for "${G.resultsQ || ""}"`;
  if (sigs.results === sig) return;
  sigs.results = sig;
  const acts = [];
  if (link && list.length > 1) {
    const pb = playBtn("Play all", () => playTracks(G.results, "now"));
    pb.disabled = !can("queue");
    const aq = iconBtn("addq", "Add all to queue", () => playTracks(G.results, "queue"), "lg");
    aq.disabled = !can("queue");
    acts.push(pb, aq, iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, [
      ["Shuffle play", () => playTracks(shuffled(G.results), "now"), "queue"],
      ["Save as playlist...", async () => { const name = await ask("Save as playlist", "Imported playlist", "Save"); if (name) createPlaylist(name, G.results); }],
    ]), "lg"));
  }
  $("search-actions").replaceChildren(...acts);
  $("results").replaceChildren(...list.map((t, i) => trackRow(t, {
    index: i, onPlay: () => playTracks([t], "now"), playTitle: "Play now",
    buttons: [["next1", "Play next", () => playTracks([t], "next")], ["addq", "Add to queue", () => playTracks([t], "queue")]],
  })));
}
function shuffled(list) {
  const s = list.slice();
  for (let i = s.length - 1; i > 0; i--) { const j = Math.floor(Math.random() * (i + 1)); [s[i], s[j]] = [s[j], s[i]]; }
  return s;
}

// -------------------------------------------------------------- playlists --
const groupName = (id) => (G.groups.find((g) => g.id === id) || { name: "group" }).name;
const shareLabel = (p) => p.fav ? "Favorites" : p.share === "public" ? "Public" : p.share === "private" ? "Private" : `Shared with @${groupName(p.share.slice(2))}`;
const plName = (p) => (p.fav ? "Favorites" : p.name);
function plArt(p, cls) {
  if (p.fav) { const d = el("div", { className: `thumb square fav ${cls || ""}` }, icon("heart")); return d; }
  return thumbBox(p.cover, `square ${p.cover ? "" : "mix"} ${cls || ""}`);
}
function renderPlaylists() {
  const sig = JSON.stringify([G.playlists, G.groups.map((g) => [g.id, g.name]), G.view === "playlist" && G.pl && G.pl.id]);
  if (sigs.pls === sig) return;
  sigs.pls = sig;
  const curId = G.view === "playlist" && G.pl ? G.pl.id : location.hash.split("/")[2];
  $("side-pls").replaceChildren(...G.playlists.map((p) => {
    const li = el("li", { title: plName(p), className: G.view === "playlist" && curId === p.id ? "sel" : "" }, plArt(p),
      el("div", { className: "ellip" }, el("div", { className: "t ellip" }, plName(p)),
        el("div", { className: "s ellip" }, `${p.mine ? "Playlist" : p.owner} · ${plural(p.count, "track")}`)));
    li.onclick = () => { location.hash = `#/playlist/${p.id}`; };
    return li;
  }));
  if (!G.playlists.length) $("side-pls").append(el("li", { className: "empty" }, "No playlists yet"));
  $("pl-grid").replaceChildren(...G.playlists.map((p) => {
    const c = el("div", { className: "pl-card", title: plName(p) }, plArt(p),
      el("div", { className: "name ellip" }, plName(p)),
      el("div", { className: "s ellip" }, `${plural(p.count, "track")} · ${p.mine ? shareLabel(p) : `by ${p.owner}`}`));
    c.onclick = () => { location.hash = `#/playlist/${p.id}`; };
    return c;
  }));
  if (!G.playlists.length) $("pl-grid").append(el("p", { className: "note" }, "No playlists yet. Create one, import a link, or save the queue."));
}
async function createPlaylist(name, tracks, open) {
  try {
    const r = await call("POST", "/api/web/playlists", { action: "create", name, tracks: (tracks || []).slice(0, 1000).map(slim) });
    toast(`Playlist "${name}" created${tracks && tracks.length ? ` with ${plural(Math.min(1000, tracks.length), "track")}` : ""}`);
    if (open !== false) location.hash = `#/playlist/${r.id}`;
    return r.id;
  } catch (e) { toast(e.message, true); return null; }
}
$("pl-new").onclick = $("side-newpl").onclick = async () => {
  const name = await ask("New playlist", "", "Create");
  if (name) createPlaylist(name, []);
};
setIcon($("side-newpl"), "plus");
function addToPlaylistMenu(anchor, tracks) {
  const items = G.playlists.filter((p) => p.edit && !p.fav).map((p) => [p.name, async () => {
    try {
      const r = await call("POST", "/api/web/playlists", { action: "add", id: p.id, tracks: tracks.map(slim) });
      toast(`${r.added === 1 ? "Track" : plural(r.added, "track")} added to "${p.name}"`);
    } catch (e) { toast(e.message, true); }
  }]);
  if (items.length) items.push("-");
  items.push(["New playlist...", async () => {
    const name = await ask("New playlist", tracks.length === 1 ? tracks[0].title.slice(0, 60) : "", "Create");
    if (name) createPlaylist(name, tracks, false);
  }]);
  popMenu(anchor, items);
}
$("f-import").onsubmit = async (ev) => {
  ev.preventDefault();
  const url = $("imp-url").value.trim();
  const name = $("imp-name").value.trim();
  msg($("imp-msg"), "Reading the link...");
  try {
    const r = await call("GET", `/api/web/search?q=${enc(url)}`);
    if (r.kind !== "link") throw new Error("That is not a playlist, album or video link");
    let tracks = r.results || [], more = r.more;
    while (more) {
      msg($("imp-msg"), `${plural(tracks.length, "track")} so far...`);
      const rest = await call("GET", `/api/web/search?more=${enc(more)}`);
      tracks = tracks.concat(rest.results || []);
      more = rest.more;
    }
    if (!tracks.length) throw new Error("No tracks found");
    msg($("imp-msg"), "");
    $("imp-url").value = "";
    $("imp-name").value = "";
    createPlaylist(name || "Imported playlist", tracks);
  } catch (e) { msg($("imp-msg"), e.message, true); }
};

let plReq = 0;
async function openPlaylist(id) {
  const n = ++plReq;
  if (!G.pl || G.pl.id !== id) { G.pl = null; G.psel.clear(); renderPlDetail(); }
  try {
    const p = await call("GET", `/api/web/playlist?id=${enc(id)}`);
    if (n !== plReq || G.view !== "playlist") return;
    G.pl = p;
    sigs.pl = "";
    renderPlDetail();
    renderPlaylists();
  } catch (e) { toast(e.message, true); location.hash = "#/playlists"; }
}
async function plCmd(body, keep) {
  try { return await call("POST", "/api/web/playlists", Object.assign({ id: G.pl && G.pl.id }, body)); }
  catch (e) { toast(e.message, true); if (G.pl && !keep) openPlaylist(G.pl.id); return null; }
}
function plMenu(p) {
  const items = [["Add to queue", () => playTracks(p.tracks, "queue"), "queue"]];
  if (p.mine && !p.fav) {
    const shares = [["private", "Private"], ["public", "Public (everyone signed in)"],
      ...G.groups.filter((g) => G.admin || g.owner.toLowerCase() === G.me.toLowerCase() || g.members.some((m) => m.toLowerCase() === G.me.toLowerCase()))
        .map((g) => [`g:${g.id}`, `Shared with @${g.name}`])];
    items.push("-", ...shares.map(([v, label]) => [`${p.share === v ? "✓ " : ""}${label}`, async () => {
      if (await plCmd({ action: "share", share: v })) toast("Sharing changed");
    }, null, p.share === v]));
    items.push("-", ["Rename...", async () => {
      const n = await ask("Rename playlist", p.name, "Rename");
      if (n) { p.name = n; sigs.pl = ""; renderPlDetail(); plCmd({ action: "rename", name: n }); }
    }], ["Delete", async () => {
      if (!confirm(`Delete the playlist "${p.name}"? This cannot be undone.`)) return;
      if (await plCmd({ action: "delete" }, true)) { toast("Playlist deleted"); location.hash = "#/playlists"; }
    }]);
  }
  return items;
}
function renderPlDetail() {
  if (G.view !== "playlist") return;
  const p = G.pl;
  if (!p) { $("pl-name").textContent = "Loading..."; $("pl-tracks").replaceChildren(); $("pl-actions").replaceChildren(); $("pl-info").textContent = ""; $("pl-sel").hidden = true; return; }
  const tracks = p.tracks || [];
  const keys = new Set(tracks.map((t, i) => `${i}|${t.id}`));
  for (const k of [...G.psel]) if (!keys.has(k)) G.psel.delete(k);
  $("pl-sel").hidden = !G.psel.size;
  $("pl-selcount").textContent = `${G.psel.size} selected`;
  const sig = JSON.stringify([p, [...G.psel], [...G.favs], can("queue"), G.groups.map((g) => [g.id, g.name])]);
  if (sigs.pl === sig) return;
  sigs.pl = sig;
  $("pl-art").replaceWith(Object.assign(plArt(p, "hero-art"), { id: "pl-art" }));
  $("pl-kind").textContent = p.fav ? "Playlist" : `Playlist · ${shareLabel(p)}`;
  $("pl-name").textContent = plName(p);
  $("pl-info").textContent = `${p.owner} · ${plural(tracks.length, "track")} · ${fmtLong(p.duration)}`;
  const off = !tracks.length || !can("queue");
  const pb = playBtn("Play", () => playTracks(tracks, "now"));
  const sh = iconBtn("shuffle", "Shuffle play", () => playTracks(shuffled(tracks), "now"), "lg");
  pb.disabled = sh.disabled = off;
  $("pl-actions").replaceChildren(pb, sh, iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, plMenu(p)), "lg"));
  $("pl-tracks").classList.toggle("selecting", G.psel.size > 0);
  $("pl-tracks").replaceChildren(...tracks.map((t, i) => trackRow(t, {
    index: i, key: `${i}|${t.id}`, sel: p.edit ? G.psel : null, onSel: () => { sigs.pl = ""; renderPlDetail(); },
    onPlay: () => playTracks(tracks.slice(i), "now"), playTitle: "Play from here",
    buttons: p.edit ? [["close", "Remove from the playlist", () => plRemove([[i, t.id]])]] : [],
    drag: p.edit ? plMove : null,
  })));
  if (!tracks.length) $("pl-tracks").append(emptyRow("This playlist is empty. Add tracks with the … menu in search results, the queue or the history."));
}
$("pl-selrm").onclick = () => plRemove(selItems(G.psel));
$("pl-selq").onclick = () => { playTracks(selItems(G.psel).map(([i]) => G.pl.tracks[i]).filter(Boolean), "queue"); G.psel.clear(); sigs.pl = ""; renderPlDetail(); };
$("pl-selnone").onclick = () => { G.psel.clear(); sigs.pl = ""; renderPlDetail(); };
function plRemove(items) {
  const p = G.pl;
  for (const [i] of items.slice().sort((a, b) => b[0] - a[0])) p.tracks.splice(i, 1);
  p.duration = p.tracks.reduce((a, t) => a + (t.duration || 0), 0);
  G.psel.clear();
  renderPlDetail();
  plCmd({ action: "remove", items: items.map(([index, id]) => ({ index, id })) });
}
function plMove(from, to) {
  const p = G.pl;
  const [t] = p.tracks.splice(from, 1);
  p.tracks.splice(to, 0, t);
  G.psel.clear();
  renderPlDetail();
  plCmd({ action: "move", from, to });
}

// ------------------------------------------------------------- settings --
const CC_COLORS = {
  white: "#f0f0f0", orange: "#f2b233", magenta: "#e57fd8", lightBlue: "#99b2f2", yellow: "#dede6c", lime: "#7fcc19",
  pink: "#f2b2cc", gray: "#7f7f7f", lightGray: "#b5b5b5", cyan: "#4c99b2", purple: "#b266e5", blue: "#3366cc",
  brown: "#7f664c", green: "#57a64e", red: "#cc4c4c", black: "#444",
};
const FLAGS = ["play", "queue", "volume", "settings", "ingame", "manage"];
const PRESETS = {
  listener: ["play", "volume"], dj: ["play", "queue", "volume", "ingame"],
  trusted: ["play", "queue", "volume", "settings", "ingame"], admin: FLAGS,
};
// switches: on unless the computer says false for "lyrics", on only when true for the rest
const switchOn = (s, k) => (k === "lyrics" ? s.lyrics !== false : !!s[k]);
document.querySelectorAll(".switch[data-k]").forEach((b) => {
  b.setAttribute("role", "switch");
  b.setAttribute("aria-label", b.closest(".setting").querySelector(".label").textContent);
  b.onclick = () => G.st && setOpt(b.dataset.k, !switchOn(G.st, b.dataset.k));
});
$("o-follow").onchange = () => cmdQ({ cmd: "follow", leader: $("o-follow").value });
$("o-crossfade").onchange = () => setOpt("crossfade", Number($("o-crossfade").value));
$("o-skipvotes").onchange = () => setOpt("skipvotes", Number($("o-skipvotes").value));
$("o-idlestop").onchange = () => setOpt("idlestop", Number($("o-idlestop").value));
$("o-quietmode").onchange = () => setOpt("quietmode", $("o-quietmode").value);
$("o-quietvol").oninput = () => { $("o-qvolv").textContent = `${$("o-quietvol").value}%`; };
$("o-quietvol").onchange = () => setOpt("quietvol", $("o-quietvol").value / 100);
const setQuiet = () => {
  const a = $("o-qfrom").value, b = $("o-qto").value;
  if (!a && !b) return setOpt("quiet", "");
  if (a && b && a !== b) setOpt("quiet", `${a}-${b}`);
};
$("o-qfrom").onchange = setQuiet;
$("o-qto").onchange = setQuiet;

function selectValue(sel, v) {
  // keeps values set in-game that are not in the list
  if (![...sel.options].some((o) => o.value === String(v))) sel.append(el("option", { value: String(v), textContent: String(v) }));
  sel.value = String(v);
}
function renderOptions() {
  if (G.view !== "settings") return;
  const s = G.st || {};
  $("s-sub").textContent = pcLabel() ? `For ${pcLabel()}` : "";
  const ready = s.online && s.crossfade !== undefined;
  const allowed = can("settings");
  document.querySelectorAll('[data-view="settings"] input, [data-view="settings"] select, [data-view="settings"] button')
    .forEach((x) => { x.disabled = !ready || !allowed; });
  if (!ready) return;
  const focus = document.activeElement;
  document.querySelectorAll(".switch[data-k]").forEach((b) => b.setAttribute("aria-checked", String(switchOn(s, b.dataset.k))));
  // multiroom: play along with another computer (same track, same position)
  const f = G.info && G.info.follow;
  const others = G.computers.filter((c) => c.cid !== G.pc);
  const opts = [el("option", { value: "", textContent: "Nobody (plays alone)" }),
    ...others.map((c) => el("option", { value: c.cid, textContent: c.label }))];
  if (f && !others.some((c) => c.cid === f.cid)) opts.push(el("option", { value: f.cid, textContent: `${f.label || "Offline computer"}` }));
  const fsig = opts.map((o) => o.value + o.textContent).join("|");
  if (focus !== $("o-follow") && $("o-follow").dataset.sig !== fsig) { $("o-follow").replaceChildren(...opts); $("o-follow").dataset.sig = fsig; }
  if (focus !== $("o-follow")) $("o-follow").value = f ? f.cid : "";
  const fl = (G.info && G.info.followers) || [];
  $("o-followers").textContent = fl.length ? `Playing along with this computer: ${fl.map((x) => x.label || "?").join(", ")}. Their controls act on this one.` :
    f ? "Controls here act on the computer it plays along with. Volume stays separate." : "Play the same music in sync on several computers, e.g. in different bases";
  if (focus !== $("o-crossfade")) selectValue($("o-crossfade"), s.crossfade);
  if (focus !== $("o-skipvotes")) selectValue($("o-skipvotes"), s.skipvotes || 2);
  if (focus !== $("o-idlestop")) selectValue($("o-idlestop"), s.idlestop || 0);
  if (focus !== $("o-quietmode")) $("o-quietmode").value = s.quietmode === "limit" ? "limit" : "pause";
  if (focus !== $("o-quietvol")) { $("o-quietvol").value = Math.round((s.quietvol ?? 0.3) * 100); $("o-qvolv").textContent = `${$("o-quietvol").value}%`; }
  $("o-qvol-l").hidden = s.quietmode !== "limit";
  const [a, b] = (s.quiet || "").split("-");
  const pad = (t) => (t ? t.trim().replace(/^(\d):/, "0$1:") : "");
  if (focus !== $("o-qfrom") && focus !== $("o-qto")) { $("o-qfrom").value = pad(a); $("o-qto").value = pad(b); }
  $("o-qnow").textContent = s.quietnow ? "Quiet hours are active now" : "";
  renderAlarms(asList(s.alarms));
}

// alarms: start a playlist at a time of day
const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const alDays = new Set(["1", "2", "3", "4", "5", "6", "7"]);
function renderDays() {
  $("al-days").replaceChildren(...DAYS.map((d, i) => {
    const k = String(i + 1);
    return el("button", { type: "button", className: `chip ${alDays.has(k) ? "on" : ""}`, textContent: d, disabled: !can("settings"),
      onclick: () => { if (alDays.has(k)) alDays.delete(k); else alDays.add(k); renderDays(); } });
  }));
}
renderDays();
const daysText = (d) => {
  d = String(d || "");
  if (d.length === 7) return "Every day";
  if (d === "12345") return "Mon-Fri";
  if (d === "67") return "Weekends";
  return [...d].map((k) => DAYS[Number(k) - 1]).filter(Boolean).join(", ");
};
function renderAlarms(list) {
  const sig = JSON.stringify([list, G.playlists.map((p) => [p.id, p.name]), can("settings")]);
  if (sigs.alarms === sig) return;
  sigs.alarms = sig;
  $("alarms").replaceChildren(...list.map((a, i) => {
    const p = G.playlists.find((x) => x.id === a.playlist);
    const rm = iconBtn("close", "Delete this alarm", () => cmdQ({ cmd: "alarm", action: "remove", index: i + 1 }));
    rm.disabled = !can("settings");
    return el("li", {}, el("span", { className: "big" }, a.time || "?"),
      el("div", { className: "grow" }, el("div", { className: "ellip" }, a.name || (p ? plName(p) : "Playlist")),
        el("div", { className: "sub ellip" }, `${daysText(a.days)} · ${p ? plName(p) : "unknown playlist"}${a.volume != null ? ` · ${Math.round(a.volume * 100)}%` : ""}`)),
      rm);
  }));
  if (!list.length) $("alarms").append(el("li", { className: "empty" }, "No alarms yet."));
  renderDays();
}
function renderAlarmForm() {
  const sel = $("al-pl");
  const keep = sel.value;
  sel.replaceChildren(el("option", { value: "", textContent: G.playlists.length ? "Choose a playlist" : "Create a playlist first" }),
    ...G.playlists.map((p) => el("option", { value: p.id, textContent: plName(p) })));
  sel.value = [...sel.options].some((o) => o.value === keep) ? keep : "";
  sigs.alarms = "";
  renderOptions();
}
$("al-vol").oninput = () => { $("al-volv").textContent = `${$("al-vol").value}%`; };
$("f-alarm").onsubmit = (ev) => {
  ev.preventDefault();
  const days = [...alDays].sort().join("");
  if (!days) return toast("Pick at least one day", true);
  if (!$("al-pl").value) return toast("Pick a playlist", true);
  cmd({ cmd: "alarm", action: "add", time: $("al-time").value, days, playlist: $("al-pl").value,
    name: $("al-name").value.trim(), volume: $("al-vol").value / 100 })
    .then(() => { toast(`Alarm set for ${$("al-time").value}`); $("al-name").value = ""; })
    .catch(() => {});
};

// ----------------------------------------------------------------- rights --
function whoChip(label, color) {
  const c = el("span", { className: "who" });
  if (color) { const d = el("i", { className: "dot" }); d.style.background = CC_COLORS[color] || ""; c.append(d); }
  c.append(label);
  return c;
}
function ruleRow(r, editable, removable) {
  const tr = el("tr", {});
  tr.append(el("td", {}, whoChip(r.label, r.color)));
  for (const f of FLAGS) {
    const st = r.owner ? "ok" : r.allow.includes(f) ? "ok" : r.deny.includes(f) ? "no" : "";
    const b = el("button", {
      type: "button", className: `cell ${st}`, textContent: st === "ok" ? "✓" : st === "no" ? "✕" : "·",
      disabled: !editable, title: st === "ok" ? "allowed" : st === "no" ? "denied" : "inherited",
    });
    b.onclick = () => {
      const allow = r.allow.filter((x) => x !== f), deny = r.deny.filter((x) => x !== f);
      if (st === "") allow.push(f); else if (st === "ok") deny.push(f);
      cmdQ({ cmd: "perm", action: "rule", who: r.who, allow, deny });
    };
    tr.append(el("td", {}, b));
  }
  const act = el("td", { className: "act" });
  const items = [];
  if (r.canOwn) items.push([`Make ${r.who} the owner`, () => {
    if (confirm(`Make ${r.who} the owner of this computer? You keep full rights.`)) cmdQ({ cmd: "perm", action: "owner", player: r.who });
  }]);
  if (removable) items.push(["Remove this rule", () => cmdQ({ cmd: "perm", action: "rule", who: r.who, allow: [], deny: [] })]);
  if (items.length) act.append(iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, items)));
  tr.append(act);
  return tr;
}
function renderRights() {
  if (G.view !== "rights") return;
  const r = G.info;
  const canSee = r && r.online && r.role;
  $("rights").hidden = !canSee;
  if (!canSee) { $("r-sub").textContent = ""; return; }
  const open = r.role === "open";
  const flags = r.flags || [];
  const canManage = !open && flags.includes("manage");
  const boss = r.role === "owner" || r.role === "admin";
  $("r-open").hidden = !open;
  $("f-rule").hidden = !canManage;
  $("r-table").hidden = open;
  $("r-sub").textContent = `On ${r.label || "this computer"} · ` + (open ? "unclaimed" : r.role === "owner" ? "you own it" :
    r.role === "admin" ? `owner ${r.owner || "-"}, you are a server admin` : `owner ${r.owner || "-"}, you may: ${flags.join(", ") || "nothing"}`);
  const sig = JSON.stringify([r.role, r.owner, r.rules, flags, G.groups.map((g) => [g.id, g.name, g.color])]);
  if ($("r-table").dataset.sig === sig) return;
  $("r-table").dataset.sig = sig;
  const rows = [];
  if (r.owner) rows.push(ruleRow({ who: r.owner, label: `${r.owner} (owner)`, owner: true, allow: [], deny: [] }, false, false));
  const rules = r.rules || [];
  const everyone = rules.find((x) => x.who === "everyone") || { who: "everyone", label: "everyone", allow: [], deny: [] };
  const mine = (x) => [...x.allow, ...x.deny].every((f) => flags.includes(f));
  rows.push(ruleRow(everyone, canManage, false));
  const order = (x) => (x.who.startsWith("g:") ? 0 : 1);
  for (const x of rules.filter((x) => x.who !== "everyone").sort((a, b) => order(a) - order(b) || a.label.localeCompare(b.label))) {
    const player = !x.who.startsWith("g:");
    rows.push(ruleRow({ ...x, canOwn: boss && player }, canManage && (boss || mine(x)), canManage && (boss || mine(x))));
  }
  $("r-table").tBodies[0].replaceChildren(...rows);
  // subjects for a new rule: players and groups without a rule yet
  const used = new Set(rules.map((x) => x.who));
  const sel = $("rule-who");
  const keep = sel.value;
  sel.replaceChildren(el("option", { value: "", textContent: "Player" }),
    ...G.groups.filter((g) => !used.has(`g:${g.id}`)).map((g) => el("option", { value: `g:${g.id}`, textContent: `@${g.name}` })));
  sel.value = [...sel.options].some((o) => o.value === keep) ? keep : "";
  $("rule-player").hidden = sel.value !== "";
}
$("rule-who").onchange = () => { $("rule-player").hidden = $("rule-who").value !== ""; };
$("claim").onclick = () => cmdQ({ cmd: "perm", action: "claim" });
$("f-rule").onsubmit = (ev) => {
  ev.preventDefault();
  const who = $("rule-who").value || $("rule-player").value.trim();
  if (!/^(g:[0-9a-f]+|[A-Za-z0-9_]{3,16})$/.test(who)) return;
  $("rule-player").value = "";
  cmdQ({ cmd: "perm", action: "rule", who, allow: PRESETS[$("rule-preset").value], deny: [] });
};

async function groupCmd(body) {
  try { await call("POST", "/api/web/groups", body); }
  catch (e) { toast(e.message, true); }
}
function renderGroups() {
  if (!$("g-color").options.length) {
    $("g-color").replaceChildren(...(G.colors.length ? G.colors : Object.keys(CC_COLORS)).map((c) => el("option", { value: c, textContent: c })));
    $("g-color").value = "lightBlue";
  }
  const sig = JSON.stringify(G.groups);
  if (sigs.groups === sig) return;
  sigs.groups = sig;
  $("g-list").replaceChildren(...G.groups.map((g) => {
    const li = el("li", {});
    const dot = el("i", { className: "dot" });
    dot.style.background = CC_COLORS[g.color] || "#888";
    const head = el("div", { className: "card-head" }, el("span", { className: "gname" }, dot, `@${g.name}`));
    if (g.edit) {
      head.append(iconBtn("more", "More", (ev) => popMenu(ev.currentTarget, [
        ["Rename...", async () => { const n = await ask("Rename group", g.name, "Rename"); if (n) groupCmd({ action: "update", id: g.id, name: n }); }],
        "-", ...Object.keys(CC_COLORS).map((c) => [`${c === g.color ? "✓ " : ""}Colour: ${c}`, () => groupCmd({ action: "update", id: g.id, color: c }), null, c === g.color]),
        "-", ["Delete", () => { if (confirm(`Delete @${g.name}? Its rules on all computers stop working.`)) groupCmd({ action: "delete", id: g.id }); }],
      ])));
    } else head.append(el("span", { className: "sub" }, `by ${g.owner}`));
    li.append(head);
    const chips = el("ul", { className: "chips" });
    for (const m of g.members) {
      const c = el("li", {}, m);
      if (g.edit) c.append(el("button", { type: "button", textContent: "✕", title: `Remove ${m}`, onclick: () => groupCmd({ action: "remove", id: g.id, player: m }) }));
      chips.append(c);
    }
    if (!g.members.length) chips.append(el("li", { className: "empty" }, "No members yet"));
    li.append(chips);
    if (g.edit) {
      const f = el("form", { className: "row" });
      const inp = el("input", { placeholder: "Minecraft name", maxLength: 16, pattern: "[A-Za-z0-9_]{3,16}", required: true });
      f.append(inp, el("button", { type: "submit", className: "small", textContent: "Add member" }));
      f.onsubmit = (ev) => { ev.preventDefault(); groupCmd({ action: "add", id: g.id, player: inp.value.trim() }); inp.value = ""; };
      li.append(f);
    }
    return li;
  }));
  if (!G.groups.length) $("g-list").append(el("li", { className: "empty" }, "No groups yet."));
}
$("f-group").onsubmit = (ev) => {
  ev.preventDefault();
  const name = $("g-name").value.trim();
  $("g-name").value = "";
  if (name) groupCmd({ action: "create", name, color: $("g-color").value });
};

start();
