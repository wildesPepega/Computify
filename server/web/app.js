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
  .then(poll).catch((e) => (c.cmd === "perm" ? alert(e.message) : msg($("search-msg"), e.message, true)));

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
      if (r.results.length) await cmd({ cmd: "add", mode: "queue", tracks: r.results });
      $("q").value = "";
      let total = r.results.length;
      if (r.more) {
        // long Spotify/Deezer lists: the rest is converted while the first tracks play
        msg($("search-msg"), `${total} track(s) added, loading the rest...`);
        const rest = await call("GET", `/api/web/search?more=${encodeURIComponent(r.more)}`);
        if (rest.results.length) await cmd({ cmd: "add", mode: "queue", tracks: rest.results });
        total += rest.results.length;
      }
      msg($("search-msg"), `${total} track(s) added to the queue`);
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

// ------------------------------------------------------ playback options --
let computers = [];
$("o-follow").onchange = () => cmd({ cmd: "follow", leader: $("o-follow").value });
const setOpt = (key, value) => cmd({ cmd: "set", key, value });
$("o-crossfade").onchange = () => setOpt("crossfade", Number($("o-crossfade").value));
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
function renderOptions(s) {
  $("opts").hidden = s.crossfade === undefined;
  if (s.crossfade === undefined) return;
  const focus = document.activeElement;
  // multiroom: play along with another computer (same track, same position)
  const f = info && info.follow;
  const others = computers.filter((c) => c.cid !== pc);
  const opts = [el("option", { value: "", textContent: "plays alone" }),
    ...others.map((c) => el("option", { value: c.cid, textContent: `plays along with ${c.label}` }))];
  if (f && !others.some((c) => c.cid === f.cid)) opts.push(el("option", { value: f.cid, textContent: `plays along with ${f.label || "an offline computer"}` }));
  const fsig = opts.map((o) => o.value + o.textContent).join("|");
  if (focus !== $("o-follow") && $("o-follow").dataset.sig !== fsig) { $("o-follow").replaceChildren(...opts); $("o-follow").dataset.sig = fsig; }
  if (focus !== $("o-follow")) $("o-follow").value = f ? f.cid : "";
  const fl = (info && info.followers) || [];
  $("o-followers").textContent = fl.length ? `Playing along with this computer: ${fl.map((x) => x.label || "?").join(", ")}. Their controls act on this one.` :
    f ? "Controls on this computer act on the one it plays along with. Volume stays separate." : "";
  if (focus !== $("o-crossfade")) selectValue($("o-crossfade"), s.crossfade);
  if (focus !== $("o-idlestop")) selectValue($("o-idlestop"), s.idlestop || 0);
  if (focus !== $("o-quietmode")) $("o-quietmode").value = s.quietmode === "limit" ? "limit" : "pause";
  if (focus !== $("o-quietvol")) { $("o-quietvol").value = Math.round((s.quietvol ?? 0.3) * 100); $("o-qvolv").textContent = `${$("o-quietvol").value}%`; }
  $("o-qvol-l").hidden = s.quietmode !== "limit";
  const [a, b] = (s.quiet || "").split("-");
  const pad = (t) => (t ? t.trim().replace(/^(\d):/, "0$1:") : "");
  if (focus !== $("o-qfrom") && focus !== $("o-qto")) { $("o-qfrom").value = pad(a); $("o-qto").value = pad(b); }
  $("o-qnow").textContent = s.quietnow ? "Quiet hours are active now. " : "";
}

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
  renderOptions(s);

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
  computers = list;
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

const FLAGS = ["play", "queue", "volume", "settings", "ingame", "manage"];
const PRESETS = {
  listener: ["play", "volume"], dj: ["play", "queue", "volume", "ingame"],
  trusted: ["play", "queue", "volume", "settings", "ingame"], admin: FLAGS,
};
const CC_COLORS = {
  white: "#f0f0f0", orange: "#f2b233", magenta: "#e57fd8", lightBlue: "#99b2f2", yellow: "#dede6c", lime: "#7fcc19",
  pink: "#f2b2cc", gray: "#7f7f7f", lightGray: "#b5b5b5", cyan: "#4c99b2", purple: "#b266e5", blue: "#3366cc",
  brown: "#7f664c", green: "#57a64e", red: "#cc4c4c", black: "#444",
};
let groups = [];
let canManage = false;

function whoChip(label, color) {
  const c = el("span", { className: "who" }, label);
  if (color) c.style.borderColor = CC_COLORS[color] || "";
  return c;
}

function ruleRow(r, editable, removable) {
  const tr = el("tr", {});
  tr.append(el("td", {}, whoChip(r.label, r.color)));
  for (const f of FLAGS) {
    const st = r.owner ? "ok" : r.allow.includes(f) ? "ok" : r.deny.includes(f) ? "no" : "";
    const td = el("td", {});
    const b = el("button", {
      className: `cell ${st}`, textContent: st === "ok" ? "✓" : st === "no" ? "✕" : "·",
      disabled: !editable, title: st === "ok" ? "allowed" : st === "no" ? "denied" : "inherited",
    });
    b.onclick = () => {
      const allow = r.allow.filter((x) => x !== f), deny = r.deny.filter((x) => x !== f);
      if (st === "") allow.push(f); else if (st === "ok") deny.push(f);
      cmd({ cmd: "perm", action: "rule", who: r.who, allow, deny });
    };
    td.append(b);
    tr.append(td);
  }
  const act = el("td", { className: "act" });
  if (r.canOwn) act.append(el("button", { className: "ghost", textContent: "♛", title: `Make ${r.who} the owner`, onclick: () => {
    if (confirm(`Make ${r.who} the owner of this computer? You keep full rights.`)) cmd({ cmd: "perm", action: "owner", player: r.who });
  } }));
  if (removable) act.append(el("button", { className: "ghost", textContent: "✕", title: "Remove this rule",
    onclick: () => cmd({ cmd: "perm", action: "rule", who: r.who, allow: [], deny: [] }) }));
  tr.append(act);
  return tr;
}

function renderRights() {
  const r = info;
  const canSee = r && r.online && r.role;
  $("rights").hidden = !canSee;
  if (!canSee) return;
  const open = r.role === "open";
  const flags = r.flags || [];
  canManage = !open && flags.includes("manage");
  const boss = r.role === "owner" || r.role === "admin";
  // grey out what this player may not do here
  for (const f of FLAGS) $("app").classList.toggle(`lack-${f}`, !open && !flags.includes(f));
  $("r-open").hidden = !open;
  $("f-rule").hidden = !canManage;
  $("r-table").hidden = open;
  $("r-info").textContent = open ? "" : r.role === "owner" ? "You own this computer." :
    `Owner: ${r.owner || "-"}. ${r.role === "admin" ? "You are a server admin." : `You may: ${flags.join(", ") || "nothing"}.`}`;
  const sig = JSON.stringify([r.role, r.owner, r.rules, flags, groups.map((g) => [g.id, g.name, g.color])]);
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
  sel.replaceChildren(el("option", { value: "", textContent: "Player..." }),
    ...groups.filter((g) => !used.has(`g:${g.id}`)).map((g) => el("option", { value: `g:${g.id}`, textContent: `@${g.name}` })));
  sel.value = [...sel.options].some((o) => o.value === keep) ? keep : "";
  $("rule-player").hidden = sel.value !== "";
}
$("rule-who").onchange = () => { $("rule-player").hidden = $("rule-who").value !== ""; };
$("claim").onclick = () => cmd({ cmd: "perm", action: "claim" });
$("f-rule").onsubmit = (ev) => {
  ev.preventDefault();
  const who = $("rule-who").value || $("rule-player").value.trim();
  if (!/^(g:[0-9a-f]+|[A-Za-z0-9_]{3,16})$/.test(who)) return;
  $("rule-player").value = "";
  cmd({ cmd: "perm", action: "rule", who, allow: PRESETS[$("rule-preset").value], deny: [] });
};

// ---------------------------------------------------------------- groups --
async function groupCmd(body) {
  try { await call("POST", "/api/web/groups", body); await loadGroups(); }
  catch (e) { alert(e.message); }
}
let groupSig = "";
async function loadGroups() {
  const r = await call("GET", "/api/web/groups");
  groups = r.groups || [];
  $("groups").hidden = false;
  if (!$("g-color").options.length) {
    $("g-color").replaceChildren(...(r.colors || Object.keys(CC_COLORS)).map((c) => el("option", { value: c, textContent: c })));
    $("g-color").value = "lightBlue";
  }
  const sig = JSON.stringify(groups);
  if (sig === groupSig) return;
  groupSig = sig;
  $("g-list").replaceChildren(...groups.map((g) => {
    const li = el("li", {});
    const head = el("div", { className: "row between" });
    const name = el("span", { className: "gname" }, el("i", { className: "dot" }), `@${g.name}`);
    name.firstChild.style.background = CC_COLORS[g.color] || "#888";
    head.append(name, el("span", { className: "muted small" }, `by ${g.owner}`));
    li.append(head);
    const chips = el("ul", { className: "chips" });
    for (const m of g.members) {
      const c = el("li", {}, m);
      if (g.edit) c.append(el("button", { textContent: "✕", title: `Remove ${m}`, onclick: () => groupCmd({ action: "remove", id: g.id, player: m }) }));
      chips.append(c);
    }
    if (!g.members.length) chips.append(el("li", { className: "muted" }, "no members"));
    li.append(chips);
    if (g.edit) {
      const f = el("form", { className: "row" });
      const inp = el("input", { placeholder: "Add member", maxLength: 16, pattern: "[A-Za-z0-9_]{3,16}", required: true });
      const col = el("select", {}, ...Object.keys(CC_COLORS).map((c) => el("option", { value: c, textContent: c, selected: c === g.color })));
      col.onchange = () => groupCmd({ action: "update", id: g.id, color: col.value });
      f.append(inp, el("button", { type: "submit", textContent: "Add" }), col,
        el("button", { type: "button", className: "ghost", textContent: "Rename", onclick: () => {
          const n = prompt("New name", g.name);
          if (n && n.trim()) groupCmd({ action: "update", id: g.id, name: n.trim() });
        } }),
        el("button", { type: "button", className: "ghost", textContent: "Delete", onclick: () => {
          if (confirm(`Delete @${g.name}? Its rules on all computers stop working.`)) groupCmd({ action: "delete", id: g.id });
        } }));
      f.onsubmit = (ev) => { ev.preventDefault(); groupCmd({ action: "add", id: g.id, player: inp.value.trim() }); };
      li.append(f);
    }
    return li;
  }));
}
$("f-group").onsubmit = (ev) => {
  ev.preventDefault();
  const name = $("g-name").value.trim();
  $("g-name").value = "";
  if (name) groupCmd({ action: "create", name, color: $("g-color").value });
};

let pollN = 0;
async function poll() {
  try {
    const any = await loadComputers();
    show(true);
    if (pollN++ % 4 === 0) await loadGroups();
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
