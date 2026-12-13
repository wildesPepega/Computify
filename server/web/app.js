// cctyt web dashboard. All text from the server is inserted with textContent (no HTML).
"use strict";
const $ = (id) => document.getElementById(id);
let state = null;
let info = null; // last /api/web/state answer (computer, role, rights)
let pc = localStorage.getItem("ccyt_pc") || ""; // selected computer id
let shownAt = 0;
let dragVol = false;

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

const fmt = (t) => {
  if (t == null || !isFinite(t)) return "--:--";
  t = Math.max(0, Math.floor(t));
  const h = Math.floor(t / 3600), m = Math.floor(t / 60) % 60, s = String(t % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
};
const thumb = (id) => `https://i.ytimg.com/vi/${encodeURIComponent(id)}/mqdefault.jpg`;
const msg = (el, text, isErr) => { el.textContent = text || ""; el.classList.toggle("err", !!isErr); };

function el(tag, props, ...kids) {
  const e = document.createElement(tag);
  Object.assign(e, props || {});
  for (const k of kids) e.append(k);
  return e;
}

function trackRow(t, buttons, cur) {
  const info = el("div", { className: "t" }, t.title || t.id, el("br"), el("small", {}, `${t.author || ""}  ${fmt(t.duration)}`));
  const li = el("li", { className: cur ? "cur" : "" }, el("img", { src: thumb(t.id), alt: "", loading: "lazy" }), info);
  for (const [label, title, fn] of buttons) li.append(el("button", { textContent: label, title, onclick: fn }));
  return li;
}

const cmd = (c) => call("POST", "/api/web/cmd", Object.assign({ cid: pc || undefined }, c))
  .then(poll).catch((e) => msg($("search-msg"), e.message, true));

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
    poll();
  } catch (e) { msg($("login-msg"), e.message, true); }
};
$("back").onclick = () => { $("f-code").hidden = true; $("f-name").hidden = false; msg($("login-msg"), ""); };
$("logout").onclick = async () => { await call("POST", "/api/web/logout").catch(() => {}); state = null; show(false); };

function show(signedIn) {
  $("login").hidden = signedIn;
  $("app").hidden = !signedIn;
  $("logout").hidden = !signedIn;
  if (!signedIn) $("who").textContent = "";
}

// ---------------------------------------------------------------- player --
document.querySelectorAll("[data-cmd]").forEach((b) => (b.onclick = () => cmd({ cmd: b.dataset.cmd })));
document.querySelectorAll("[data-set]").forEach((b) => {
  b.onclick = () => {
    if (!state) return;
    const key = b.dataset.set;
    let value = !state[key];
    if (key === "loop") value = { off: "all", all: "one", one: "off" }[state.loop] || "off";
    cmd({ cmd: "set", key, value });
  };
});
$("progress").onclick = (ev) => {
  if (!state || !state.dur) return;
  const r = $("progress").getBoundingClientRect();
  cmd({ cmd: "seek", pos: ((ev.clientX - r.left) / r.width) * state.dur });
};
$("volume").oninput = () => { dragVol = true; $("volv").textContent = `${$("volume").value}%`; };
$("volume").onchange = () => { dragVol = false; cmd({ cmd: "volume", value: $("volume").value / 100 }); };

$("f-search").onsubmit = async (ev) => {
  ev.preventDefault();
  const q = $("q").value.trim();
  if (!q) return;
  msg($("search-msg"), "Searching...");
  try {
    const r = await call("GET", `/api/web/search?q=${encodeURIComponent(q)}`);
    const list = $("results");
    list.replaceChildren();
    if (r.kind === "link") {
      await cmd({ cmd: "add", mode: "queue", tracks: r.results });
      msg($("search-msg"), `${r.results.length} track(s) added to the queue`);
      $("q").value = "";
      return;
    }
    msg($("search-msg"), `${r.results.length} results`);
    for (const t of r.results) {
      list.append(trackRow(t, [
        ["▶", "Play now", () => cmd({ cmd: "add", mode: "now", tracks: [t] })],
        ["\u21B3", "Play next", () => cmd({ cmd: "add", mode: "next", tracks: [t] })],
        ["+", "Add to queue", () => cmd({ cmd: "add", mode: "queue", tracks: [t] })],
      ]));
    }
  } catch (e) { msg($("search-msg"), e.message, true); }
};

let queueSig = "";
function render() {
  const s = state;
  $("offline").hidden = !!(s && s.online !== false);
  if (!s) return;
  const q = s.queue || [];
  const cur = q[(s.idx || 0) - 1];
  $("title").textContent = cur ? cur.title : "Nothing playing";
  $("author").textContent = cur ? cur.author : "";
  if (cur) { if ($("cover").dataset.id !== cur.id) { $("cover").src = thumb(cur.id); $("cover").dataset.id = cur.id; } }
  else { $("cover").removeAttribute("src"); delete $("cover").dataset.id; }
  const pos = (s.pos || 0) + (s.playing ? (Date.now() - shownAt) / 1000 : 0);
  const dur = s.dur || (cur && cur.duration) || 0;
  $("pos").textContent = fmt(Math.min(pos, dur || pos));
  $("dur").textContent = fmt(dur);
  $("fill").style.width = dur ? `${Math.min(100, (pos / dur) * 100)}%` : "0";
  $("play").textContent = s.playing ? "\u275A\u275A" : "\u25B6";
  if (!dragVol) { $("volume").value = Math.round((s.volume || 0) * 100); $("volv").textContent = `${$("volume").value}%`; }
  $("t-loop").textContent = `Repeat: ${s.loop || "off"}`;
  $("t-loop").classList.toggle("on", s.loop && s.loop !== "off");
  for (const k of ["shuffle", "autoplay", "sponsorblock", "video", "spatial"]) $(`t-${k}`).classList.toggle("on", !!s[k]);

  const sig = `${s.idx}|${q.map((t) => t.id).join(",")}`;
  if (sig !== queueSig) {
    queueSig = sig;
    $("qcount").textContent = `(${q.length})`;
    const list = $("queue");
    list.replaceChildren();
    q.forEach((t, i) => {
      const index = i + 1;
      list.append(trackRow(t, [
        ["▶", "Play", () => cmd({ cmd: "jump", index, id: t.id })],
        ["✕", "Remove", () => cmd({ cmd: "remove", index, id: t.id })],
      ], index === s.idx));
    });
  }
}

// ------------------------------------------------------------- computers --
let pcSig = "";
async function loadComputers() {
  const r = await call("GET", "/api/web/computers");
  const list = r.computers || [];
  $("who").textContent = r.player;
  if (!list.some((c) => c.cid === pc)) pc = list.length ? list[0].cid : "";
  localStorage.setItem("ccyt_pc", pc);
  const sig = list.map((c) => `${c.cid}|${c.label}|${c.playing}`).join(",") + pc;
  if (sig !== pcSig) {
    pcSig = sig;
    const sel = $("pc");
    sel.replaceChildren(...list.map((c) =>
      el("option", { value: c.cid, textContent: `${c.playing ? "\u25B6 " : ""}${c.label}`, selected: c.cid === pc })));
    sel.hidden = list.length < 2;
  }
  $("nopc").hidden = list.length > 0;
  return list.length > 0;
}
$("pc").onchange = () => {
  pc = $("pc").value;
  localStorage.setItem("ccyt_pc", pc);
  queueSig = "";
  poll();
};

function renderRights() {
  const r = info;
  const canSee = r && r.online && r.role;
  $("rights").hidden = !canSee;
  if (!canSee) return;
  const open = r.role === "open";
  $("r-open").hidden = !open;
  $("f-user").hidden = r.role !== "owner";
  $("r-info").textContent = open ? "" :
    r.role === "owner" ? "You own this computer." : `Owner: ${r.owner || "-"}. You may use this player.`;
  const sig = JSON.stringify([r.role, r.owner, r.users]);
  if ($("r-users").dataset.sig === sig) return;
  $("r-users").dataset.sig = sig;
  const chips = [];
  if (r.owner) chips.push(el("li", { className: "owner", title: "Owner" }, `${r.owner} (owner)`));
  for (const u of r.users || []) {
    const li = el("li", {}, u);
    if (r.role === "owner") {
      li.append(el("button", { textContent: "make owner", title: `Make ${u} the owner`, onclick: () => {
        if (confirm(`Make ${u} the owner of this computer? You keep your rights as a user.`)) cmd({ cmd: "perm", action: "owner", player: u });
      } }));
      li.append(el("button", { textContent: "\u2715", title: `Remove ${u}`, onclick: () => cmd({ cmd: "perm", action: "remove", player: u }) }));
    }
    chips.push(li);
  }
  $("r-users").replaceChildren(...chips);
}
$("claim").onclick = () => cmd({ cmd: "perm", action: "claim" });
$("f-user").onsubmit = (ev) => {
  ev.preventDefault();
  const player = $("newuser").value.trim();
  $("newuser").value = "";
  cmd({ cmd: "perm", action: "add", player });
};

async function poll() {
  try {
    const any = await loadComputers();
    show(true);
    if (!any) { info = null; state = null; renderRights(); $("offline").hidden = true; return; }
    const r = await call("GET", `/api/web/state?cid=${encodeURIComponent(pc)}`);
    info = r;
    state = r.online ? Object.assign({ online: true }, r.state || {}) : { online: false };
    shownAt = Date.now();
    render();
    renderRights();
  } catch (e) {
    if (e.status === 401) show(false);
    else if (e.status === 403) { pcSig = ""; pc = ""; }
  }
}

setInterval(poll, 1500);
setInterval(() => state && state.playing && render(), 500);
poll();
