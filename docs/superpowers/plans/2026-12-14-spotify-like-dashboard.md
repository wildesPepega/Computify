# Spotify-like Dashboard Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A new dashboard shell in the Spotify style (library, main, now-playing panel, bar, fullscreen player, Home), plus a name and an icon per computer.

**Architecture:**
- Server: web.rs stores name/icon overrides in web.json and applies them wherever a client label is read. A new POST endpoint changes them.
- Dashboard: index.html and app.css are rewritten. app.js keeps state, SSE, guards, commands and the playlist, rights and settings logic, and swaps the rendering of shell, pages, rows and player.

**Tech Stack:** Rust (axum 0.8, serde_json), vanilla JS/CSS embedded with `include_str!`.

**Spec:** `docs/superpowers/specs/2026-12-14-spotify-like-dashboard-design.md`

## Global Constraints

- No Spotify logo, green, font or icons. Accent stays `--acc: #e53935`, brand text stays "cctyt".
- No external JS/CSS, no build step. The CSP is unchanged.
- Server text goes in only with `textContent`.
- Phones ≤ 820 px: one column, mini bar plus bottom nav, the fullscreen player is the Now playing screen.
- The Lua client is unchanged.

## Review Focus

- Computer renamed while a dashboard is open: the device button, picker, settings and offline banner show the new name without a reload.
- Empty name: falls back to the label the computer reports.
- An unknown icon or a name over 32 characters: 400, nothing stored.
- Fullscreen player open with nothing playing: shows "Nothing playing" and no broken cover; Esc closes it.
- Narrow desktop (821–1180 px): the right panel is hidden, and the bar queue button opens the queue page.

---

### Task 1: Server, computer name and icon

**Files:**
- Modify: `server/src/web.rs`. Struct `Web`: field `names: Mutex<HashMap<String, (String, String)>>` (cid → (name, icon)). Persisted in `save()` and loaded with the rest of web.json under key `"computers"`.
- Modify: `server/src/main.rs`. Route `.route("/api/web/computer", post(web::computer))`.

**Interfaces:**
- Produces: `pub const PC_ICONS: [&str; 12] = ["speaker","tv","home","bed","kitchen","music","party","work","tree","castle","boat","pickaxe"];`
- Produces: `fn display_name(&self, cid: &str, reported: &str) -> String` (the override if it is non-empty, else `reported`). `fn pc_icon(&self, cid) -> String` (default `"speaker"`).
- Produces: `fn clean_pc_name(s: &str) -> Option<String>`. Applies `cc_text` and trims. More than 32 characters gives `None`; empty gives `Some("")`.
- Produces: `computers_json` entries and `state_json` carry `"label"` (the display name) and `"icon"`.
- Produces: `POST /api/web/computer {cid, name?, icon?}` → `{"ok":true}`. Errors: 401 no session, 403 no CSRF header or no settings flag, 400 bad name or icon, 503 offline.

- [ ] Step 1: Write the test `computer_names` in the web.rs tests:
  - `clean_pc_name("  Keller ") == Some("Keller")`
  - `clean_pc_name("") == Some("")`
  - `clean_pc_name(&"x".repeat(33)) == None`
  - `PC_ICONS.contains(&"castle")`
- [ ] Step 2: Run `cargo test --release computer_names`. Expected: FAIL (not defined).
- [ ] Step 3: Implement the constants, `clean_pc_name`, the storage, the endpoint, and the label override in every place that reads `client.label`. Set `Client.label` at connect and on rename, so the logs and multiroom use it too. Keep the reported label in a new `Client.reported` field.
- [ ] Step 4: Run `cargo test --release` (all pass). Then run `cargo clippy` (no new warnings).
- [ ] Step 5: e2e with curl against a local server and fakecc:
  - Rename, then `GET /api/web/computers` shows the new label and icon.
  - Restart the server: the name is still there.
  - `icon:"evil"` → 400.
- [ ] Step 6: Commit.

### Task 2: Dashboard shell, pages and fullscreen player

**Files:**
- Rewrite: `server/web/index.html`, `server/web/app.css`
- Modify: `server/web/app.js`: the shell, routing, row and render parts. State, SSE, guards, `cmd`, playlists, rights and settings logic stay.

**Interfaces:**
- Consumes: from Task 1, `computers[].icon`, `state.icon`, and `POST /api/web/computer`.
- Routes: `#/home` (default; `#/now` maps here), `#/search`, `#/queue`, `#/playlists`, `#/playlist/<id>`, `#/history`, `#/rights`, `#/settings`.
- localStorage keys: `ccyt_lib_collapsed` ("1"/""), `ccyt_panel` ("now" | "queue" | "").
- New functions:
  - `coverColor(id): Promise<[r,g,b]>`: a cached 16x16 canvas average, darkened.
  - `openPlayer(mode)` with mode "cover", "lyrics" or "queue"; `closePlayer()`.
  - `renderPanel()`, `renderHome()`, `pcIcon(c)`, `renameMenu(anchor, c)`.
- Lyrics: one loader feeds three views (panel preview, fullscreen lyrics, nothing else).
- Keys: Space toggles play, `/` opens search, F opens or closes the player, Esc closes the player or a popup.

- [ ] Step 1: Rewrite index.html and app.css for the shell from the spec:
  - Grid `side main panel / bar`, 8 px gap, panels `#121212` with radius 8.
  - Library collapse rail at 72 px.
  - Right panel only at ≥ 1181 px.
  - Phone layout with mini bar and bottom nav.
- [ ] Step 2: Write the Home, playlist header (cover colour gradient), track table (header row, hover ▶ in the # column, click selects, Ctrl/Shift selection, double click plays, touch keeps the checkboxes) and the right panel modes in app.js.
- [ ] Step 3: Build the fullscreen player overlay `#fs`:
  - Three modes, blurred cover background, a solid colour in lyrics mode.
  - Browser fullscreen on desktop.
  - Controls hide after 3 s idle.
  - Tapping the mini bar on phones opens it.
- [ ] Step 4: Computer name and icon:
  - Device picker rows with icon and a ⋮ menu (Rename..., Icon).
  - Settings card "This computer" (name field plus 12-icon grid, disabled without `settings`).
- [ ] Step 5: Check: run `node --check server/web/app.js`. Build the release and start the server with a fakecc. Drive headless Firefox through WebDriver BiDi (scratchpad `e2e/bidi/drive.mjs`):
  - No console errors on any route.
  - Playlist play sends `add`. A queue double click sends `jump`.
  - Rename in the picker updates the device button.
  - The player opens with F and closes with Esc.
  - Screenshots at 1400x900, 1000x800 and 420x860 for each Review Focus case.
- [ ] Step 6: Update README (the Web dashboard section and API `/api/web/computer`). Bump the version to 1.9.0. Commit, tag v1.9.0, push and watch CI.
