--[[ ytplayer.lua - YouTube player for CC:Tweaked
  Requires:  Advanced Computer, at least 1 speaker, optionally any number of (advanced) monitors.
  Server:    ccyt-server (Rust), see README.

  Usage:     ytplayer [server-url] [key]
             (values are saved, afterwards just run "ytplayer")
             ytplayer setup      stereo: assign speakers to left / right / both
             ytplayer webtest <name>   check Player Detector + Chat Box for web logins
             ytplayer rights     show who may use this player
             ytplayer owner <name>     set the owner (manages rights, also in the web dashboard)
             ytplayer allow <name>     / ytplayer deny <name>: add / remove a player
             With an owner or users, monitors and keyboard only work while one of them is
             within ytplayer.lockrange (8) blocks of a Player Detector (ytplayer.lock).
  Options:   set ytplayer.scale 0.5        fixed text scale for monitors (default: auto)
             set ytplayer.roles monitor_0=now,monitor_1=list
                                          roles: full | now | list | art
  Keyboard (computer): type = search, Enter = search/load URL, Tab = switch view,
             left/right = -/+10 s, up/down = scroll, Space (empty search) = pause
]]

local DEFAULT_SERVER = nil -- filled in automatically when downloaded from the server
local VERSION = "dev"      -- filled in by the server (client auto-update)

-- ------------------------------------------------------------ Settings -----
settings.define("ytplayer.server", { description = "URL of the ccyt-server", type = "string" })
settings.define("ytplayer.key", { description = "API key (CCYT_TOKEN)", type = "string" })
settings.define("ytplayer.volume", { description = "Volume 0..3", type = "number", default = 1 })
settings.define("ytplayer.scale", { description = "Monitor text scale (auto or 0.5..5)", type = "string", default = "auto" })
settings.define("ytplayer.roles", { description = "Monitor roles, e.g. monitor_0=now,monitor_1=list", type = "string", default = "" })
settings.define("ytplayer.video", { description = "Show the video on the largest cover screen", type = "boolean", default = true })
settings.define("ytplayer.fps", { description = "Video frames per second (1..20, Minecraft runs 20 ticks/s)", type = "number", default = 20 })
settings.define("ytplayer.spatial", { description = "Positional speaker sound (false = same loudness further away)", type = "boolean", default = true })
settings.define("ytplayer.videooffset", { description = "Video delay in seconds vs. audio (+ = later)", type = "number", default = 0 })
settings.define("ytplayer.sponsorblock", { description = "Skip SponsorBlock segments (sponsors, non-music parts)", type = "boolean", default = true })
settings.define("ytplayer.sbcats", { description = "SponsorBlock categories", type = "string", default = "sponsor,selfpromo,interaction,music_offtopic" })
settings.define("ytplayer.crossfade", { description = "Crossfade between tracks in seconds (0 = off)", type = "number", default = 4 })
settings.define("ytplayer.idlestop", { description = "Pause after this many minutes with nobody near the Player Detector (0 = off)", type = "number", default = 0 })
settings.define("ytplayer.idlerange", { description = "Player Detector range for idlestop (blocks)", type = "number", default = 16 })
settings.define("ytplayer.quiet", { description = "Quiet hours, e.g. 22:00-07:00 (server time, empty = off)", type = "string", default = "" })
settings.define("ytplayer.quietmode", { description = "During quiet hours: pause | limit (volume capped at quietvol)", type = "string", default = "pause" })
settings.define("ytplayer.quietvol", { description = "Volume cap during quiet hours with quietmode=limit (0..1)", type = "number", default = 0.3 })
settings.define("ytplayer.lyrics", { description = "Show synced lyrics on big screens (lrclib.net)", type = "boolean", default = true })
settings.define("ytplayer.skipvotes", { description = "Web votes needed to skip a track", type = "number", default = 2 })
settings.define("ytplayer.alarms", { description = "Alarms (set in the web dashboard)", type = "table", default = {} })
settings.define("ytplayer.autoplay", { description = "Continue with related tracks when the queue ends", type = "boolean", default = true })
settings.define("ytplayer.autoupdate", { description = "Update this program from the server on start", type = "boolean", default = true })
settings.define("ytplayer.speakers", { description = "Stereo roles, e.g. speaker_0=left,speaker_1=right (ytplayer setup)", type = "string", default = "" })
settings.define("ytplayer.web", { description = "Connect to the web dashboard (remote control)", type = "boolean", default = true })
settings.define("ytplayer.owner", { description = "Owner (Minecraft name): manages rights, see 'ytplayer rights'", type = "string", default = "" })
settings.define("ytplayer.rules", { description = "Rights of everyone / groups / players (ytplayer rights, web dashboard)", type = "table", default = {} })
settings.define("ytplayer.lock", { description = "With an owner: monitors and keyboard only work while a player with in-game rights is near the Player Detector", type = "boolean", default = true })
settings.define("ytplayer.lockrange", { description = "Player Detector range for the lock (blocks)", type = "number", default = 8 })
settings.define("ytplayer.webrange", { description = "Player Detector range for web logins (blocks)", type = "number", default = 16 })
settings.define("ytplayer.hidequeue", { description = "Displays with a hidden queue (set via the Queue button)", type = "string", default = "" })

local args = { ... }

-- Private chat message via an Advanced Peripherals Chat Box. Returns ok, error.
-- 0.7: sendMessageToPlayer(msg, player, prefix). 0.8+: that function is gone, the target is
-- the `player` option of sendMessage. Only use the option form when the old function is
-- missing: in 0.7 sendMessage has positional arguments and would broadcast to everyone.
local function sendPrivate(box, text, player)
  if box.sendMessageToPlayer then
    local ok, res, err = pcall(box.sendMessageToPlayer, text, player, "Computify")
    if ok and res then return true end
    return false, tostring(ok and err or res)
  end
  if box.sendMessage then
    local ok, res, err = pcall(box.sendMessage, text, { player = player, prefix = "Computify" })
    if ok and res then return true end
    return false, tostring(ok and err or res)
  end
  return false, "chat box has no known send function"
end

-- --------------------------------------------------------- Stereo setup ----
-- ------------------------------------------------------------- Rights -------
-- Like Discord: the owner has every right. Rules for "everyone", groups ("g:<id>", managed in
-- the web dashboard, members pushed by the server) and players allow or deny single rights.
-- Order: everyone, then groups, then the player's own rule; deny first, then allow.
-- No owner and no rules = open for everyone (old behaviour).
local FLAGS = { "play", "queue", "volume", "settings", "ingame", "manage" }
local FLAG_OK = {}
for _, f in ipairs(FLAGS) do FLAG_OK[f] = true end
local PRESETS = {
  listener = { "play", "volume" },
  dj = { "play", "queue", "volume", "ingame" },
  trusted = { "play", "queue", "volume", "settings", "ingame" },
  admin = FLAGS,
}

local function nameOk(n) return type(n) == "string" and #n >= 3 and #n <= 16 and not n:find("[^%w_]") end
local function whoOk(w) return w == "everyone" or nameOk(w) or (type(w) == "string" and w:match("^g:%x+$") ~= nil and #w <= 34) end
local function flagList(l)
  local out, seen = {}, {}
  if type(l) == "table" then
    for _, f in ipairs(l) do
      if FLAG_OK[f] and not seen[f] then seen[f] = true; out[#out + 1] = f end
    end
  end
  return out
end
local function aclOwner()
  local o = settings.get("ytplayer.owner") or ""
  return nameOk(o) and o or nil
end
local function aclRules()
  local r, out = settings.get("ytplayer.rules"), {}
  if type(r) ~= "table" then return out end
  for _, e in ipairs(r) do
    if type(e) == "table" and whoOk(e.who) then out[#out + 1] = { who = e.who, allow = flagList(e.allow), deny = flagList(e.deny) } end
  end
  return out
end
local function aclOpen() return aclOwner() == nil and #aclRules() == 0 end
local function sameName(a, b) return type(a) == "string" and type(b) == "string" and a:lower() == b:lower() end
local function isOwner(name) return sameName(aclOwner(), name) end
local function isAdmin(name)
  local l = settings.get("ytplayer.admins")
  if type(l) ~= "table" then return false end
  for _, n in ipairs(l) do if sameName(n, name) then return true end end
  return false
end
local function groupCache()
  local g = settings.get("ytplayer.groupcache")
  return type(g) == "table" and g or {}
end
local function inGroup(gid, name)
  local g = groupCache()[gid]
  if type(g) ~= "table" or type(g.members) ~= "table" then return false end
  for _, n in ipairs(g.members) do if sameName(n, name) then return true end end
  return false
end
-- set of rights {flag = true} of a player on this computer
local function perms(name)
  local p = {}
  if not nameOk(name) then return p end
  if aclOpen() or isOwner(name) or isAdmin(name) then
    for _, f in ipairs(FLAGS) do p[f] = true end
    return p
  end
  local function apply(list)
    for _, e in ipairs(list) do for _, f in ipairs(e.deny) do p[f] = nil end end
    for _, e in ipairs(list) do for _, f in ipairs(e.allow) do p[f] = true end end
  end
  local everyone, groups, own = {}, {}, {}
  for _, e in ipairs(aclRules()) do
    if e.who == "everyone" then everyone[#everyone + 1] = e
    elseif e.who:sub(1, 2) == "g:" then
      if inGroup(e.who:sub(3), name) then groups[#groups + 1] = e end
    elseif sameName(e.who, name) then own[#own + 1] = e end
  end
  apply(everyone); apply(groups); apply(own)
  return p
end
local function can(name, flag) return perms(name)[flag] == true end
local function hasRights(name) return next(perms(name)) ~= nil end
local function whoLabel(w)
  if w == "everyone" then return "everyone" end
  if w:sub(1, 2) == "g:" then
    local g = groupCache()[w:sub(3)]
    return "@" .. (type(g) == "table" and tostring(g.name) or "?")
  end
  return w
end
local function setRule(who, allow, deny)
  local out, done = {}, false
  allow, deny = flagList(allow), flagList(deny)
  for _, e in ipairs(aclRules()) do
    if sameName(e.who, who) then
      if not done and (#allow > 0 or #deny > 0) then out[#out + 1] = { who = e.who, allow = allow, deny = deny } end
      done = true
    else
      out[#out + 1] = e
    end
  end
  if not done and (#allow > 0 or #deny > 0) then out[#out + 1] = { who = who, allow = allow, deny = deny } end
  settings.set("ytplayer.rules", out)
  settings.save()
end
local function ruleOf(who)
  for _, e in ipairs(aclRules()) do if sameName(e.who, who) then return e end end
end
local function setOwner(n)
  settings.set("ytplayer.owner", n or "")
  settings.save()
  if n then setRule(n, {}, {}) end
end
local function ruleText(e)
  local t = whoLabel(e.who) .. ": " .. (#e.allow > 0 and table.concat(e.allow, " ") or "-")
  if #e.deny > 0 then t = t .. " (not " .. table.concat(e.deny, " ") .. ")" end
  return t
end
local function rightsText()
  if aclOpen() then return "open: everyone may use this player" end
  local n = #aclRules()
  return "owner " .. (aclOwner() or "-") .. ", " .. n .. " rule" .. (n == 1 and "" or "s")
end
-- "@name" -> "g:<id>" from the group cache
local function parseWho(w)
  if w == "everyone" or nameOk(w) then return w end
  if type(w) == "string" and w:sub(1, 1) == "@" then
    for gid, g in pairs(groupCache()) do
      if type(g) == "table" and sameName(g.name, w:sub(2)) then return "g:" .. gid end
    end
  end
end

-- old formats: the web whitelist and the user list become rules
do
  local old = settings.get("ytplayer.webusers")
  local users = settings.get("ytplayer.users")
  local list = {}
  for _, v in pairs({ old or false, users or false }) do
    if type(v) == "string" then for n in v:gmatch("[^,%s]+") do if nameOk(n) then list[#list + 1] = n end end end
  end
  if #list > 0 and #aclRules() == 0 then
    local rules = {}
    for _, n in ipairs(list) do rules[#rules + 1] = { who = n, allow = PRESETS.trusted, deny = {} } end
    settings.set("ytplayer.rules", rules)
  end
  if old ~= nil or users ~= nil then
    settings.unset("ytplayer.webusers"); settings.unset("ytplayer.users"); settings.save()
  end
end

if args[1] == "rights" or args[1] == "owner" or args[1] == "allow" or args[1] == "deny" then
  local cmd, name, preset = args[1], args[2], args[3] or "trusted"
  if cmd == "owner" then
    if name == "-" then setOwner(nil)
    elseif nameOk(name) then setOwner(name)
    else error("Usage: ytplayer owner <minecraft name>   (- = no owner)", 0) end
  elseif cmd ~= "rights" then
    local who = parseWho(name)
    if not who then
      error("Usage: ytplayer " .. cmd .. " <minecraft name | @group | everyone>" ..
        (cmd == "allow" and " [listener|dj|trusted|admin]" or ""), 0)
    end
    if cmd == "allow" then
      if not PRESETS[preset] then error("Presets: listener, dj, trusted, admin", 0) end
      setRule(who, PRESETS[preset], {})
    else
      setRule(who, {}, {})
    end
  end
  print("Rights: " .. rightsText())
  for _, e in ipairs(aclRules()) do print("  " .. ruleText(e)) end
  if not aclOpen() then
    print("Lock: " .. (settings.get("ytplayer.lock") == false and "off" or
      ("monitors/keyboard only work while a player with in-game rights is within " ..
       (settings.get("ytplayer.lockrange") or 8) .. " blocks of the Player Detector")))
  end
  return
end

local function parseSpeakerRoles()
  local out = {}
  for name, role in (settings.get("ytplayer.speakers") or ""):gmatch("([^,=%s]+)%s*=%s*(%a+)") do
    if role == "left" or role == "right" or role == "both" then out[name] = role end
  end
  return out
end

if args[1] == "setup" then
  local sp = { peripheral.find("speaker") }
  if #sp == 0 then error("No speaker attached.", 0) end
  local roles = parseSpeakerRoles()
  print("Stereo setup. Each speaker plays a tone; stand where you listen and answer:")
  print("  l = left, r = right, b = both (mono), Enter = play again")
  local tone = {}
  for i = 1, 24000 do tone[i] = math.floor(math.sin(i * 2 * math.pi * 523 / 48000) * 50 * math.min(1, (24000 - i) / 2400)) end
  for _, s in ipairs(sp) do
    local name = peripheral.getName(s)
    while true do
      pcall(s.stop)
      s.playAudio(tone, 1)
      write(name .. " (now " .. (roles[name] or "both") .. "): ")
      local a = (read() or ""):lower()
      local role = ({ l = "left", r = "right", b = "both" })[a]
      if role then roles[name] = role; break end
    end
  end
  local parts = {}
  for name, role in pairs(roles) do parts[#parts + 1] = name .. "=" .. role end
  table.sort(parts)
  settings.set("ytplayer.speakers", table.concat(parts, ","))
  settings.save()
  print("Saved: " .. table.concat(parts, ", "))
  return
end

-- web login diagnostics: ytplayer webtest <minecraft name>
if args[1] == "webtest" then
  local name = args[2] or ""
  if name == "" then error("Usage: ytplayer webtest <minecraft name>", 0) end
  local range = tonumber(settings.get("ytplayer.webrange")) or 16
  print("Peripherals:")
  for _, n in ipairs(peripheral.getNames()) do print("  " .. n .. " (" .. table.concat({ peripheral.getType(n) }, ", ") .. ")") end
  local function find(...)
    for _, t in ipairs({ ... }) do
      local p = peripheral.find(t)
      if p then return p, t end
    end
  end
  local det, dt = find("player_detector", "playerDetector")
  print("Player Detector: " .. (dt or "NOT FOUND"))
  if det then
    print("  methods: " .. table.concat(peripheral.getMethods(peripheral.getName(det)) or {}, " "))
    local ok, r1, r2 = pcall(det.isPlayerInRange, range, name)
    print("  isPlayerInRange(" .. range .. ", " .. name .. "): ok=" .. tostring(ok) .. " result=" .. tostring(r1) .. " " .. tostring(r2))
    local ok2, list = pcall(det.getPlayersInRange, range)
    print("  getPlayersInRange(" .. range .. "): ok=" .. tostring(ok2) .. " " .. (type(list) == "table" and textutils.serialise(list, { compact = true }) or tostring(list)))
  end
  local box, bt = find("chat_box", "chatBox")
  print("Chat Box: " .. (bt or "NOT FOUND"))
  if box then
    print("  methods: " .. table.concat(peripheral.getMethods(peripheral.getName(box)) or {}, " "))
    local ok, why = sendPrivate(box, "Computify test message (only you can see this)", name)
    print("  private message -> " .. (ok and "sent" or ("FAILED: " .. tostring(why))))
  end
  print("Rights: " .. rightsText())
  local mine = {}
  for _, f in ipairs(FLAGS) do if can(name, f) then mine[#mine + 1] = f end end
  print("  " .. name .. " may: " .. (#mine > 0 and table.concat(mine, " ") or "nothing (no login code)"))
  print("Web connection enabled: " .. tostring(settings.get("ytplayer.web") ~= false))
  return
end

if args[1] then settings.set("ytplayer.server", args[1]) end
if args[2] then settings.set("ytplayer.key", args[2]) end
if args[1] or args[2] then settings.save() end

if not http then error("The HTTP API is disabled in the CC:Tweaked config.", 0) end
if not term.isColour() then error("Please use an Advanced Computer.", 0) end

-- trim, add a missing http:// and strip trailing slashes ("1.2.3.4:8080" -> "http://1.2.3.4:8080")
local function normalizeServer(s)
  s = (s or ""):gsub("^%s+", ""):gsub("%s+$", "")
  if s ~= "" and not s:match("^%a[%w+.-]*://") then s = "http://" .. s end
  return (s:gsub("/+$", ""))
end

local SERVER = normalizeServer(settings.get("ytplayer.server") or DEFAULT_SERVER)
while true do
  local ok, why = false, "no server URL set"
  if SERVER ~= "" then ok, why = http.checkURL(SERVER) end
  if ok then break end
  if SERVER ~= "" then printError("Invalid server URL '" .. SERVER .. "': " .. tostring(why)) end
  write("Server URL (e.g. http://1.2.3.4:8080): ")
  SERVER = normalizeServer(read())
end
if settings.get("ytplayer.server") ~= SERVER then
  settings.set("ytplayer.server", SERVER)
  settings.save()
end
-- --------------------------------------------------------- Self-update ----
local function newer(a, b) -- version a > version b ("1.4.0")
  local x, y = {}, {}
  for n in tostring(a):gmatch("%d+") do x[#x + 1] = tonumber(n) end
  for n in tostring(b):gmatch("%d+") do y[#y + 1] = tonumber(n) end
  for i = 1, 3 do
    if (x[i] or 0) ~= (y[i] or 0) then return (x[i] or 0) > (y[i] or 0) end
  end
  return false
end

if VERSION ~= "dev" and settings.get("ytplayer.autoupdate") ~= false and shell then
  local h = http.get(SERVER .. "/api/health")
  local info = h and textutils.unserialiseJSON(h.readAll() or "")
  if h then h.close() end
  if type(info) == "table" and newer(info.version, VERSION) then
    print("Updating ytplayer " .. VERSION .. " -> " .. tostring(info.version) .. " ...")
    local r = http.get(SERVER .. "/ytplayer.lua")
    local code = r and r.readAll()
    if r then r.close() end
    if code and load(code, "ytplayer", "t") then
      local path = shell.getRunningProgram()
      local f = fs.open(path, "w")
      f.write(code)
      f.close()
      return shell.run(path)
    end
    printError("Update failed, starting the old version.")
  end
end

local WS_SERVER = SERVER:gsub("^http", "ws")
local KEY = settings.get("ytplayer.key") or ""

local RATE = 48000
local CHUNK = 16384 -- samples per WebSocket message (~0.34 s)

-- UI colours: these palette slots stay fixed, the remaining 11 are used by the cover image
local FIXED = { [0] = 0xF0F0F0, [7] = 0x2A2A2A, [8] = 0x9A9A9A, [14] = 0xE53935, [15] = 0x111111 }
local FIXED_PARAM = "0:f0f0f0,7:2a2a2a,8:9a9a9a,e:e53935,f:111111"
local BG, FG, PANEL, DIM, ACC = "f", "0", "7", "8", "e"

-- -------------------------------------------------------------- State -------
local S = {
  queue = {}, idx = 0, playing = false, ended = false,
  startAt = 0, dur = nil, t0 = nil, p0 = 0, pmax = 0,
  volume = settings.get("ytplayer.volume") or 1,
  loop = "off", shuffle = false,
  video = settings.get("ytplayer.video") ~= false,
  spatial = settings.get("ytplayer.spatial") ~= false,
  sponsorblock = settings.get("ytplayer.sponsorblock") ~= false,
  autoplay = settings.get("ytplayer.autoplay") ~= false,
  skips = {}, -- SponsorBlock segments of the current stream (already cut out by the server)
  vfps = nil, -- measured video frame rate (shown in the header)
  results = {}, query = "", tab = "queue",
  gen = 0, vgen = 0, buffering = false, status = nil, statusT = 0, err = nil,
}

local displays, displayByName, speakers = {}, {}, {}
local TERM = term.current()
local needRedraw, needRescan = true, false
local jobs = {}
local lockState = { t = nil, ok = true, why = nil } -- cached result of the rights lock check

local function dirty()
  needRedraw = true
  S.webDirty = true -- report changes to the dashboard at once
  os.queueEvent("ytp_redraw")
end

local toCC
local function setStatus(msg, isErr, secs)
  msg = toCC(tostring(msg))
  S.status, S.err, S.statusT, S.statusDur = msg, isErr and msg or nil, os.clock(), secs or 5
  dirty()
end

-- ------------------------------------------------------------- Helpers ------
-- UTF-8 -> CC charset. The CC font has 256 glyphs: ASCII plus ISO-8859-1 in 160..255
-- (umlauts, accents, ...). The server already transliterates other scripts (Cyrillic, CJK,
-- ...) to ASCII; this maps U+00A0..U+00FF to single bytes and handles the rest as a fallback.
-- Bytes that are no valid UTF-8 are taken as already converted (typed text is CC charset).
local CC_EXTRA = {
  [0x2013] = "-", [0x2014] = "-", [0x2018] = "'", [0x2019] = "'", [0x201A] = "'",
  [0x201C] = '"', [0x201D] = '"', [0x201E] = '"', [0x2022] = "\7", [0x2026] = "...",
  [0x20AC] = "EUR", [0x2122] = "TM", [0x00D7] = "x",
}
function toCC(s)
  if type(s) ~= "string" then return "" end
  if not s:find("[\128-\255]") then return s end
  local byte, t, i, n = string.byte, {}, 1, #s
  while i <= n do
    local b = byte(s, i)
    local len = b >= 0xF0 and b <= 0xF4 and 4 or b >= 0xE0 and b <= 0xEF and 3 or b >= 0xC2 and b <= 0xDF and 2 or 1
    local cp
    if len > 1 and i + len - 1 <= n then
      cp = b % (len == 2 and 32 or len == 3 and 16 or 8)
      for k = 1, len - 1 do
        local c = byte(s, i + k)
        if c < 0x80 or c > 0xBF then cp = nil; break end
        cp = cp * 64 + c % 64
      end
    end
    if cp then
      if cp >= 0xA0 and cp <= 0xFF then t[#t + 1] = string.char(cp)
      elseif CC_EXTRA[cp] then t[#t + 1] = CC_EXTRA[cp]
      elseif cp >= 0x1F000 or (cp >= 0x2600 and cp <= 0x27BF) or (cp >= 0xFE00 and cp <= 0xFE0F)
        or (cp >= 0x200B and cp <= 0x200F) or (cp >= 0x0300 and cp <= 0x036F) then
        -- emoji, variation selectors, zero-width and combining marks: drop
      elseif cp >= 0x80 then t[#t + 1] = "?" end
      i = i + len
    else
      if b < 0x80 or b >= 0xA0 then t[#t + 1] = string.char(b) end -- ASCII / CC byte
      i = i + 1
    end
  end
  return table.concat(t)
end

local function fmtTime(t)
  if not t then return "--:--" end
  t = math.max(0, math.floor(t))
  local h, m, s = math.floor(t / 3600), math.floor(t / 60) % 60, t % 60
  if h > 0 then return string.format("%d:%02d:%02d", h, m, s) end
  return string.format("%d:%02d", m, s)
end

local function trunc(s, n)
  if n <= 0 then return "" end
  if #s <= n then return s end
  if n <= 2 then return s:sub(1, n) end
  return s:sub(1, n - 2) .. ".."
end

local function clamp(v, lo, hi) return math.max(lo, math.min(hi, v)) end

local function query(params)
  local q = {}
  for k, v in pairs(params or {}) do q[#q + 1] = k .. "=" .. textutils.urlEncode(tostring(v)) end
  if KEY ~= "" then q[#q + 1] = "key=" .. textutils.urlEncode(KEY) end
  return #q > 0 and ("?" .. table.concat(q, "&")) or ""
end

local function api(path, params)
  local url = SERVER .. path .. query(params)
  -- music links (Spotify playlists, ...) are converted by the server and can take a while
  local h, err, resp = http.get({ url = url, timeout = 150 })
  local body
  if h then body = h.readAll(); h.close()
  elseif resp then body = resp.readAll(); resp.close() end
  local data = body and textutils.unserialiseJSON(body)
  if not h then error((type(data) == "table" and data.error) or err or "HTTP error", 0) end
  if type(data) ~= "table" then error("invalid server response", 0) end
  return data
end

local function addJob(fn)
  jobs[#jobs + 1] = fn
  os.queueEvent("ytp_job")
end

local function cleanTracks(list)
  local out = {}
  for _, t in ipairs(list or {}) do
    out[#out + 1] = {
      id = t.id, title = toCC(t.title), author = toCC(t.author), duration = t.duration,
      start = tonumber(t.start), -- timestamp from a link (?t=90, &t=1m30s, ...)
    }
  end
  return out
end

-- ----------------------------------------------------------- Playback -------
-- The server cuts SponsorBlock segments out of the stream. Played time (seconds of audio
-- since `start`) therefore maps to a position in the video that jumps over each segment.
local function mapSkips(start, played, skips)
  local pos = start
  for _, sg in ipairs(skips or {}) do
    local a, b = sg[1], sg[2]
    if b > pos then
      if a > pos then
        if pos + played < a then break end
        played = played - (a - pos)
      end
      pos = b
    end
  end
  return pos + played
end

-- inverse: played seconds after `start` at video position `pos`
local function unmapSkips(start, pos, skips)
  local played, cur = 0, start
  for _, sg in ipairs(skips or {}) do
    local a, b = sg[1], sg[2]
    if b > cur then
      if pos < a then break end
      if a > cur then played = played + (a - cur) end
      cur = b
      if pos < cur then return played end
    end
  end
  return played + math.max(0, pos - cur)
end

-- seconds of audio played since the stream started (nil before the first block)
local function playedTime()
  if S.playing and S.t0 then
    return math.max(0, math.min((os.epoch("utc") - S.t0) / 1000, S.pmax - S.p0))
  end
end

local function curPos()
  local played = playedTime()
  if played then return mapSkips(S.p0, played, S.skips) end
  return S.startAt or 0
end

local function bump()
  S.gen = S.gen + 1
  S.vgen = S.vgen + 1
  S.t0 = nil
  os.queueEvent("ytp_ctl")
  os.queueEvent("ytp_art")
  dirty()
end

-- Multiroom: a following computer mirrors another one (the leader). Its controls act on the
-- leader: the command goes to the server, which hands it on.
local function followFwd(cmd)
  if S.controlWs then pcall(S.controlWs.send, textutils.serialiseJSON({ type = "fwd", cmd = cmd })) end
  setStatus("Sent to " .. ((S.follow and S.follow.label) or "the leader"))
end

local function playIndex(i)
  local track = S.queue[i]
  if not track then return end
  if S.follow then return followFwd({ cmd = "jump", index = i, id = track.id }) end
  S.idx, S.playing, S.ended = i, true, false
  S.startAt = track.start or 0
  track.start = nil -- a link timestamp is only used for the first play
  S.dur = track.duration
  bump()
end

local function togglePlay()
  if S.follow then return followFwd({ cmd = "toggle" }) end
  if S.idx == 0 or not S.queue[S.idx] then
    if #S.queue > 0 then playIndex(1) end
    return
  end
  if S.playing then
    S.startAt = curPos()
    S.playing = false
  else
    if S.ended then S.startAt = 0 end
    S.playing, S.ended = true, false
  end
  bump()
end

local function nextIndex(auto)
  local n = #S.queue
  if n == 0 then return nil end
  if auto and S.loop == "one" then return S.idx end
  if S.shuffle and n > 1 then
    local i
    repeat i = math.random(n) until i ~= S.idx
    return i
  end
  if S.idx + 1 <= n then return S.idx + 1 end
  if S.loop == "all" then return 1 end
  return nil
end

local function crossfadeSecs()
  if S.follow then return clamp(tonumber(S.syncXfade) or 0, 0, 12) end
  return clamp(tonumber(settings.get("ytplayer.crossfade")) or 0, 0, 12)
end

-- The track after the current one, fixed once per track (shuffle picks at random). The server
-- crossfades into it, so the automatic track change has to pick the same one.
local function plannedNext()
  local p = S.plan
  local cur = S.queue[S.idx]
  if not cur then S.plan = nil; return nil end
  if S.follow then -- the leader decides what comes next
    S.plan = nil
    if not S.syncNext then return nil end
    for k = S.idx + 1, #S.queue do
      if S.queue[k].id == S.syncNext then S.plan = { from = cur, idx = k, id = S.syncNext }; break end
    end
    if not S.plan then
      for k = 1, #S.queue do
        if S.queue[k].id == S.syncNext then S.plan = { from = cur, idx = k, id = S.syncNext }; break end
      end
    end
    return S.plan
  end
  if S.shuffle and p and p.from == cur and S.queue[p.idx] and S.queue[p.idx].id == p.id then return p end
  local i = nextIndex(true)
  S.plan = i and { from = cur, idx = i, id = S.queue[i].id } or nil
  return S.plan
end

local function nextTrack(auto)
  if S.follow and not auto then return followFwd({ cmd = "next" }) end
  local i = nextIndex(auto)
  local p = auto and S.plan
  if p and p.from == S.queue[S.idx] and S.queue[p.idx] and S.queue[p.idx].id == p.id then i = p.idx end
  if i then
    playIndex(i)
  elseif auto then
    S.playing, S.ended, S.startAt = false, true, 0
    bump()
  end
end

local function prevTrack()
  if S.follow then return followFwd({ cmd = "prev" }) end
  if curPos() > 4 or S.idx <= 1 then
    S.startAt = 0
    bump()
  else
    playIndex(S.idx - 1)
  end
end

local function seek(t)
  if not S.queue[S.idx] then return end
  if S.follow then return followFwd({ cmd = "seek", pos = math.max(0, t) }) end
  if S.dur then t = clamp(t, 0, math.max(0, S.dur - 1)) else t = math.max(0, t) end
  S.startAt = t
  bump()
end

local function setVolume(v)
  S.volume = clamp(math.floor(v * 10 + 0.5) / 10, 0, 3)
  settings.set("ytplayer.volume", S.volume)
  settings.save()
  dirty()
end

-- startIndex: which of the added tracks to start with (playlist link with &v=...)
local function fwdTracks(list)
  local out = {}
  for k, t in ipairs(list) do
    if k > 500 then break end
    out[k] = { id = t.id, title = t.title, author = t.author, duration = t.duration }
  end
  return out
end

local function addTracks(list, playFirst, startIndex)
  if #list == 0 then return end
  if S.follow then return followFwd({ cmd = "add", mode = playFirst and "now" or "queue", tracks = fwdTracks(list) }) end
  local first = #S.queue + 1
  for _, t in ipairs(list) do S.queue[#S.queue + 1] = t end
  local idx = first + clamp(startIndex or 1, 1, #list) - 1
  if playFirst or S.idx == 0 or S.ended then playIndex(idx) else dirty() end
end

local function playNow(track)
  if S.follow then return followFwd({ cmd = "add", mode = "now", tracks = fwdTracks({ track }) }) end
  local pos = S.idx + 1
  table.insert(S.queue, pos, track)
  playIndex(pos)
end

local function removeAt(i)
  if not S.queue[i] then return end
  if S.follow then return followFwd({ cmd = "remove", index = i, id = S.queue[i].id }) end
  table.remove(S.queue, i)
  if i < S.idx then
    S.idx = S.idx - 1
    dirty()
  elseif i == S.idx then
    if S.queue[i] and S.playing then
      playIndex(i)
    else
      S.idx = math.min(S.idx, #S.queue)
      if S.idx == 0 then S.playing = false end
      S.startAt = 0
      bump()
    end
  else
    dirty()
  end
end

local function clearQueue()
  if S.follow then return followFwd({ cmd = "clear" }) end
  S.queue, S.idx, S.playing, S.ended, S.startAt, S.dur = {}, 0, false, false, 0, nil
  bump()
end

local function doSearch(q)
  q = (q or ""):gsub("^%s+", ""):gsub("%s+$", "")
  if q == "" then return end
  local looksLikeLink = q:match("^%a+://") or q:match("^spotify:") or q:match("youtu%.?be") or q:match("youtube%.com")
    or q:match("spotify%.") or q:match("deezer%.") or q:match("tidal%.com") or q:match("music%.apple%.com")
    or q:match("soundcloud%.com")
  setStatus(looksLikeLink and "Loading link..." or ("Searching: " .. q))
  addJob(function()
    local ok, res = pcall(api, "/api/resolve", { q = q, limit = 25 })
    if not ok then return setStatus(tostring(res), true) end
    local list = cleanTracks(res.results)
    if res.kind == "link" then -- the server recognised a video/playlist link
      addTracks(list, false, (tonumber(res.start_index) or 0) + 1)
      if (S.query:gsub("^%s+", ""):gsub("%s+$", "")) == q then S.query = "" end -- clear the input
      S.tab = "queue"
      if #list == 1 and not res.more then
        setStatus("Added: " .. trunc(list[1].title, 40))
      else
        setStatus(#list .. " tracks added" .. (res.more and ", loading more..." or ""), false, res.more and 60 or 5)
      end
      if res.more then
        -- long Spotify/Deezer lists: the server converts the rest while the first tracks play
        addJob(function()
          local ok2, rest = pcall(api, "/api/resolve", { more = res.more })
          if not ok2 then return setStatus(tostring(rest), true) end
          local more = cleanTracks(rest.results)
          addTracks(more, false)
          setStatus(#more .. " more tracks added")
        end)
      end
    else
      S.results = list
      S.tab = "search"
      for _, d in ipairs(displays) do d.scroll.search = 0 end
      setStatus(#list .. " results")
    end
  end)
end

-- ------------------------------------------------------------------ Audio ---
local function stopSpeakers()
  for _, s in ipairs(speakers) do pcall(s.stop) end
end

-- Minecraft clamps a sound's gain to 1: speaker volumes above 1 only make it audible further
-- away. Real loudness above 100 % (and the whole volume with spatial off) is applied to the
-- samples here, with a soft limiter instead of hard clipping. Lookup table: byte -> sample.
local toggleSpatial -- defined with the header (UI)
local gainLut, lutGain = {}, nil
-- volume with the quiet-hours cap (S.quietCap, set by quietLoop)
local function effVolume()
  return S.quietCap and math.min(S.volume, S.quietCap) or S.volume
end
local function sampleGain()
  if S.spatial then return math.max(effVolume(), 1) end
  return effVolume()
end
local function speakerVolume()
  -- spatial off: maximum range (3 = 48 blocks) for the flattest falloff, loudness via samples
  if S.spatial then return effVolume() end
  return 3
end
local function buildLut(g)
  local function tanh(x) local e = math.exp(2 * x); return (e - 1) / (e + 1) end
  local knee = 0.5
  for b = 0, 255 do
    local x = (b - 128) / 128 * g
    if g > 1 then
      local a = math.abs(x)
      if a > knee then a = knee + (1 - knee) * tanh((a - knee) / (1 - knee)) end
      x = x < 0 and -a or a
    end
    gainLut[b] = clamp(math.floor(x * 128 + 0.5), -128, 127)
  end
  lutGain = g
end

-- decodes `len` bytes of PCM starting at byte `from` (one channel plane of a block)
local function decode(msg, from, len)
  local g = sampleGain()
  if g ~= lutGain then buildLut(g) end
  local lut = gainLut
  local out, byte = {}, string.byte
  local last = from + len - 1
  for i = from, last, 4096 do
    local t = { byte(msg, i, math.min(i + 4095, last)) }
    local o = i - from
    for k = 1, #t do out[o + k] = lut[t[k]] end
  end
  return out
end

-- Stereo: speakers set to left/right get their own channel; "both" (default) gets mono.
-- Returns the channel count to request and the plane index (0-based) per speaker.
local function speakerPlanes()
  local roles = parseSpeakerRoles()
  local lr, both = false, false
  local r = {}
  for i, sp in ipairs(speakers) do
    r[i] = roles[peripheral.getName(sp)] or "both"
    if r[i] == "both" then both = true else lr = true end
  end
  local ch = lr and (both and 3 or 2) or 1
  local planes = {}
  for i = 1, #speakers do
    planes[i] = (r[i] == "left" and 0) or (r[i] == "right" and 1) or (ch == 3 and 2) or 0
  end
  return ch, planes
end

local function sbParam()
  if S.follow then return S.syncSb or "" end
  return S.sponsorblock and (settings.get("ytplayer.sbcats") or "") or ""
end

-- Returns "eof", "abort" or "error", msg
local function streamTrack(track, start, gen)
  S.buffering = true
  dirty()
  local ch, planes = speakerPlanes()
  local xfade = crossfadeSecs()
  local plan = xfade > 0 and plannedNext()
  local sentNext = plan and plan.id or ""
  local url = WS_SERVER .. "/api/stream" .. query({
    id = track.id, start = string.format("%.2f", start), chunk = CHUNK, ch = ch, sb = sbParam(),
    xfade = xfade, next = sentNext,
  })
  local ws, err = http.websocket(url)
  if not ws then return "error", err or "WebSocket connection failed" end
  if S.gen ~= gen then ws.close(); return "abort" end

  -- Own inbox: the generic os.pullEvent() used while waiting for the speaker must not
  -- swallow websocket_message events (CC delivers messages only as events).
  local inbox = {}
  local function receive(timeout)
    if #inbox > 0 then return table.unpack(table.remove(inbox, 1)) end
    return ws.receive(timeout)
  end
  local function waitEvent()
    local ev = { os.pullEvent() }
    if ev[1] == "websocket_message" and ev[2] == url then inbox[#inbox + 1] = { ev[3], ev[4] } end
  end

  local ok, res, emsg = pcall(function()
    local first = receive(30)
    if S.gen ~= gen then return "abort" end
    local meta = first and textutils.unserialiseJSON(first)
    if type(meta) ~= "table" then return "error", "no response from server" end
    if meta.type == "error" then return "error", meta.msg end
    if meta.duration then S.dur = meta.duration end
    S.p0, S.pmax, S.t0 = start, start, nil
    S.skips = type(meta.skips) == "table" and meta.skips or {}
    local sps = speakers -- the planes belong to this speaker list
    if (tonumber(meta.ch) or 1) ~= ch then -- older server: mono only
      ch = tonumber(meta.ch) or 1
      for i in pairs(planes) do planes[i] = 0 end
    end
    -- tells the server which track to crossfade into (the queue may change while playing)
    local function request()
      if xfade > 0 then
        local p = plannedNext()
        local id = p and p.id or ""
        if id ~= sentNext then
          ws.send(textutils.serialiseJSON({ next = id }))
          sentNext = id
        end
      end
      ws.send("n")
    end
    request()
    while true do
      local msg, bin = receive(30)
      if S.gen ~= gen then return "abort" end
      if not msg then return "error", "timeout while streaming" end
      if not bin then
        local m = textutils.unserialiseJSON(msg) or {}
        if m.type == "eof" then return "eof" end
        if m.type == "error" then return "error", m.msg end
        if m.type == "next" then
          -- crossfade: the stream continues with the next track. It starts where the audio
          -- queued so far ends.
          local p = S.plan
          local i = (p and S.queue[p.idx] and S.queue[p.idx].id == m.id) and p.idx or nil
          if not i then
            for k = S.idx + 1, #S.queue do if S.queue[k].id == m.id then i = k; break end end
          end
          if not i then
            table.insert(S.queue, S.idx + 1, { id = m.id, title = "?", author = "" })
            i = S.idx + 1
          end
          local switchAt = S.t0 and (S.t0 + (S.pmax - S.p0) * 1000) or os.epoch("utc")
          S.idx, S.ended, S.startAt = i, false, 0
          S.queue[i].start = nil
          S.dur = tonumber(m.duration) or S.queue[i].duration
          S.skips = type(m.skips) == "table" and m.skips or {}
          S.p0, S.pmax, S.t0 = 0, 0, switchAt
          S.plan = nil
          S.vgen = S.vgen + 1
          os.queueEvent("ytp_started")
          os.queueEvent("ytp_art")
          os.queueEvent("ytp_video")
          dirty()
        end
      else
        request() -- request the next block while this one plays
        local plen = math.floor(#msg / ch)
        local bufs = {}
        local pending = {}
        for i, s in ipairs(sps) do
          local pl = planes[i] or 0
          bufs[pl] = bufs[pl] or decode(msg, pl * plen + 1, plen)
          pending[i] = s
        end
        while next(pending) do
          for i, s in pairs(pending) do
            if s.playAudio(bufs[planes[i] or 0], speakerVolume()) then pending[i] = nil end
          end
          if next(pending) then
            waitEvent()
            if S.gen ~= gen then return "abort" end
          end
        end
        if not S.t0 then
          S.t0 = os.epoch("utc"); S.buffering = false; S.started = true
          if S.syncReq then -- multiroom: how long a (re)start takes, to start that much later in the track
            local lat = clamp((S.t0 - S.syncReq) / 1000, 0, 5)
            S.syncLat = S.syncLat and (S.syncLat + lat) / 2 or lat
            S.syncReq = nil
          end
          os.queueEvent("ytp_started")
          dirty()
        end
        S.pmax = S.pmax + plen / RATE
      end
    end
  end)
  pcall(ws.close)
  if not ok then return "error", tostring(res) end
  return res, emsg
end

-- wait for the speaker buffer to drain (end of track), abortable
local function drain(gen)
  local rest = (S.pmax - S.p0) - (playedTime() or 0)
  if rest <= 0 then return true end
  local timer = os.startTimer(rest + 0.2)
  while true do
    local e, p = os.pullEvent()
    if S.gen ~= gen then return false end
    if e == "timer" and p == timer then return true end
  end
end

local function audioLoop()
  local errors = 0
  while true do
    local track = S.queue[S.idx]
    if S.playing and S.quietPause then
      S.startAt = curPos()
      S.playing = false
      setStatus("Quiet hours until " .. S.quietPause, true, 8)
      bump()
    elseif S.playing and track and #speakers > 0 then
      local gen = S.gen
      S.started = false
      local res, msg = streamTrack(track, S.startAt or 0, gen)
      S.buffering = false
      -- a track that actually played proves the server works: one broken video must not
      -- add up with others and stop the whole queue
      if S.started then errors = 0 end
      if res == "abort" then
        stopSpeakers()
      elseif res == "eof" then
        errors = 0
        if drain(gen) and S.gen == gen then
          if S.follow then S.playing, S.ended = false, true; bump() else nextTrack(true) end
        end
      elseif res == "error" and S.gen == gen then
        stopSpeakers()
        errors = errors + 1
        setStatus("Error: " .. tostring(msg), true)
        if errors >= math.max(3, #S.queue) then
          S.playing = false
          errors = 0
          bump()
        else
          local timer = os.startTimer(2)
          repeat local e, p = os.pullEvent() until (e == "timer" and p == timer) or S.gen ~= gen
          if S.gen == gen then
            if S.follow then S.playing = false; bump() else nextTrack(true) end
          end
        end
      end
      dirty()
    else
      if S.playing and track and #speakers == 0 then setStatus("No speaker attached!", true) end
      os.pullEvent("ytp_ctl")
    end
  end
end

-- ------------------------------------------------- Prefetch / autoplay ----
-- When a track starts: let the server resolve + cache the next one, and with autoplay
-- append related tracks once the last track of the queue is playing.
local function onTrackStarted()
  local track = S.queue[S.idx]
  if not track then return end
  local big = false
  for _, d in ipairs(displays) do if d.layout and d.layout.lyric then big = true end end
  if big and settings.get("ytplayer.lyrics") ~= false and not (S.lyrics and S.lyrics.id == track.id) then
    S.lyrics = { id = track.id }
    addJob(function()
      local ok, res = pcall(api, "/api/lyrics", { id = track.id, title = track.title, author = track.author, dur = track.duration or S.dur })
      if ok and type(res) == "table" and type(res.synced) == "table" and S.lyrics and S.lyrics.id == track.id then
        S.lyrics.lines = res.synced
        dirty()
      end
    end)
  end
  if S.autoplay and not S.follow and S.loop == "off" and S.idx == #S.queue and not track.relatedDone then
    track.relatedDone = true
    addJob(function()
      local ok, res = pcall(api, "/api/related", { id = track.id, limit = 10 })
      if not ok then return end
      local seen = {}
      for _, t in ipairs(S.queue) do seen[t.id] = true end
      local add = {}
      for _, t in ipairs(cleanTracks(res.results)) do
        if not seen[t.id] then t.auto = true; add[#add + 1] = t; seen[t.id] = true end
      end
      -- keep the queue bounded: drop old, already played tracks
      while #S.queue + #add > 200 and S.idx > 1 do
        table.remove(S.queue, 1)
        S.idx = S.idx - 1
      end
      if #add > 0 then
        addTracks(add, false)
        setStatus("Autoplay: " .. #add .. " related tracks added")
        local nxt = S.queue[S.idx + 1]
        if nxt then pcall(api, "/api/prefetch", { id = nxt.id, video = S.video and 1 or 0, sb = sbParam() }) end
      end
    end)
  end
  local nxt = S.queue[S.idx + 1] or (S.loop == "all" and S.queue[1]) or nil
  if nxt and nxt ~= track then
    addJob(function()
      pcall(api, "/api/prefetch", { id = nxt.id, video = S.video and 1 or 0, sb = sbParam() })
    end)
  end
end

local function prefetchLoop()
  while true do
    os.pullEvent("ytp_started")
    onTrackStarted()
  end
end

-- ----------------------------------------------------- Quiet hours / idle ---
-- Quiet hours ("22:00-07:00", server time): pause or cap the volume. Idle stop: pause after
-- N minutes with nobody near the Player Detector.
local function quietWindow()
  local q = settings.get("ytplayer.quiet") or ""
  local h1, m1, h2, m2 = q:match("^%s*(%d+):(%d+)%s*%-%s*(%d+):(%d+)%s*$")
  if not h1 then return nil end
  local a, b = tonumber(h1) * 60 + tonumber(m1), tonumber(h2) * 60 + tonumber(m2)
  if a == b then return nil end
  local t = os.date("*t")
  local now = t.hour * 60 + t.min
  local inside
  if a < b then inside = now >= a and now < b else inside = now >= a or now < b end
  return inside, string.format("%02d:%02d", tonumber(h2), tonumber(m2))
end

local function quietLoop()
  local lastSeen = os.epoch("utc")
  local fired = {}
  while true do
    -- alarms: start a playlist at a time of day (days 1 = Monday .. 7 = Sunday)
    local al = settings.get("ytplayer.alarms")
    if type(al) == "table" and #al > 0 and S.controlWs then
      local t = os.date("*t")
      local hm = string.format("%02d:%02d", t.hour, t.min)
      local wd = tostring((t.wday + 5) % 7 + 1)
      for i, a in ipairs(al) do
        local key = t.yday .. "|" .. hm .. "|" .. i
        if type(a) == "table" and a.time == hm and tostring(a.days or ""):find(wd, 1, true) and not fired[key] then
          fired[key] = true
          pcall(S.controlWs.send, textutils.serialiseJSON({ type = "playlist", id = a.playlist,
            req = { alarm = true, volume = a.volume, name = a.name or "" } }))
        end
      end
    end
    local inside, untilT = quietWindow()
    local mode = settings.get("ytplayer.quietmode") == "limit" and "limit" or "pause"
    local pause = inside and mode == "pause" and untilT or nil
    local cap = inside and mode == "limit" and clamp(tonumber(settings.get("ytplayer.quietvol")) or 0.3, 0, 1) or nil
    if pause ~= S.quietPause or cap ~= S.quietCap then
      S.quietPause, S.quietCap = pause, cap
      if pause and S.playing then os.queueEvent("ytp_ctl") end
      dirty()
    end
    local idle = tonumber(settings.get("ytplayer.idlestop")) or 0
    local det = idle > 0 and findAny("player_detector", "playerDetector")
    if det then
      local ok, list = pcall(det.getPlayersInRange, tonumber(settings.get("ytplayer.idlerange")) or 16)
      if not ok or type(list) ~= "table" or #list > 0 then lastSeen = os.epoch("utc"); S.syncIdle = nil end
      if S.playing and os.epoch("utc") - lastSeen > idle * 60000 then
        if S.follow then S.syncIdle = true end
        S.startAt = curPos()
        S.playing = false
        bump()
        setStatus("Paused: nobody nearby for " .. idle .. " min", false, 30)
      end
    else
      lastSeen = os.epoch("utc")
    end
    local timer = os.startTimer(10)
    repeat local e, p = os.pullEvent() until (e == "timer" and p == timer) or e == "ytp_quiet"
  end
end

-- ------------------------------------------------------------- Worker -------
local function workerLoop()
  while true do
    if #jobs > 0 then
      local job = table.remove(jobs, 1)
      local ok, e = pcall(job)
      if not ok then setStatus(tostring(e), true) end
      dirty()
    else
      os.pullEvent("ytp_job")
    end
  end
end

-- ---------------------------------------------------------- Displays --------
local function applyPalette(target, palette)
  for i = 0, 15 do
    local c = 2 ^ i
    if palette and palette[i + 1] then
      target.setPaletteColour(c, palette[i + 1])
    elseif FIXED[i] then
      target.setPaletteColour(c, FIXED[i])
    else
      target.setPaletteColour(c, term.nativePaletteColour(c))
    end
  end
end

-- Derive the monitor size in blocks from the current character size (CC:Tweaked formula)
local function monBlocks(mon)
  local s = mon.getTextScale()
  local w, h = mon.getSize()
  return math.floor(w * 6 * s / 64 + 0.3125 + 0.5), math.floor(h * 9 * s / 64 + 0.3125 + 0.5)
end

local function sizeAt(bw, bh, s)
  return math.max(1, math.floor((bw - 0.3125) * 64 / (6 * s) + 0.5)),
         math.max(1, math.floor((bh - 0.3125) * 64 / (9 * s) + 0.5))
end

local function chooseScale(bw, bh, role, showList)
  local fixed = tonumber(settings.get("ytplayer.scale"))
  if fixed then return clamp(math.floor(fixed * 2 + 0.5) / 2, 0.5, 5) end
  -- maximum image resolution for cover screens (incl. the fullscreen player with hidden queue)
  if role == "now" or role == "art" or (role == "full" and showList == false) then return 0.5 end
  local minW, minH = 64, 24
  if role == "list" then minW, minH = 36, 14 end
  local best = 0.5
  for _, s in ipairs({ 1, 1.5, 2 }) do
    local w, h = sizeAt(bw, bh, s)
    if w >= minW and h >= minH then best = s end
  end
  return best
end

local function parseRoles()
  local out = {}
  for name, role in (settings.get("ytplayer.roles") or ""):gmatch("([^,=%s]+)%s*=%s*(%a+)") do out[name] = role end
  return out
end

-- Layout: returns rectangles {x,y,w,h} for each component, based on size, aspect ratio and role
local function computeLayout(w, h, role, canArt, showList)
  local L = {}
  local function stack(x, y, cw, maxH, center)
    -- info (2 rows), progress, controls
    local need = 4
    if center and maxH > need then y = y + math.floor((maxH - need) / 2) end
    L.info = { x = x, y = y, w = cw, h = 2 }
    L.progress = { x = x, y = y + 2, w = cw, h = 1 }
    L.controls = { x = x, y = y + 3, w = cw, h = 1 }
    return y + 4
  end

  if role == "art" and canArt and w >= 12 and h >= 6 then
    L.art = { x = 1, y = 1, w = w, h = h - 2 }
    L.info = { x = 1, y = h - 1, w = w, h = 1 }
    L.progress = { x = 1, y = h, w = w, h = 1 }
    return L
  end
  if w < 26 or h < 7 then
    L.mini = true
    return L
  end

  L.header = { x = 1, y = 1, w = w, h = 1 }
  local top = 2
  if role == "list" then
    L.list = { x = 1, y = top, w = w, h = h - top - 1 }
    L.progress = { x = 1, y = h - 1, w = w, h = 1 }
    L.controls = { x = 1, y = h, w = w, h = 1 }
    return L
  end

  local avH = h - top + 1
  local canList = role == "full" and avH >= 14 -- too flat for a list -> behave like "now"
  L.canToggle = canList
  local wantList = canList and showList ~= false
  local wantArt = canArt and (role == "full" or role == "now")

  if wantArt and not wantList and w >= 40 and avH >= 24 then
    -- Big screens, laid out like Spotify's "now playing": cover, title + artist on the left,
    -- full-width progress bar with times below, big icon buttons with play in the middle,
    -- a row with the other options at the bottom.
    local k = (w >= 84 and avH >= 48) and 2 or 1 -- icon scale on very big screens
    local reserve = 9 + 3 * k -- gap, 2 info, gap, bar, times, gap, buttons, gap, options
    local cH = math.min(avH - reserve - 1, math.floor((w - 2) * 3 / 8))
    local cW = math.min(w - 2, math.floor(cH * 8 / 3 + 0.5))
    local bw = math.min(w - 2, math.max(cW, 40))
    local bx = math.floor((w - bw) / 2) + 1
    local y = top + math.max(0, math.floor((avH - cH - reserve) / 2))
    L.big = true
    L.art = { x = math.floor((w - cW) / 2) + 1, y = y, w = cW, h = cH }
    y = y + cH + 1
    L.info = { x = bx, y = y, w = bw, h = 2, left = true }
    L.lyric = { x = bx, y = y + 2, w = bw, h = 1 }
    L.progress = { x = bx, y = y + 3, w = bw, h = 2 }
    L.bigControls = { x = bx, y = y + 6, w = bw, h = 3 * k, k = k }
    L.options = { x = bx, y = y + 7 + 3 * k, w = bw, h = 1 }
    return L
  end
  if wantArt and not wantList then
    -- Fullscreen player (like Spotify): cover centred, below it title, progress bar and controls.
    -- Cover is 16:9 -> 8:3 in text cells (cell = 2x3 square sub-pixels).
    local reserve = 5                              -- gap + 2 info rows + progress + controls
    local margin = avH >= 20 and 2 or 0            -- breathing room top/bottom on big screens
    local cH = math.min(avH - reserve - margin, math.floor(w * 3 / 8))
    local cW = math.min(w, math.floor(cH * 8 / 3 + 0.5))
    local areaC = cH >= 4 and cW * cH or 0
    -- very flat screens: cover left, info right gives a much bigger cover
    local sH = avH
    local sW = math.min(w - 23, math.floor(w * 0.75), math.floor(sH * 8 / 3))
    sH = math.min(sH, math.floor(sW * 3 / 8 + 0.5))
    local areaS = (sW >= 12 and sH >= 4) and sW * sH or 0

    if areaC > 0 and areaC * 3 >= areaS then
      local y = top + math.floor((avH - cH - reserve) / 2)
      L.art = { x = math.floor((w - cW) / 2) + 1, y = y, w = cW, h = cH }
      local bw = math.min(w, math.max(cW, 40))     -- block below the cover, at least wide enough for all buttons
      local bx = math.floor((w - bw) / 2) + 1
      L.info = { x = bx, y = y + cH + 1, w = bw, h = 2 }
      L.progress = { x = bx, y = y + cH + 3, w = bw, h = 1 }
      L.controls = { x = bx, y = y + cH + 4, w = bw, h = 1 }
      return L
    elseif areaS > 0 then
      local y = top + math.floor((avH - sH) / 2)
      L.art = { x = 1, y = y, w = sW, h = sH }
      stack(sW + 2, y, w - sW - 1, sH, true)
      return L
    end
  elseif wantArt then
    -- With queue: cover + info on top, list below over the full width.
    -- A: cover left, info to the right (wide screens)
    local aH = math.max(4, math.floor(avH * 0.5))
    local aW = math.min(w - 23, math.floor(w * 0.5), math.floor(aH * 8 / 3))
    aH = math.min(aH, math.floor(aW * 3 / 8 + 0.5))
    local areaA = (aW >= 12 and aH >= 4) and aW * aH or 0
    -- B: cover on top, info below (tall/narrow screens)
    local bH = math.min(math.floor(avH * 0.45), math.floor(w * 3 / 8))
    local bW = math.min(w, math.floor(bH * 8 / 3 + 0.5))
    local areaB = bH >= 4 and bW * bH or 0

    if areaA > 0 and areaA >= areaB then
      L.art = { x = 1, y = top, w = aW, h = aH }
      stack(aW + 2, top, w - aW - 1, aH, true)
      if h - (top + aH) >= 4 then
        L.list = { x = 1, y = top + aH + 1, w = w, h = h - (top + aH) }
      end
      return L
    elseif areaB > 0 then
      L.art = { x = math.floor((w - bW) / 2) + 1, y = top, w = bW, h = bH }
      local y = stack(1, top + bH + 1, w, 4, false)
      if h - y >= 3 then
        L.list = { x = 1, y = y + 1, w = w, h = h - y }
      end
      return L
    end
  end

  -- without cover
  local y = stack(1, top, w, avH, not wantList)
  if wantList and h - y >= 3 then
    L.list = { x = 1, y = y + 1, w = w, h = h - y }
  end
  return L
end

-- Monitors with a hidden queue (saved across restarts)
local function hiddenSet()
  local set = {}
  for name in (settings.get("ytplayer.hidequeue") or ""):gmatch("[^,%s]+") do set[name] = true end
  return set
end

local function toggleQueue(d)
  d.showList = not d.showList
  local set = hiddenSet()
  set[d.name] = (not d.showList) or nil
  local names = {}
  for name in pairs(set) do names[#names + 1] = name end
  settings.set("ytplayer.hidequeue", table.concat(names, ","))
  settings.save()
  if d.isTerm then
    d.layout = computeLayout(d.w, d.h, d.role, d.color, d.showList)
    os.queueEvent("ytp_art")
    dirty()
  else
    needRescan = true -- monitors may switch text scale (0.5 = sharpest cover in fullscreen)
  end
end

local function rescan()
  needRescan = false
  local old = displayByName
  displays, displayByName = {}, {}
  speakers = { peripheral.find("speaker") }

  local roles = parseRoles()
  local hidden = hiddenSet()
  local mons = {}
  for _, name in ipairs(peripheral.getNames()) do
    local isMon = peripheral.hasType and peripheral.hasType(name, "monitor") or peripheral.getType(name) == "monitor"
    if isMon then
      local m = peripheral.wrap(name)
      local bw, bh = monBlocks(m)
      mons[#mons + 1] = { name = name, dev = m, bw = bw, bh = bh, area = bw * bh }
    end
  end
  table.sort(mons, function(a, b) return a.area > b.area end)
  for i, m in ipairs(mons) do
    m.role = roles[m.name] or (#mons == 1 and "full") or (i == 1 and "now") or (i == 2 and "list") or "art"
  end

  local function add(name, dev, isTerm, role, scale)
    if scale and dev.getTextScale() ~= scale then dev.setTextScale(scale) end
    local w, h = dev.getSize()
    local d = old[name]
    if not d or d.w ~= w or d.h ~= h or d.role ~= role then
      d = { scroll = { queue = 0, search = 0 } , art = nil, artKey = nil }
      d.win = window.create(dev, 1, 1, w, h, false)
      applyPalette(d.win, nil)
    end
    d.name, d.dev, d.isTerm, d.role, d.w, d.h = name, dev, isTerm, role, w, h
    d.color = dev.isColour()
    d.showList = not hidden[name]
    d.layout = computeLayout(w, h, role, d.color, d.showList)
    displays[#displays + 1] = d
    displayByName[name] = d
  end

  -- term.current(), not term.native(): on Advanced Computers the shell runs inside a
  -- multishell window; drawing around it left stale text in the shell after exit
  add("term", TERM, true, "full", nil)
  for _, m in ipairs(mons) do
    add(m.name, m.dev, false, m.role, chooseScale(m.bw, m.bh, m.role, not hidden[m.name]))
  end
  os.queueEvent("ytp_art")
  os.queueEvent("ytp_ctl")
  dirty()
end

-- Load cover images matching each display's art area
local function artLoop()
  while true do
    local work = false
    for _, d in ipairs(displays) do
      local track = S.queue[S.idx]
      local r = d.layout.art
      local key = (track and r) and (track.id .. "|" .. r.w .. "x" .. r.h) or nil
      if key ~= d.artKey then
        work = true
        d.artKey = key
        if not key then
          d.art = nil
          applyPalette(d.win, nil)
        else
          local ok, res = pcall(api, "/api/thumb", {
            id = track.id, w = r.w, h = r.h, fixed = FIXED_PARAM, bg = "f", fit = "contain",
          })
          if d.artKey == key then
            if ok and res.rows then
              for _, row in ipairs(res.rows) do
                row[1] = row[1]:gsub(".", function(c) return string.char(128 + tonumber(c, 32)) end)
              end
              d.art = res
              applyPalette(d.win, res.palette)
            else
              d.art = nil
              applyPalette(d.win, nil)
            end
          end
        end
        dirty()
        break -- display list may have changed meanwhile -> iterate again
      end
    end
    if not work then os.pullEvent("ytp_art") end
  end
end

-- ------------------------------------------------------------- Drawing ------
local function hit(d, x, y, w, h, fn)
  d.hits[#d.hits + 1] = { x, y, x + w - 1, y + h - 1, fn }
end

local function put(t, x, y, s, fg, bg)
  if #s == 0 then return end
  t.setCursorPos(x, y)
  t.blit(s, fg:rep(#s), bg:rep(#s))
end

local function fill(t, r, bg)
  local line = (" "):rep(r.w)
  for i = 0, r.h - 1 do put(t, r.x, r.y + i, line, FG, bg) end
end

local function centerX(r, len) return r.x + math.max(0, math.floor((r.w - len) / 2)) end

local function drawArt(d, r)
  local t = d.win
  local track = S.queue[S.idx]
  local v = d.videoFrame
  if S.video and v and track and d.videoKey == (track.id .. "|" .. r.w .. "x" .. r.h) then
    -- video frame: 48 bytes palette, then per row w bytes text, w fg, w bg (blit-ready)
    local byte = string.byte
    for i = 0, 15 do
      local r8, g8, b8 = byte(v, i * 3 + 1, i * 3 + 3)
      t.setPaletteColour(2 ^ i, r8 * 65536 + g8 * 256 + b8)
    end
    local w3 = r.w * 3
    for row = 0, r.h - 1 do
      local off = 48 + row * w3
      t.setCursorPos(r.x, r.y + row)
      t.blit(v:sub(off + 1, off + r.w), v:sub(off + r.w + 1, off + 2 * r.w), v:sub(off + 2 * r.w + 1, off + w3))
    end
    d.videoPalette = true
    return
  end
  if d.videoPalette then -- back from video to the cover: restore its palette
    d.videoPalette = false
    applyPalette(t, d.art and d.art.palette)
  end
  local a = d.art
  if a and a.w <= r.w and a.h <= r.h then -- old cover of another size is not drawn while the new one loads
    local ox = r.x + math.floor((r.w - a.w) / 2)
    local oy = r.y + math.floor((r.h - a.h) / 2)
    for i, row in ipairs(a.rows) do
      t.setCursorPos(ox, oy + i - 1)
      t.blit(row[1], row[2], row[3])
    end
  else
    fill(t, r, PANEL)
    local s = S.queue[S.idx] and "Loading cover..." or "\14"
    put(t, centerX(r, #s), r.y + math.floor(r.h / 2), s, DIM, PANEL)
  end
end

toggleSpatial = function()
  S.spatial = not S.spatial
  settings.set("ytplayer.spatial", S.spatial)
  settings.save()
  setStatus(S.spatial and "Spatial sound on" or "Spatial sound off (max range, flat falloff)")
  dirty()
end

local function toggleSetting(field, key, onMsg, offMsg)
  S[field] = not S[field]
  settings.set(key, S[field])
  settings.save()
  setStatus(S[field] and onMsg or offMsg)
  dirty()
end

local function toggleVideo()
  toggleSetting("video", "ytplayer.video", "Video on", "Video off")
  os.queueEvent("ytp_video")
end

local function toggleSB()
  -- applies from the next track start or seek
  toggleSetting("sponsorblock", "ytplayer.sponsorblock", "SponsorBlock on", "SponsorBlock off")
end

local function toggleAutoplay()
  toggleSetting("autoplay", "ytplayer.autoplay", "Autoplay on", "Autoplay off")
  if S.autoplay and S.started then onTrackStarted() end
end

local FPS_STEPS = { 5, 10, 15, 20 }
local function fpsSetting()
  return clamp(math.floor(tonumber(settings.get("ytplayer.fps")) or 20), 1, 20)
end
local function cycleFps()
  local cur, nxt = fpsSetting(), FPS_STEPS[1]
  for _, v in ipairs(FPS_STEPS) do if v > cur then nxt = v; break end end
  settings.set("ytplayer.fps", nxt)
  settings.save()
  setStatus("Video: " .. nxt .. " fps")
  dirty()
end

-- "18/20 fps" in the middle of the header of the screen that shows the video; tap = change.
-- withHit = false on the per-frame fast path (the tap area exists from the last full render)
local function fpsLabel(d, r, used)
  if not (S.vfps and S.vdisp == d) then return nil end
  local s = string.format(" %d/%d fps ", math.floor(S.vfps + 0.5), fpsSetting())
  local x = r.x + math.floor((r.w - #s) / 2)
  if x <= r.x + 13 or x + #s >= r.x + r.w - used then return nil end -- no room
  return s, x
end
local function drawFps(d, r, used, withHit)
  local s, x = fpsLabel(d, r, used)
  if not s then return end
  put(d.win, x, r.y, s, FG, PANEL)
  if withHit then hit(d, x, r.y, #s, 1, cycleFps) end
end

local function drawHeader(d, r)
  local t = d.win
  put(t, r.x, r.y, (" "):rep(r.w), FG, PANEL)
  put(t, r.x, r.y, " \14 YT-Player", ACC, PANEL)
  local right = string.format(" Vol %d%%%s ", math.floor(S.volume * 100 + 0.5), S.spatial and "" or " 2D")
  if #speakers == 0 then right = " No speaker!" .. right end
  put(t, r.x + r.w - #right, r.y, right, #speakers == 0 and ACC or DIM, PANEL)
  hit(d, r.x + r.w - #right, r.y, #right, 1, toggleSpatial) -- tap the volume: spatial on/off
  local used = #right
  if d.layout.canToggle then
    -- show/hide the queue (hidden = fullscreen player)
    local lbl = d.showList and " Queue \31 " or " Queue \30 "
    local bx = r.x + r.w - used - #lbl - 1
    put(t, bx, r.y, lbl, FG, d.showList and ACC or BG)
    hit(d, bx, r.y, #lbl, 1, function() toggleQueue(d) end)
    used = used + #lbl + 1
  end
  d.headerUsed = used
  if not S.status then drawFps(d, r, used, true) end
  if S.status then
    local room = r.w - 14 - used - 2
    if room > 4 then
      local s = trunc(S.status, room)
      put(t, r.x + 14 + math.floor((room - #s) / 2), r.y, s, S.err and ACC or FG, PANEL)
    end
  end
end

local function drawInfo(d, r)
  local t = d.win
  local track = S.queue[S.idx]
  local title = track and track.title or "Queue is empty"
  local sub = track and track.author or (d.isTerm and "Type to search, Enter to start" or "Tap Search")
  if r.h == 1 then
    local s = trunc(title .. (track and (" - " .. sub) or ""), r.w)
    put(t, centerX(r, #s), r.y, s, FG, BG)
    return
  end
  title, sub = trunc(title, r.w), trunc(sub, r.w)
  put(t, r.left and r.x or centerX(r, #title), r.y, title, FG, BG)
  put(t, r.left and r.x or centerX(r, #sub), r.y + 1, sub, DIM, BG)
end

-- current line of the synced lyrics (S.lyrics, loaded when a track starts)
local function currentLyric()
  local track, ly = S.queue[S.idx], S.lyrics
  if not track or not ly or ly.id ~= track.id or not ly.lines then return nil, 0 end
  local pos, idx = curPos() + 0.3, 0
  for i, l in ipairs(ly.lines) do
    if l[1] <= pos then idx = i else break end
  end
  local l = ly.lines[idx]
  return l and l[2] or nil, idx
end

local function drawLyric(d, r)
  local text, idx = currentLyric()
  d.lyricIdx = idx
  if not text or text == "" then return end
  text = trunc("\14 " .. text, r.w)
  put(d.win, r.x, r.y, text, ACC, BG)
end

local function drawProgress(d, r, noHit)
  local t = d.win
  local pos, dur = curPos(), S.dur
  if r.h >= 2 then
    -- big layout: bar over the full width, times below it at both ends
    local bw = r.w
    local filled = (dur and dur > 0) and math.floor(bw * clamp(pos / dur, 0, 1) + 0.5) or 0
    t.setCursorPos(r.x, r.y)
    t.blit(("\140"):rep(bw), ACC:rep(filled) .. PANEL:rep(bw - filled), BG:rep(bw))
    local left, right = fmtTime(pos), fmtTime(dur)
    put(t, r.x, r.y + 1, left, DIM, BG)
    put(t, r.x + r.w - #right, r.y + 1, right, DIM, BG)
    if S.buffering and S.playing then
      local s = trunc("Buffering...", bw - #left - #right - 2)
      put(t, centerX(r, #s), r.y + 1, s, FG, BG)
    end
    if dur and dur > 0 and not noHit then
      hit(d, r.x, r.y, bw, 2, function(x) seek((x - r.x) / math.max(1, bw - 1) * dur) end)
    end
    return
  end
  local left, right = fmtTime(pos), fmtTime(dur)
  local bx, bw = r.x + #left + 1, r.w - #left - #right - 2
  if bw < 6 then left, right, bx, bw = "", "", r.x, r.w end
  put(t, r.x, r.y, left, DIM, BG)
  put(t, r.x + r.w - #right, r.y, right, DIM, BG)
  local filled = (dur and dur > 0) and math.floor(bw * clamp(pos / dur, 0, 1) + 0.5) or 0
  local bar = ("\140"):rep(bw)
  t.setCursorPos(bx, r.y)
  t.blit(bar, ACC:rep(filled) .. PANEL:rep(bw - filled), BG:rep(bw))
  if S.buffering and S.playing then
    local s = trunc(" Buffering... ", bw)
    put(t, bx + math.floor((bw - #s) / 2), r.y, s, FG, BG)
  end
  if dur and dur > 0 and not noHit then
    hit(d, bx, r.y, bw, 1, function(x) seek((x - bx) / math.max(1, bw - 1) * dur) end)
  end
end

local function controlButtons()
  local loopLbl = ({ off = "Rpt", all = "Rpt*", one = "Rpt1" })[S.loop]
  return {
    { "|\17", prevTrack, 1 },
    { S.playing and "\149\149" or "\16", togglePlay, 0, S.playing },
    { "\16|", function() nextTrack(false) end, 1 },
    { "-", function() setVolume(S.volume - 0.1) end, 2 },
    { "+", function() setVolume(S.volume + 0.1) end, 2 },
    { loopLbl, function()
        S.loop = ({ off = "all", all = "one", one = "off" })[S.loop]
        dirty()
      end, 2, S.loop ~= "off" },
    { "Shuf", function() S.shuffle = not S.shuffle; dirty() end, 2, S.shuffle },
    { "Auto", toggleAutoplay, 4, S.autoplay },
    { "3D", toggleSpatial, 4, S.spatial },
    { "Vid", toggleVideo, 3, S.video },
    { "...", function(_, _, d) d.menu = true; dirty() end, 0 },
  }
end

local function drawControls(d, r)
  local t = d.win
  local btns = controlButtons()
  local function width(list)
    local n = 0
    for _, b in ipairs(list) do n = n + #b[1] + 3 end
    return n - 1
  end
  local maxPrio = 4
  local shown
  repeat
    shown = {}
    for _, b in ipairs(btns) do if b[3] <= maxPrio then shown[#shown + 1] = b end end
    maxPrio = maxPrio - 1
  until width(shown) <= r.w or maxPrio < 0
  local x = centerX(r, width(shown))
  for _, b in ipairs(shown) do
    local lbl = " " .. b[1] .. " "
    put(t, x, r.y, lbl, FG, b[4] and ACC or PANEL)
    local fn = b[2]
    hit(d, x, r.y, #lbl, 1, function() fn(d) end)
    x = x + #lbl + 1
  end
end

-- Pixel icons for big screens: 2x3 pixels per character (teletext chars 128..159).
local ICONS = {
  play = { "...######...", ".##########.", "####..######", "####...#####", "####....####",
           "####...#####", "####..######", ".##########.", "...######..." },
  pause = { "...######...", ".##########.", "###..##..###", "###..##..###", "###..##..###",
            "###..##..###", "###..##..###", ".##########.", "...######..." },
  prev = { "........", "##....##", "##...###", "##..####", "##.#####", "##..####", "##...###", "##....##", "........" },
  shuffle = { "........", "##...###", "..#...##", "...#.#.#", "....#...", "...#.#.#", "..#...##", "##...###", "........" },
  rep = { "........", "....#...", ".######.", "#...#..#", "#......#", "#..#...#", ".######.", "...#....", "........" },
}
ICONS.next = {}
for i, row in ipairs(ICONS.prev) do ICONS.next[i] = row:reverse() end

local scaled = {}
local function scaleIcon(rows, k)
  if k == 1 then return rows end
  local key = rows[1] .. rows[3] .. rows[5] .. rows[7] .. k
  if not scaled[key] then
    local out = {}
    for _, r in ipairs(rows) do
      local wide = r:gsub(".", function(c) return c:rep(k) end)
      for _ = 1, k do out[#out + 1] = wide end
    end
    scaled[key] = out
  end
  return scaled[key]
end

local function drawIcon(t, x, y, rows, fg, bg)
  local w = #rows[1]
  for cy = 0, math.ceil(#rows / 3) - 1 do
    local ch, fgs, bgs = {}, {}, {}
    for cx = 0, math.ceil(w / 2) - 1 do
      local function px(dx, dy)
        local row = rows[cy * 3 + dy + 1]
        return row ~= nil and row:sub(cx * 2 + dx + 1, cx * 2 + dx + 1) == "#"
      end
      -- the bottom-right pixel has no bit: if it is set, draw the inverse with swapped colours
      local br = px(1, 2)
      local bits = { px(0, 0), px(1, 0), px(0, 1), px(1, 1), px(0, 2) }
      local v = 0
      for i = 1, 5 do if bits[i] ~= br then v = v + 2 ^ (i - 1) end end
      ch[#ch + 1] = string.char(128 + v)
      fgs[#fgs + 1] = br and bg or fg
      bgs[#bgs + 1] = br and fg or bg
    end
    t.setCursorPos(x, y + cy)
    t.blit(table.concat(ch), table.concat(fgs), table.concat(bgs))
  end
end

local function cycleLoop()
  S.loop = ({ off = "all", all = "one", one = "off" })[S.loop]
  dirty()
end

local function drawBigControls(d, r)
  local t = d.win
  local items = {
    { ICONS.shuffle, 4, function() S.shuffle = not S.shuffle; dirty() end, S.shuffle and ACC or DIM },
    { ICONS.prev, 4, prevTrack, FG },
    { S.playing and ICONS.pause or ICONS.play, 6, togglePlay, FG },
    { ICONS.next, 4, function() nextTrack(false) end, FG },
    { ICONS.rep, 4, cycleLoop, S.loop ~= "off" and ACC or DIM },
  }
  local k = r.k or 1
  local gap = k == 2 and 8 or r.w >= 50 and 5 or 3
  local total = -gap
  for _, it in ipairs(items) do total = total + it[2] * k + gap end
  local x = centerX(r, total)
  for i, it in ipairs(items) do
    local iw = it[2] * k
    drawIcon(t, x, r.y, scaleIcon(it[1], k), it[4], BG)
    if i == 5 and S.loop == "one" then put(t, x + 2 * k, r.y + k, "1", ACC, BG) end
    local fn = it[3]
    hit(d, x - 1, r.y, iw + 2, 3 * k, function() fn(d) end)
    x = x + iw + gap
  end
end

-- bottom row of the big layout: options left, volume slider right
local function drawOptions(d, r)
  local t = d.win
  local opts = {
    { "Vid", toggleVideo, S.video },
    { "Auto", toggleAutoplay, S.autoplay },
    { "3D", toggleSpatial, S.spatial },
    { "SB", toggleSB, S.sponsorblock },
    { "...", function() d.menu = true; dirty() end, false },
  }
  local x = r.x
  for _, o in ipairs(opts) do
    local lbl = " " .. o[1] .. " "
    if x + #lbl - 1 > r.x + r.w - 1 then break end
    put(t, x, r.y, lbl, FG, o[3] and ACC or PANEL)
    local fn = o[2]
    hit(d, x, r.y, #lbl, 1, function() fn(d) end)
    x = x + #lbl + 1
  end
  -- volume: "- ======---- + 100%"
  local pct = string.format("%3d%%", math.floor(S.volume * 100 + 0.5))
  local room = r.x + r.w - x - 1
  local sw = clamp(room - #pct - 6, 0, 16)
  if sw >= 4 then
    local sx = r.x + r.w - #pct - sw - 4
    put(t, sx - 2, r.y, "-", FG, PANEL)
    hit(d, sx - 2, r.y, 1, 1, function() setVolume(S.volume - 0.1) end)
    local filled = math.floor(sw * clamp(S.volume / 3, 0, 1) + 0.5)
    t.setCursorPos(sx, r.y)
    t.blit(("\140"):rep(sw), FG:rep(filled) .. PANEL:rep(sw - filled), BG:rep(sw))
    hit(d, sx, r.y, sw, 1, function(px) setVolume((px - sx + 1) / sw * 3) end)
    put(t, sx + sw + 1, r.y, "+", FG, PANEL)
    hit(d, sx + sw + 1, r.y, 1, 1, function() setVolume(S.volume + 0.1) end)
    put(t, r.x + r.w - #pct, r.y, pct, DIM, BG)
  end
end

local function openOSK(d)
  if d.isTerm then return end
  d.osk = { text = S.query }
  dirty()
end

local function drawList(d, r)
  local t = d.win
  local y = r.y
  -- Tabs
  put(t, r.x, y, (" "):rep(r.w), FG, BG)
  local tabs = { { "queue", " Queue (" .. #S.queue .. ") " }, { "search", " Search " } }
  local x = r.x
  for _, tb in ipairs(tabs) do
    put(t, x, y, tb[2], S.tab == tb[1] and FG or DIM, S.tab == tb[1] and ACC or PANEL)
    local id = tb[1]
    hit(d, x, y, #tb[2], 1, function() S.tab = id; dirty() end)
    x = x + #tb[2] + 1
  end
  if S.tab == "queue" and #S.queue > 0 and r.x + r.w - x >= 8 then
    local lbl = " Clear "
    put(t, r.x + r.w - #lbl, y, lbl, FG, PANEL)
    hit(d, r.x + r.w - #lbl, y, #lbl, 1, clearQueue)
  end
  y = y + 1

  if S.tab == "search" then
    local hint = d.isTerm and " [Enter]" or " [OK]"
    local box = "> " .. S.query .. (d.isTerm and "_" or "")
    if #box > r.w - #hint then box = ".." .. box:sub(-(r.w - #hint - 2)) end
    put(t, r.x, y, box .. (" "):rep(r.w - #box - #hint), FG, PANEL)
    put(t, r.x + r.w - #hint, y, hint, DIM, PANEL)
    hit(d, r.x, y, r.w - #hint, 1, function() openOSK(d) end)
    hit(d, r.x + r.w - #hint, y, #hint, 1, function() doSearch(S.query) end)
    y = y + 1
  end

  local items = S.tab == "queue" and S.queue or S.results
  local rows = r.y + r.h - y
  if rows <= 0 then return end
  local maxScroll = math.max(0, #items - rows)
  d.scroll[S.tab] = clamp(d.scroll[S.tab] or 0, 0, maxScroll)
  if S.tab == "queue" and d.lastIdx ~= S.idx then
    -- keep the current track visible
    d.lastIdx = S.idx
    if S.idx > 0 and (S.idx <= d.scroll.queue or S.idx > d.scroll.queue + rows) then
      d.scroll.queue = clamp(S.idx - 2, 0, maxScroll)
    end
  end
  local scroll = d.scroll[S.tab]
  local bar = #items > rows
  local lw = r.w - (bar and 1 or 0)

  if #items == 0 then
    local msg = S.tab == "queue" and "Empty - add tracks via Search" or "No results"
    msg = trunc(msg, r.w)
    put(t, centerX(r, #msg), y + math.floor(rows / 2), msg, DIM, BG)
  end

  for i = 1, rows do
    local idx = i + scroll
    local it = items[idx]
    local ry = y + i - 1
    if it then
      local current = S.tab == "queue" and idx == S.idx
      local mark = current and (S.playing and "\16 " or "\149 ") or (S.tab == "search" and "\16 " or "  ")
      local action = S.tab == "queue" and " x" or " +"
      local dur = it.duration and (" " .. fmtTime(it.duration)) or ""
      local room = lw - #mark - #dur - #action
      local title = trunc(it.title .. ((room > 30 and it.author ~= "") and ("  " .. it.author) or ""), room)
      local line = mark .. title .. (" "):rep(room - #title) .. dur
      local bg = BG
      put(t, r.x, ry, line, current and ACC or FG, bg)
      if S.tab == "search" then put(t, r.x, ry, mark, ACC, bg) end
      put(t, r.x + lw - #action, ry, action, S.tab == "queue" and DIM or ACC, bg)
      if S.tab == "queue" then
        hit(d, r.x, ry, lw - #action, 1, function() playIndex(idx) end)
        hit(d, r.x + lw - #action, ry, #action, 1, function() removeAt(idx) end)
      else
        hit(d, r.x, ry, 2, 1, function() playNow(it); S.tab = "queue"; setStatus("Playing: " .. trunc(it.title, 30)) end)
        hit(d, r.x + 2, ry, lw - 2, 1, function() addTracks({ it }); setStatus("+ " .. trunc(it.title, 30)) end)
      end
    end
  end

  if bar then
    local bx = r.x + r.w - 1
    local thumbH = math.max(1, math.floor(rows * rows / #items))
    local thumbY = y + math.floor((rows - thumbH) * scroll / math.max(1, maxScroll))
    for i = 0, rows - 1 do put(t, bx, y + i, "\127", PANEL, BG) end
    for i = 0, thumbH - 1 do put(t, bx, thumbY + i, " ", FG, DIM) end
    put(t, bx, y, "\30", FG, PANEL)
    put(t, bx, y + rows - 1, "\31", FG, PANEL)
    local tab = S.tab
    hit(d, bx, y, 1, math.ceil(rows / 2), function() d.scroll[tab] = math.max(0, scroll - (rows - 1)); dirty() end)
    hit(d, bx, y + math.ceil(rows / 2), 1, rows - math.ceil(rows / 2),
      function() d.scroll[tab] = math.min(maxScroll, scroll + (rows - 1)); dirty() end)
  end
  d.listRect = { x = r.x, y = y, w = r.w, h = rows }
end

local function drawMini(d)
  local t, w, h = d.win, d.w, d.h
  local y = math.max(1, math.floor((h - 3) / 2) + 1)
  if h >= 3 then
    drawInfo(d, { x = 1, y = y, w = w, h = 1 })
    drawProgress(d, { x = 1, y = y + 1, w = w, h = 1 })
    y = y + 2
  end
  -- core controls only
  local btns = { { "|\17", prevTrack }, { S.playing and "\149\149" or "\16", togglePlay }, { "\16|", function() nextTrack(false) end } }
  local total = 0
  for _, b in ipairs(btns) do total = total + #b[1] + 2 end
  local x = math.max(1, math.floor((w - total) / 2) + 1)
  for _, b in ipairs(btns) do
    local lbl = (total <= w) and (" " .. b[1] .. " ") or b[1]
    put(t, x, y, lbl, FG, PANEL)
    hit(d, x, y, #lbl, 1, b[2])
    x = x + #lbl + ((total + 2 <= w) and 1 or 0)
  end
end

-- On-screen keyboard for monitors (search without a keyboard)
local OSK_ROWS = { "1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm.:/" }
-- second layer (key "\228\233"): umlauts, accents and punctuation, CC charset (ISO-8859-1)
local OSK_ALT = {
  "\228\246\252\223\196\214\220\233\232\234", -- ä ö ü ß Ä Ö Ü é è ê
  "\224\225\226\231\241\243\242\244\250\249", -- à á â ç ñ ó ò ô ú ù
  "\237\236\238\239\235\229\230\248\191\161", -- í ì î ï ë å æ ø ¿ ¡
  "!?&'\"()+,#",
}

local function drawOSK(d)
  local t, w, h = d.win, d.w, d.h
  fill(t, { x = 1, y = 1, w = w, h = h }, BG)
  local box = "> " .. d.osk.text .. "_"
  if #box > w then box = ".." .. box:sub(-(w - 2)) end
  put(t, 1, 1, box .. (" "):rep(w - #box), FG, PANEL)
  local kw = math.max(1, math.floor(w / 10))
  local kh = math.max(1, math.floor((h - 2) / 5))
  local ox = math.floor((w - kw * 10) / 2) + 1
  local oy = 3
  for ri, row in ipairs(d.osk.alt and OSK_ALT or OSK_ROWS) do
    for ci = 1, #row do
      local ch = row:sub(ci, ci)
      local kx, ky = ox + (ci - 1) * kw, oy + (ri - 1) * kh
      local cell = (" "):rep(kw)
      for j = 0, kh - 1 do put(t, kx, ky + j, cell, FG, ((ri + ci) % 2 == 0) and PANEL or "f") end
      put(t, kx + math.floor((kw - 1) / 2), ky + math.floor((kh - 1) / 2), ch, FG, ((ri + ci) % 2 == 0) and PANEL or "f")
      hit(d, kx, ky, kw, kh, function() d.osk.text = d.osk.text .. ch; dirty() end)
    end
  end
  local specials = {
    { "Space", 2, function() d.osk.text = d.osk.text .. " "; dirty() end, PANEL },
    { d.osk.alt and "abc" or "\228\233", 1, function() d.osk.alt = not d.osk.alt; dirty() end, d.osk.alt and ACC or PANEL },
    { "<-", 2, function() d.osk.text = d.osk.text:sub(1, -2); dirty() end, PANEL },
    { "OK", 3, function() S.query = d.osk.text; d.osk = nil; doSearch(S.query) end, ACC },
    { "X", 2, function() d.osk = nil; dirty() end, PANEL },
  }
  local ky = oy + 4 * kh
  local kx = ox
  for _, sp in ipairs(specials) do
    local sw = sp[2] * kw - (kw > 1 and 1 or 0)
    for j = 0, kh - 1 do put(t, kx, ky + j, (" "):rep(sw), FG, sp[4]) end
    local lbl = trunc(sp[1], sw)
    put(t, kx + math.floor((sw - #lbl) / 2), ky + math.floor((kh - 1) / 2), lbl, FG, sp[4])
    hit(d, kx, ky, sw, kh, sp[3])
    kx = kx + sp[2] * kw
  end
end

-- Options overlay ("..." button): every setting, also on screens too small for all buttons
-- a list of {label, value, fn} rows with a header; pages when it does not fit
local function drawRows(d, title, items, onClose)
  local t, w, h = d.win, d.w, d.h
  fill(t, { x = 1, y = 1, w = w, h = h }, BG)
  put(t, 1, 1, (" "):rep(w), FG, PANEL)
  put(t, 2, 1, trunc(title, w - 12), ACC, PANEL)
  put(t, w - 2, 1, " x ", FG, ACC)
  hit(d, w - 2, 1, 3, 1, function() onClose(); dirty() end)
  local avail = h - 2
  local rowH = clamp(math.floor(avail / math.max(1, #items)), 1, 3)
  local per = math.max(1, math.floor(avail / rowH))
  local pages = math.max(1, math.ceil(#items / per))
  d.menuPage = clamp(d.menuPage or 1, 1, pages)
  if pages > 1 then
    local pg = "<" .. d.menuPage .. "/" .. pages .. ">"
    local px = w - 4 - #pg
    put(t, px, 1, pg, FG, PANEL)
    hit(d, px, 1, 2, 1, function() d.menuPage = d.menuPage > 1 and d.menuPage - 1 or pages; dirty() end)
    hit(d, px + #pg - 2, 1, 2, 1, function() d.menuPage = d.menuPage < pages and d.menuPage + 1 or 1; dirty() end)
  end
  local y = 3
  for i = (d.menuPage - 1) * per + 1, math.min(#items, d.menuPage * per) do
    local it = items[i]
    local bg = (i % 2 == 0) and PANEL or "f"
    if it[1] == "Close" or it[1] == "Back" then bg = ACC end
    for j = 0, rowH - 1 do put(t, 1, y + j, (" "):rep(w), FG, bg) end
    local my = y + math.floor((rowH - 1) / 2)
    put(t, 2, my, trunc(it[1], w - 2), FG, bg)
    if it[2] ~= "" then
      local v = trunc(it[2], math.max(0, w - #it[1] - 4))
      put(t, w - #v, my, v, (it[2] == "on" and ACC ~= bg) and ACC or FG, bg)
    end
    local fn = it[3]
    hit(d, 1, y, w, rowH, function(x) fn(x); dirty() end)
    y = y + rowH
  end
end

local function drawPlaylistMenu(d)
  local items = {}
  if not S.playlists then
    items[1] = { S.webOnline and "Loading..." or "Web dashboard not connected", "", function() end }
  elseif #S.playlists == 0 then
    items[1] = { "No playlists yet: make them in the dashboard", "", function() end }
  end
  for _, p in ipairs(S.playlists or {}) do
    items[#items + 1] = { toCC(tostring(p.name)), tostring(p.count or ""), function()
      if S.controlWs then pcall(S.controlWs.send, textutils.serialiseJSON({ type = "playlist", id = p.id })) end
      setStatus("Loading " .. toCC(tostring(p.name)) .. "...")
      d.menu, d.menuPage = nil, nil
    end }
  end
  items[#items + 1] = { "Back", "", function() d.menu, d.menuPage = true, nil end }
  drawRows(d, "Playlists (tap to play)", items, function() d.menu, d.menuPage = nil, nil end)
end

local function drawMenu(d)
  if d.menu == "playlists" then return drawPlaylistMenu(d) end
  local w = d.w
  local onoff = function(v) return v and "on" or "off" end
  local roles = parseSpeakerRoles()
  local stereo = "mono"
  for _, sp in ipairs(speakers) do
    if (roles[peripheral.getName(sp)] or "both") ~= "both" then stereo = "stereo" end
  end
  local items = {
    { "Volume  [-]  [+]", math.floor(S.volume * 100 + 0.5) .. "%", function(x)
        setVolume(S.volume + (x <= math.floor(w / 2) and -0.1 or 0.1))
      end },
    { "Repeat", S.loop, function() S.loop = ({ off = "all", all = "one", one = "off" })[S.loop] end },
    { "Shuffle", onoff(S.shuffle), function() S.shuffle = not S.shuffle end },
    { "Video", onoff(S.video), toggleVideo },
    { "Video frame rate", fpsSetting() .. " fps", cycleFps },
    { "Spatial sound (3D)", onoff(S.spatial), toggleSpatial },
    { "SponsorBlock", onoff(S.sponsorblock), toggleSB },
    { "Playlists", "", function()
        S.playlists = nil
        if S.controlWs then pcall(S.controlWs.send, textutils.serialiseJSON({ type = "playlists" })) end
        d.menu, d.menuPage = "playlists", nil
      end },
    { "Autoplay", onoff(S.autoplay), toggleAutoplay },
    { "Multiroom", S.follow and ("with " .. S.follow.label .. (S.follow.online and "" or " (offline)")) or "off", function()
        if S.follow and S.controlWs then
          pcall(S.controlWs.send, textutils.serialiseJSON({ type = "unfollow" }))
        elseif not S.follow then
          setStatus("Link computers in the web dashboard (Playback card)", false, 8)
        end
      end },
    { "Crossfade", crossfadeSecs() > 0 and (crossfadeSecs() .. " s") or "off", function()
        local steps = { 0, 2, 4, 6, 8, 12 }
        local cur, nxt = crossfadeSecs(), 0
        for _, v in ipairs(steps) do if v > cur then nxt = v; break end end
        settings.set("ytplayer.crossfade", nxt)
        settings.save()
        setStatus(nxt > 0 and ("Crossfade " .. nxt .. " s (from the next track on)") or "Crossfade off")
      end },
    { "Speakers", #speakers .. ", " .. stereo, function() setStatus("Stereo: run 'ytplayer setup' on the computer") end },
    { "Web dashboard", S.webOnline and SERVER:gsub("^%a+://", "") or "offline", function()
        setStatus("Open " .. SERVER .. " in a browser, sign in with your Minecraft name", false, 10)
      end },
    { "Rights", aclOpen() and "open" or ((aclOwner() or "-") .. " +" .. #aclRules()), function()
        setStatus(rightsText() .. ". Manage: web dashboard or 'ytplayer allow <name>'", false, 12)
      end },
    { "Lock (rights holders nearby)", aclOpen() and "-" or onoff(settings.get("ytplayer.lock") ~= false), function()
        if aclOpen() then return setStatus("Set an owner first: ytplayer owner <name>", false, 8) end
        settings.set("ytplayer.lock", settings.get("ytplayer.lock") == false)
        settings.save()
        lockState.t = nil
      end },
    { "Web: sign out all", "", function()
        if S.controlWs and pcall(S.controlWs.send, textutils.serialiseJSON({ type = "revoke_all" })) then
          setStatus("All web sessions signed out")
        else
          setStatus("Web dashboard not connected", true)
        end
      end },
    { "Lyrics (big screens)", onoff(settings.get("ytplayer.lyrics") ~= false), function()
        settings.set("ytplayer.lyrics", settings.get("ytplayer.lyrics") == false)
        settings.save()
      end },
    { "Version", VERSION, function() end },
    { "Close", "", function() d.menu, d.menuPage = nil, nil; dirty() end },
  }
  drawRows(d, "Options", items, function() d.menu, d.menuPage = nil, nil end)
end

local function renderDisplay(d)
  local t = d.win
  d.hits = {}
  t.setBackgroundColour(colours.black)
  t.clear()
  local L = d.layout
  if d.menu then
    drawMenu(d)
  elseif d.osk then
    drawOSK(d)
  elseif L.mini then
    drawMini(d)
  else
    if L.header then drawHeader(d, L.header) end
    if L.art then drawArt(d, L.art) end
    if L.info then drawInfo(d, L.info) end
    if L.lyric then drawLyric(d, L.lyric) end
    if L.progress then drawProgress(d, L.progress) end
    if L.controls then drawControls(d, L.controls) end
    if L.bigControls then drawBigControls(d, L.bigControls) end
    if L.options then drawOptions(d, L.options) end
    if L.list then drawList(d, L.list) end
  end
  t.setVisible(true)
  t.setVisible(false)
end

-- Copies rows of the (invisible) window buffer to the screen. Much cheaper than
-- setVisible(true), which redraws every row of the window.
local function flushRows(d, y1, y2)
  local win, dev = d.win, d.dev
  for y = math.max(1, y1), math.min(d.h, y2) do
    dev.setCursorPos(1, y)
    dev.blit(win.getLine(y))
  end
end

-- per video frame: only the picture rows (+ its palette and the fps label) go to the screen
local function renderVideoFrame(d)
  local L = d.layout
  if d.osk or d.menu or L.mini or not L.art or needRedraw then return renderDisplay(d) end
  local win, dev, r = d.win, d.dev, L.art
  drawArt(d, r)
  for i = 0, 15 do
    local c = 2 ^ i
    dev.setPaletteColour(c, win.getPaletteColour(c))
  end
  flushRows(d, r.y, r.y + r.h - 1)
  if L.header and not S.status then
    drawFps(d, L.header, d.headerUsed or 0, false)
    flushRows(d, L.header.y, L.header.y)
  end
end

-- every 0.5 s while playing: only the progress row changes
local function tickDisplay(d)
  local L = d.layout
  if d.osk or d.menu then return end
  if L.mini then return renderDisplay(d) end
  local r = L.progress
  if r then
    for y = r.y, r.y + r.h - 1 do put(d.win, r.x, y, (" "):rep(r.w), FG, BG) end
    drawProgress(d, r, true)
    flushRows(d, r.y, r.y + r.h - 1)
  end
  local ly = L.lyric
  if ly and select(2, currentLyric()) ~= d.lyricIdx then
    put(d.win, ly.x, ly.y, (" "):rep(ly.w), FG, BG)
    drawLyric(d, ly)
    flushRows(d, ly.y, ly.y)
  end
end

local function renderTick()
  for _, d in ipairs(displays) do
    local ok, e = pcall(tickDisplay, d)
    if not ok then needRedraw = true; S.status = "UI: " .. tostring(e) end
  end
end

local function render()
  needRedraw = false
  for _, d in ipairs(displays) do
    local ok, e = pcall(renderDisplay, d)
    if not ok then needRescan = true; S.status = "UI: " .. tostring(e) end
  end
end

-- ------------------------------------------------------------------ Video --
-- The video runs on the colour screen with the largest cover area only (one stream).
local function videoTarget()
  local best, area = nil, 0
  for _, d in ipairs(displays) do
    local r = d.layout.art
    if d.color and r and r.w * r.h > area and 48 + r.w * r.h * 3 <= 128 * 1024 - 256 then
      best, area = d, r.w * r.h
    end
  end
  return best
end

-- Returns "eof", "abort" or "error"
local function streamVideo(track, d, gen)
  local r = d.layout.art
  local key = track.id .. "|" .. r.w .. "x" .. r.h
  local fps = fpsSetting()
  local offset = tonumber(settings.get("ytplayer.videooffset")) or 0
  local start = curPos() + (S.t0 and 0.5 or 0) -- connecting takes a moment while audio runs
  local url = WS_SERVER .. "/api/video" .. query({
    id = track.id, start = string.format("%.2f", start), w = r.w, h = r.h, fps = fps,
    fixed = FIXED_PARAM, bg = "f",
  })
  local ws, werr = http.websocket(url)
  if not ws then return "error", werr end
  local function valid()
    return S.vgen == gen and S.video and fps == fpsSetting() and displayByName[d.name] == d and d.layout.art
      and d.layout.art.w == r.w and d.layout.art.h == r.h
  end

  local ok, res, emsg = pcall(function()
    local first = ws.receive(30)
    if not valid() then return "abort" end
    local meta = first and textutils.unserialiseJSON(first)
    if type(meta) ~= "table" then return "error", "no response from server" end
    if meta.type == "static" then return "static" end -- one still picture: show the cover
    if meta.type ~= "meta" then return "error", meta.msg end
    local vskips = type(meta.skips) == "table" and meta.skips or {}
    local frames, nextK, eof = {}, 0, false
    local shown, measureT = 0, os.epoch("utc")
    S.vdisp = d
    for _ = 1, math.min(fps * 2, 20) do ws.send("n") end -- buffer ~2 s ahead
    local timer = os.startTimer(0)
    while true do
      local ev = { os.pullEvent() }
      if not valid() then return "abort" end
      if ev[1] == "websocket_message" and ev[2] == url then
        if ev[4] then
          frames[#frames + 1] = { k = nextK, data = ev[3] }
          nextK = nextK + 1
        else
          local m = textutils.unserialiseJSON(ev[3]) or {}
          if m.type == "eof" then eof = true elseif m.type == "error" then return "error", m.msg
          elseif m.type == "static" then return "static" end
        end
      elseif ev[1] == "websocket_closed" and ev[2] == url then
        eof = true
      elseif ev[1] == "timer" and ev[2] == timer then
        timer = os.startTimer(1 / fps)
        -- frame k belongs to start + k / fps; show the newest one that is due, drop late ones
        -- frame k = k / fps seconds of video after `start`, SponsorBlock segments cut out
        local pos = curPos() - offset
        local due = pos < start and -1 or math.floor(unmapSkips(start, pos, vskips) * fps)
        local show
        while frames[1] and frames[1].k <= due do
          show = table.remove(frames, 1)
          if not eof then ws.send("n") end
        end
        if show then
          d.videoFrame, d.videoKey = show.data, key
          shown = shown + 1
          renderVideoFrame(d)
        end
        local now = os.epoch("utc")
        if now - measureT >= 1000 then
          S.vfps = S.playing and shown * 1000 / (now - measureT) or nil
          shown, measureT = 0, now
        end
        if eof and #frames == 0 then return "eof" end
      end
    end
  end)
  pcall(ws.close)
  S.vfps = nil
  if not ok then return "error", tostring(res) end
  return res, emsg
end

local function videoLoop()
  while true do
    local track = S.queue[S.idx]
    local d = videoTarget()
    if S.video and S.playing and track and d and not track.noVideo and #speakers > 0 then
      local res, msg = streamVideo(track, d, S.vgen)
      if res == "static" then
        -- the video is one still picture (common for music): the cover shows it better
        track.noVideo = true
        os.queueEvent("ytp_art")
        dirty()
      elseif res == "error" then
        track.noVideo = true -- keep the cover for this track, other tracks still try
        if not S.status then setStatus("No video: " .. tostring(msg or "unavailable")) end
      end
      if res ~= "abort" then
        repeat local e = os.pullEvent() until e == "ytp_ctl" or e == "ytp_art" or e == "ytp_video"
      end
    else
      repeat local e = os.pullEvent() until e == "ytp_ctl" or e == "ytp_art" or e == "ytp_video"
    end
  end
end

-- --------------------------------------------------------- Web control ----
-- Permanent connection to the server: pushes the player state to the web dashboard and
-- executes its commands. Web logins: the server sends a one-time code, this computer
-- delivers it privately via the Chat Box to the player (if allowed and nearby).
local function identity()
  local cid, secret = settings.get("ytplayer.cid"), settings.get("ytplayer.secret")
  if type(cid) ~= "string" or #cid < 8 or type(secret) ~= "string" or #secret < 16 then
    local function rnd(n)
      local t = {}
      for i = 1, n do t[i] = string.format("%x", math.random(0, 15)) end
      return table.concat(t)
    end
    math.randomseed(os.epoch("utc") + os.getComputerID() * 7919 + math.floor(os.clock() * 1000))
    cid = string.format("%x", os.getComputerID()) .. rnd(16)
    secret = rnd(48)
    settings.set("ytplayer.cid", cid)
    settings.set("ytplayer.secret", secret)
    settings.save()
  end
  return cid, secret
end

-- Advanced Peripherals renamed its types (playerDetector -> player_detector, ...)
local function findAny(...)
  for _, t in ipairs({ ... }) do
    local p = peripheral.find(t)
    if p then return p end
  end
end

local function playerNear(det, range, player)
  if det.isPlayerInRange then
    local ok, near = pcall(det.isPlayerInRange, range, player)
    if ok then return near == true end
  end
  if det.getPlayersInRange then
    local ok, list = pcall(det.getPlayersInRange, range)
    if ok and type(list) == "table" then
      for _, n in ipairs(list) do
        if type(n) == "string" and n:lower() == player:lower() then return true end
      end
    end
  end
  return false
end

-- returns ok, reason
local function deliverCode(player, code)
  if not hasRights(player) then return false, "no rights on this computer" end
  local det = findAny("player_detector", "playerDetector")
  if det then
    local range = tonumber(settings.get("ytplayer.webrange")) or 16
    if not playerNear(det, range, player) then return false, "not nearby" end
  end
  local box = findAny("chat_box", "chatBox")
  local label = os.getComputerLabel() or ("Computer " .. os.getComputerID())
  if box then
    local text = "Web login code for " .. label .. ": " .. code .. " (5 min). Ignore it if you did not request it."
    local ok, why = sendPrivate(box, text, player)
    if ok then return true end
    return false, "chat box: " .. tostring(why)
  end
  if not det then return false, "no chat box / player detector" end
  -- no chat box: the player is nearby, show the code on the screens for a minute
  setStatus("Web login " .. player .. ": " .. code, false, 60)
  return true
end

local function webState()
  local cur = S.queue[S.idx]
  return textutils.serialiseJSON({
    type = "state", playing = S.playing, pos = curPos(), dur = S.dur, idx = S.idx,
    -- multiroom: pos belongs to this moment (os.epoch is the same on all computers of a server)
    epoch = S.playing and os.epoch("utc") or nil, started = S.t0 ~= nil, track = cur and cur.id,
    nextid = S.plan and S.plan.id or nil, sb = sbParam(), follows = S.follow and S.follow.label or nil,
    volume = S.volume, loop = S.loop, shuffle = S.shuffle, autoplay = S.autoplay,
    sponsorblock = S.sponsorblock, video = S.video, spatial = S.spatial, buffering = S.buffering,
    owner = aclOwner(), rules = aclRules(), lock = settings.get("ytplayer.lock") ~= false,
    crossfade = crossfadeSecs(), idlestop = tonumber(settings.get("ytplayer.idlestop")) or 0,
    quiet = settings.get("ytplayer.quiet") or "", quietmode = settings.get("ytplayer.quietmode") or "pause",
    quietvol = tonumber(settings.get("ytplayer.quietvol")) or 0.3, quietnow = (S.quietPause or S.quietCap) and true or false,
    skipvotes = tonumber(settings.get("ytplayer.skipvotes")) or 2, lyrics = settings.get("ytplayer.lyrics") ~= false,
    alarms = (function() local a = settings.get("ytplayer.alarms"); return type(a) == "table" and a or {} end)(),
  })
end

local function webQueue()
  local q = {}
  for i, t in ipairs(S.queue) do
    q[i] = { id = t.id, title = t.title, author = t.author, duration = t.duration }
  end
  return textutils.serialiseJSON({ type = "queue", queue = q })
end

local SETTING_KEYS = { crossfade = "number", idlestop = "number", quiet = "string", quietmode = "string", quietvol = "number",
  skipvotes = "number", lyrics = "boolean" }
local function setFlag(key, value)
  if SETTING_KEYS[key] then
    if type(value) ~= SETTING_KEYS[key] then return end
    settings.set("ytplayer." .. key, value)
    settings.save()
    os.queueEvent("ytp_quiet")
    dirty()
    return
  end
  local cur = S[key]
  if key == "loop" then S.loop = value; dirty(); return end
  if cur == value then return end
  if key == "shuffle" then S.shuffle = value; dirty()
  elseif key == "autoplay" then toggleAutoplay()
  elseif key == "sponsorblock" then toggleSB()
  elseif key == "video" then toggleVideo()
  elseif key == "spatial" then toggleSpatial() end
end

-- ---------------------------------------------------------- Multiroom -----
local function setFollow(m)
  if type(m.leader) == "string" and m.leader ~= "" then
    local was = S.follow
    S.follow = { label = toCC(tostring(m.label or "?")), online = false }
    if not was then
      S.startAt = curPos(); S.playing = false; S.plan = nil
      bump()
      setStatus("Multiroom: plays along with " .. S.follow.label, false, 8)
    end
  elseif S.follow then
    S.follow, S.syncNext, S.syncXfade, S.syncSb = nil, nil, nil, nil
    S.startAt = curPos(); S.playing = false
    bump()
    setStatus("Multiroom: plays alone again", false, 8)
  end
  dirty()
end

local function syncQueue(q)
  local cur = S.queue[S.idx]
  S.queue = cleanTracks(q)
  if cur and not (S.queue[S.idx] and S.queue[S.idx].id == cur.id) then
    for k, t in ipairs(S.queue) do if t.id == cur.id then S.idx = k; break end end
  end
  if S.idx > #S.queue then S.idx = #S.queue end
  dirty()
end

-- leader state -> same track, same position (re-seek when more than 0.4 s off)
local function applySync(m)
  local f, now = S.follow, os.epoch("utc")
  if m.offline then
    f.online = false
    if S.playing then S.startAt = curPos(); S.playing = false; bump() end
    return
  end
  f.online = true
  if m.started == nil and m.playing ~= nil then -- the leader runs ytplayer before 1.7
    if not f.warned then
      f.warned = true
      setStatus("Multiroom: restart ytplayer on " .. f.label .. " to update it", true, 30)
    end
    return
  end
  S.syncXfade = tonumber(m.crossfade) or 0
  S.syncNext = type(m.nextid) == "string" and m.nextid or nil
  S.syncSb = type(m.sb) == "string" and m.sb or ""
  local i = tonumber(m.idx) or 0
  if not (S.queue[i] and S.queue[i].id == m.track) then
    i = nil
    for k, t in ipairs(S.queue) do if t.id == m.track then i = k; break end end
  end
  if not i then -- the leader plays nothing, or its queue has not arrived yet
    if S.playing and not m.track then S.playing = false; bump() end
    return
  end
  -- quiet hours / nobody nearby keep this room silent while the leader plays on
  local playing = m.playing == true and not S.quietPause and not S.syncIdle
  local target = tonumber(m.pos) or 0
  if playing and m.started ~= false and tonumber(m.epoch) then
    target = target + math.max(0, now - tonumber(m.epoch)) / 1000
  end
  local dur = tonumber(m.dur) or S.queue[i].duration
  local function restart()
    S.idx, S.dur, S.ended = i, dur, false
    S.playing = playing
    S.startAt = playing and (target + (S.syncLat or 0.8)) or target
    S.syncReq = playing and now or nil
    S.syncT = now
    bump()
  end
  if i ~= S.idx then return restart() end
  if playing ~= S.playing then
    if playing and dur and target > dur - 2 then return end -- the leader is finishing this track
    return restart()
  end
  if playing then
    if not S.t0 or now - (S.syncT or 0) < 5000 then return end
    if math.abs(curPos() - target) > 0.4 then restart() end
  elseif math.abs((S.startAt or 0) - target) > 0.5 then
    S.startAt = target
    dirty()
  end
end

-- right needed for a web command
local CMD_FLAG = {
  toggle = "play", next = "play", prev = "play", seek = "play", jump = "play",
  add = "queue", remove = "queue", clear = "queue", move = "queue", removemany = "queue",
  volume = "volume", alarm = "settings",
}
local function cmdFlag(m)
  if m.cmd == "set" then return (m.key == "loop" or m.key == "shuffle") and "play" or "settings" end
  if m.cmd == "perm" then return "manage" end
  return CMD_FLAG[m.cmd]
end

local function webCommand(m)
  local c, by = m.cmd, toCC(tostring(m.by or "web"))
  -- the server checks rights too; the computer has the final say (rights may have changed)
  if c == "perm" and m.action == "claim" then
    if not aclOpen() or not nameOk(m.by) then return end
    setOwner(m.by)
    setStatus(by .. " is now the owner")
    lockState.t = nil
    return
  end
  local flag = cmdFlag(m)
  -- m.sync: sent on by the server from a computer that plays along with this one;
  -- m.vote: the server counted enough skip votes
  if not m.sync and not (m.vote and c == "next") and (not flag or not can(m.by, flag)) then
    return setStatus("Web: " .. by .. " may not do that here", true)
  end
  if S.follow and (flag == "play" or flag == "queue") and c ~= "set" then
    local fwd = {}
    for k, v in pairs(m) do if k ~= "type" and k ~= "by" and k ~= "sync" then fwd[k] = v end end
    return followFwd(fwd)
  end
  if c == "perm" then
    local boss = isOwner(m.by) or isAdmin(m.by)
    if m.action == "owner" then
      if not boss or not nameOk(m.player) then return setStatus("Web: only the owner can hand over the computer", true) end
      local old = aclOwner()
      setOwner(m.player)
      if old and not sameName(old, m.player) then setRule(old, PRESETS.admin, {}) end
      setStatus(toCC(m.player) .. " is now the owner")
    elseif m.action == "rule" and whoOk(m.who) then
      -- managers may only hand out rights they have themselves
      if not boss then
        local mine, old = perms(m.by), ruleOf(m.who) or { allow = {}, deny = {} }
        for _, l in ipairs({ flagList(m.allow), flagList(m.deny), old.allow, old.deny }) do
          for _, f in ipairs(l) do
            if not mine[f] then return setStatus("Web: " .. by .. " lacks the right " .. f, true) end
          end
        end
      end
      setRule(m.who, m.allow, m.deny)
      setStatus(by .. " changed the rights of " .. toCC(whoLabel(m.who)))
    end
    lockState.t = nil
    return
  end
  if c == "toggle" then togglePlay()
  elseif c == "next" then nextTrack(false)
  elseif c == "prev" then prevTrack()
  elseif c == "clear" then clearQueue()
  elseif c == "seek" and tonumber(m.pos) then seek(tonumber(m.pos))
  elseif c == "volume" and tonumber(m.value) then setVolume(tonumber(m.value))
  elseif c == "set" then setFlag(m.key, m.value)
  elseif c == "move" and tonumber(m.from) and tonumber(m.to) then
    local from, to = tonumber(m.from), clamp(tonumber(m.to), 1, #S.queue)
    if S.queue[from] and S.queue[from].id == m.id and from ~= to then
      local t = table.remove(S.queue, from)
      table.insert(S.queue, to, t)
      if S.idx == from then S.idx = to
      elseif from < S.idx and to >= S.idx then S.idx = S.idx - 1
      elseif from > S.idx and to <= S.idx then S.idx = S.idx + 1 end
      S.plan = nil
      dirty()
    end
    return
  elseif c == "removemany" and type(m.items) == "table" then
    local list = {}
    for _, it in ipairs(m.items) do
      local i = tonumber(it.index)
      if i and S.queue[i] and S.queue[i].id == it.id then list[#list + 1] = i end
    end
    table.sort(list, function(a, b) return a > b end)
    local last
    for _, i in ipairs(list) do if i ~= last then removeAt(i); last = i end end
    setStatus(by .. " removed " .. #list .. " track(s)")
    return
  elseif c == "alarm" then
    local al = settings.get("ytplayer.alarms")
    al = type(al) == "table" and al or {}
    if m.action == "add" and #al < 10 then
      al[#al + 1] = { time = m.time, days = m.days, playlist = m.playlist, name = m.name, volume = tonumber(m.volume) }
    elseif m.action == "remove" and tonumber(m.index) then
      table.remove(al, tonumber(m.index))
    end
    settings.set("ytplayer.alarms", al)
    settings.save()
    dirty()
    return
  elseif (c == "jump" or c == "remove") and tonumber(m.index) then
    local i = tonumber(m.index)
    if S.queue[i] and S.queue[i].id == m.id then -- the queue may have changed meanwhile
      if c == "jump" then playIndex(i) else removeAt(i) end
    end
  elseif c == "add" and type(m.tracks) == "table" then
    local list = cleanTracks(m.tracks)
    if #list == 0 then return end
    if m.mode == "now" or m.mode == "next" then
      for k = #list, 1, -1 do table.insert(S.queue, S.idx + 1, list[k]) end
      if m.mode == "now" or S.idx == 0 or S.ended then playIndex(S.idx + 1) else dirty() end
    else
      addTracks(list, false)
    end
    setStatus(by .. " added " .. (#list == 1 and trunc(list[1].title, 30) or (#list .. " tracks")))
    return
  else
    return
  end
  if c ~= "volume" and c ~= "seek" then setStatus("Web: " .. by .. " - " .. c) end
end

-- After a restart (chunk reload, Minecraft server restart) the computer asks the server for
-- its last state once and continues there: same queue, track, second, shuffle and repeat.
-- Only with an empty queue: tracks added before the answer win.
local restoreAsked = false
local function applyRestore(m)
  if #S.queue > 0 or S.follow or type(m.queue) ~= "table" then return end
  local valid = {}
  for _, t in ipairs(m.queue) do
    if type(t) == "table" and type(t.id) == "string" and t.id:match("^[%w_-]+$") then valid[#valid + 1] = t end
  end
  local list = cleanTracks(valid)
  if #list == 0 then return end
  S.queue = list
  S.idx = clamp(math.floor(tonumber(m.idx) or 1), 1, #list)
  local cur = list[S.idx]
  local pos = tonumber(m.pos) or 0
  if pos < 0 or (cur.duration and pos >= cur.duration - 2) then pos = 0 end
  if type(m.shuffle) == "boolean" then S.shuffle = m.shuffle end
  if m.loop == "off" or m.loop == "all" or m.loop == "one" then S.loop = m.loop end
  if type(m.autoplay) == "boolean" then S.autoplay = m.autoplay end
  if tonumber(m.volume) then setVolume(tonumber(m.volume)) end
  S.playing, S.ended, S.startAt, S.dur = m.playing == true, false, pos, cur.duration
  bump()
  setStatus("Restored: " .. trunc(cur.title, 30) .. " at " .. fmtTime(pos), false, 8)
end

local function controlLoop()
  if settings.get("ytplayer.web") == false then
    while true do os.pullEvent("ytp_never") end
  end
  local cid, secret = identity()
  local label = os.getComputerLabel() or ("Computer " .. os.getComputerID())
  local backoff = 2
  while true do
    local url = WS_SERVER .. "/api/control" .. query({ cid = cid, secret = secret, label = label })
    local ws = http.websocket(url)
    if ws then
      backoff = 2
      S.controlWs, S.webOnline = ws, true
      if not restoreAsked then
        restoreAsked = true
        if #S.queue == 0 and not S.follow then pcall(ws.send, textutils.serialiseJSON({ type = "restore" })) end
      end
      local lastState, lastSent, lastQueue = nil, 0, nil
      local timer = os.startTimer(0)
      local quick, quickAt, lastQuick, lastTick = nil, 0, 0, 0
      while true do
        local ev = { os.pullEvent() }
        -- a timer can get lost (see tickLoop): a quick report that never came is given up
        if quick and os.epoch("utc") - quickAt > 1000 then quick = nil end
        -- something changed: report it within 50 ms (at most 5 times a second)
        if S.webDirty and not quick then
          S.webDirty = false
          quick, quickAt = os.startTimer(math.max(0.05, 0.2 - (os.epoch("utc") - lastQuick) / 1000)), os.epoch("utc")
        end
        if ev[1] == "websocket_message" and ev[2] == url then
          local m = textutils.unserialiseJSON(ev[3])
          if type(m) == "table" and m.type == "cmd" then
            local ok, e = pcall(webCommand, m)
            if not ok then setStatus("Web command failed: " .. tostring(e), true) end
            timer = os.startTimer(0.1) -- report the new state quickly
          elseif type(m) == "table" and m.type == "playlists" and type(m.list) == "table" then
            S.playlists = m.list
            dirty()
          elseif type(m) == "table" and m.type == "playlist" then
            if m.error or type(m.tracks) ~= "table" then
              setStatus("Playlist: " .. tostring(m.error or "?"), true)
            else
              local list = cleanTracks(m.tracks)
              if type(m.req) == "table" and m.req.alarm then
                if tonumber(m.req.volume) then setVolume(tonumber(m.req.volume)) end
                setStatus("Alarm: " .. toCC(tostring(m.req.name ~= "" and m.req.name or m.name or "")), false, 30)
              else
                setStatus("Playlist: " .. toCC(tostring(m.name or "")) .. " (" .. #list .. ")")
              end
              addTracks(list, true)
            end
          elseif type(m) == "table" and m.type == "restore" then
            applyRestore(m)
          elseif type(m) == "table" and m.type == "follow" then
            setFollow(m)
          elseif type(m) == "table" and m.type == "sync" then
            if S.follow then
              local okc, e = pcall(applySync, m)
              if not okc then setStatus("Multiroom: " .. tostring(e), true) end
            end
          elseif type(m) == "table" and m.type == "syncqueue" and type(m.queue) == "table" then
            if S.follow then syncQueue(m.queue) end
          elseif type(m) == "table" and m.type == "groups" and type(m.groups) == "table" then
            -- group members + server admins for the rights check (kept for offline use)
            local g, ad = {}, {}
            for gid, x in pairs(m.groups) do
              if type(gid) == "string" and gid:match("^%x+$") and type(x) == "table" then
                local mem = {}
                for _, n in ipairs(type(x.members) == "table" and x.members or {}) do if nameOk(n) then mem[#mem + 1] = n end end
                g[gid] = { name = toCC(tostring(x.name or "?")), members = mem }
              end
            end
            for _, n in ipairs(type(m.admins) == "table" and m.admins or {}) do if nameOk(n) then ad[#ad + 1] = n end end
            if textutils.serialise(g) ~= textutils.serialise(groupCache()) or
               textutils.serialise(ad) ~= textutils.serialise(settings.get("ytplayer.admins") or {}) then
              settings.set("ytplayer.groupcache", g)
              settings.set("ytplayer.admins", ad)
              settings.save()
              lockState.t = nil
            end
          elseif type(m) == "table" and m.type == "login" and type(m.player) == "string" then
            -- Chat Box and Player Detector wait for the Minecraft main thread and drop every
            -- other event of their coroutine meanwhile: not here, in the worker
            addJob(function()
              local okc, ok, why = pcall(deliverCode, m.player, tostring(m.code))
              if not okc then ok, why = false, "error: " .. tostring(ok) end
              if ok then
                setStatus("Web login code sent to " .. toCC(m.player))
              else
                setStatus("Web login " .. toCC(m.player) .. ": " .. tostring(why), true, 15)
              end
              pcall(ws.send, textutils.serialiseJSON({ type = "code_result", req = m.req, ok = ok == true, msg = why }))
            end)
          end
        elseif ev[1] == "websocket_closed" and ev[2] == url then
          break
        elseif (ev[1] == "timer" and (ev[2] == timer or ev[2] == quick)) or
            (ev[1] == "ytp_tick" and os.epoch("utc") - lastTick >= 950) then
          -- every second (ytp_tick), soon after a command (timer) or a change (quick)
          if ev[1] == "ytp_tick" then lastTick = os.epoch("utc")
          elseif ev[2] == quick then quick, lastQuick = nil, os.epoch("utc") end
          local q = webQueue()
          local st = webState()
          local now = os.epoch("utc")
          local ok = true
          if q ~= lastQueue then ok = pcall(ws.send, q); lastQueue = q end
          -- position changes every second while playing; otherwise only on change / every 10 s
          if ok and (st ~= lastState or now - lastSent > 10000) then
            ok = pcall(ws.send, st)
            lastState, lastSent = st, now
          end
          if not ok then break end
        end
      end
      pcall(ws.close)
      S.controlWs, S.webOnline = nil, false
    end
    sleep(backoff)
    backoff = math.min(backoff * 2, 60)
  end
end

-- ------------------------------------------------------------- Lock ---------
-- Monitors do not tell who touched them. With owner/users set, input is accepted while one of
-- them is within ytplayer.lockrange blocks of the Player Detector.
local function canControlHere()
  if aclOpen() or settings.get("ytplayer.lock") == false then return true end
  local now = os.clock()
  if lockState.t and now - lockState.t < 1 then return lockState.ok, lockState.why end
  local ok, why = false, nil
  local det = findAny("player_detector", "playerDetector")
  if not det then
    why = "nodet"
  else
    local range = tonumber(settings.get("ytplayer.lockrange")) or 8
    local okc, list = pcall(det.getPlayersInRange, range)
    if okc and type(list) == "table" then
      for _, n in ipairs(list) do
        if can(n, "ingame") then ok = true; break end
      end
    else
      -- old detectors without getPlayersInRange: ask for every known name
      local names = { aclOwner() }
      for _, e in ipairs(aclRules()) do
        if nameOk(e.who) then names[#names + 1] = e.who
        elseif e.who:sub(1, 2) == "g:" then
          local g = groupCache()[e.who:sub(3)]
          if type(g) == "table" and type(g.members) == "table" then
            for _, n in ipairs(g.members) do names[#names + 1] = n end
          end
        end
      end
      for _, n in ipairs(names) do
        if can(n, "ingame") and playerNear(det, range, n) then ok = true; break end
      end
    end
    if not ok then why = "far" end
  end
  lockState = { t = now, ok = ok, why = why }
  return ok, why
end

local INPUT_EVENTS = { monitor_touch = true, mouse_click = true, mouse_scroll = true, char = true, paste = true, key = true }

-- ----------------------------------------------------------- Input ----------
local function touch(name, x, y)
  local d = displayByName[name]
  if not d or not d.hits then return end
  for i = #d.hits, 1, -1 do
    local h = d.hits[i]
    if x >= h[1] and x <= h[3] and y >= h[2] and y <= h[4] then
      h[5](x, y)
      dirty()
      return
    end
  end
end

local function scrollList(d, dir)
  if not d then return end
  d.scroll[S.tab] = math.max(0, (d.scroll[S.tab] or 0) + dir)
  dirty()
end

-- Heartbeat for the screens and the web reports. Peripheral methods that run on the Minecraft
-- main thread (Player Detector, Chat Box) drop every other event of the coroutine that waits
-- for them, a timer too: a loop that restarts its own timer would stop for good. This loop
-- does nothing else, so its timer never gets lost; a lost ytp_tick is followed by the next.
local function tickLoop()
  while true do
    sleep(0.5)
    os.queueEvent("ytp_tick")
  end
end

local function mainLoop()
  local tickDue = false
  render()
  while true do
    local ev = { os.pullEventRaw() }
    local e = ev[1]
    if INPUT_EVENTS[e] or e == "terminate" then
      local ok, why = canControlHere()
      if not ok then
        -- without a Player Detector Ctrl+T still works, so nobody is locked out for good
        if e == "terminate" and why == "nodet" then return end
        local msg = why == "nodet" and "Locked: a Player Detector is needed" or
          "Locked: only for players with rights (nearby)"
        if S.status ~= toCC(msg) then setStatus(msg, true, 4) end
        e = "locked"
      end
    end
    if e == "terminate" then
      return
    elseif e == "ytp_tick" then
      if S.status and os.clock() - S.statusT > (S.statusDur or 5) then S.status, S.err = nil, nil; needRedraw = true end
      if S.playing then tickDue = true end
    elseif e == "monitor_touch" then
      touch(ev[2], ev[3], ev[4])
    elseif e == "mouse_click" then
      touch("term", ev[3], ev[4])
    elseif e == "mouse_scroll" then
      scrollList(displayByName.term, ev[2])
    elseif e == "char" then
      if ev[2] == " " and S.query == "" then
        togglePlay()
      else
        S.query = S.query .. ev[2]
        S.tab = "search"
        dirty()
      end
    elseif e == "paste" then
      S.query = S.query .. ev[2]
      S.tab = "search"
      dirty()
    elseif e == "key" then
      local k = ev[2]
      if k == keys.enter or k == keys.numPadEnter then
        doSearch(S.query)
      elseif k == keys.backspace then
        S.query = S.query:sub(1, -2); dirty()
      elseif k == keys.delete then
        S.query = ""; dirty()
      elseif k == keys.tab then
        S.tab = S.tab == "queue" and "search" or "queue"; dirty()
      elseif k == keys.left then
        seek(curPos() - 10)
      elseif k == keys.right then
        seek(curPos() + 10)
      elseif k == keys.up then
        scrollList(displayByName.term, -1)
      elseif k == keys.down then
        scrollList(displayByName.term, 1)
      end
    elseif e == "peripheral" or e == "peripheral_detach" or e == "monitor_resize" then
      needRescan = true
    end
    if needRescan then rescan() end
    if needRedraw then render() elseif tickDue then renderTick() end
    tickDue = false
  end
end

-- --------------------------------------------------------------- Start ------
local function restore()
  stopSpeakers()
  for _, d in ipairs(displays) do
    pcall(function()
      for i = 0, 15 do d.dev.setPaletteColour(2 ^ i, term.nativePaletteColour(2 ^ i)) end
      d.dev.setBackgroundColour(colours.black)
      d.dev.setTextColour(colours.white)
      d.dev.clear()
      if not d.isTerm then d.dev.setTextScale(1) end
    end)
  end
  -- the shell's own terminal: clean state, no leftovers of the player UI
  term.redirect(TERM)
  for i = 0, 15 do TERM.setPaletteColour(2 ^ i, term.nativePaletteColour(2 ^ i)) end
  TERM.setBackgroundColour(colours.black)
  TERM.setTextColour(colours.white)
  TERM.clear()
  TERM.setCursorPos(1, 1)
  TERM.setCursorBlink(true)
end

math.randomseed(os.epoch("utc"))
term.setCursorBlink(false)
local nativePullEvent = os.pullEvent
os.pullEvent = os.pullEventRaw
rescan()

local ok, err = pcall(parallel.waitForAny, mainLoop, audioLoop, workerLoop, artLoop, videoLoop, prefetchLoop, controlLoop, quietLoop, tickLoop)
os.pullEvent = nativePullEvent
restore()
if not ok and err ~= "Terminated" then printError(err) end
print("YT-Player stopped.")
