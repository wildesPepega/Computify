# Spotify-like dashboard, fullscreen player, computer names and icons

Date: 2026-12-14. Status: approved in chat ("passt" plus the computer rename/icon request).

## Intent

The user wants the web dashboard to look and work like the Spotify desktop app: the same
structure and feel, and a "Now playing" that is a fullscreen player like Spotify's. They also
want to rename the player computers in the dashboard and give each one an icon.

## Goals

- Spotify-like structure: left library panel, main content, right "Now playing" panel, bottom
  player bar, all as rounded panels on black.
- A Home page as the start page.
- Playlist pages with a big header tinted by the cover colour and a track table.
- A fullscreen player with three modes: cover, lyrics and queue.
- Name and icon per computer, set in the dashboard.

## Non-goals and anti-goals

- No 1:1 copy of Spotify. No Spotify logo, Spotify green, Circular font or Spotify icons. The
  accent stays red, the name stays cctyt, and the icons stay our own Material-style paths.
- No new server features beyond the computer name and icon.
- No change to the Lua client. The name lives on the server, so the computer needs no update.
- No external libraries. The CSP and vanilla JS stay as they are.

## Constraints

- Strict CSP: `script-src 'self'`, `style-src 'self'`, `img-src 'self' https://i.ytimg.com`.
  Setting styles through CSSOM is fine. i.ytimg.com sends `access-control-allow-origin: *`, so
  `img.crossOrigin = "anonymous"` plus a canvas can read the cover colour.
- All server text goes in with `textContent`.
- The page must work on phones (≤ 820 px).

## Approaches considered

1. **Restyle the current page.** Same views, new CSS. Cheap, but it does not give the Spotify
   structure: no right panel, no fullscreen player, no Home.
2. **New shell, keep the logic (chosen).** Rewrite the layout (index.html and app.css) and the
   render parts of app.js. Keep state, SSE, optimistic guards, commands, playlists, rights and
   settings logic. This gets the full structure with the least risk to the working parts.
3. **Framework rewrite.** Would need a build step and external code, against the
   vanilla/no-deps rule. Dropped.

## Design

### Shell (desktop > 820 px)

The grid is `side main panel` over `bar`, with an 8 px gap and 8 px padding on a black
background. Panels are #121212 with an 8 px radius.

- **Left panel:**
  - Top card with Home and Search.
  - Library card: "Your Library" with a + button (new playlist), a collapse button, and the list
    of playlists (cover, name, "Playlist · owner").
  - The library collapses to a 72 px icon rail. The choice is kept in localStorage.
  - Below the list: Queue, History, Rights and Settings links, plus the user and sign-out.
- **Main panel:** scrolls on its own. A sticky top bar holds back/forward (history.back and
  history.forward) and a fade-in title once you scroll. Each page has a top gradient in the page
  colour.
- **Right panel:**
  - Visible when toggled and the window is wider than 1180 px.
  - Mode "now": computer name, big cover, title and artist with a heart, a "Lyrics" card (a
    preview of the current lines, click opens the fullscreen lyrics) and a "Next in queue" card.
  - Mode "queue": "Now playing" plus "Next up" as compact rows (play, remove, drag).
  - The bar buttons switch the mode. The toggle and mode are kept in localStorage.
- **Bottom bar:**
  - Left: cover, title, artist and heart.
  - Middle: controls and progress.
  - Right: now-playing-view toggle, lyrics, queue, device, volume, fullscreen.

### Pages

- **Home (`#/home`, the default; `#/now` maps to it):**
  - Greeting by time of day.
  - A quick-tile grid (small horizontal tiles: cover left, name, play button on hover) with
    Favorites and the first 7 playlists.
  - A "Recently played" card row from the history.
  - A "Your playlists" card row.
  - Empty states have text.
- **Search:** big rounded search field, the suggestions dropdown, and results as a track table.
  Link results keep play all / add all / more.
- **Playlist:**
  - Header with a gradient from the dominant cover colour, a big square cover, "Playlist ·
    share", a huge title and "owner · n tracks · length".
  - Action row: big red play button, shuffle and more.
  - Track table with a header row `#  Title  ⏱`.
- **Queue page:** "Now playing" plus "Next up" (selection, drag, save, clear) for full editing
  and for phones.
- **History, Rights and Settings:** the current content in the new page frame.
- **Settings** gains a "This computer" card with the name field and the icon picker.

### Track table rows (all lists)

- Hovering a row turns the number into a ▶ button.
- A click selects the row. Ctrl or Cmd click toggles it; Shift click selects a range.
- A double click plays.
- When rows are selected, a selection bar appears.
- On touch screens a tap on the title plays and checkboxes stay for selecting (as today).
- Drag on the cover reorders, as today.

### Fullscreen player (`#fs` overlay)

- **How it opens:**
  - From the bar ⛶ button, from a click on the bar cover, and with the key F.
  - On phones, a tap on the mini bar opens it.
  - Desktop also requests browser fullscreen. Esc or the chevron closes it.
- **Background:** the blurred cover with a dark gradient. In lyrics mode it is the solid
  dominant colour instead.
- **Top:** "Playing on <computer>" and a close button.
- **Cover mode:** large cover, title, artist and heart.
- **Lyrics mode:** big synced lines that follow the music. Past lines are dimmed. A click seeks
  (with the play right).
- **Queue mode:** the next tracks.
- **Bottom:** progress bar and controls, then mode buttons (lyrics, queue), device, volume and
  exit.
- After 3 s without mouse movement the cursor and controls fade out.

### Phones (≤ 820 px)

- One column. There is no right panel, and the library becomes a drawer.
- A mini bar sits above the bottom nav (Home, Search, Library, Queue). Its progress line runs on
  top.
- Tapping the mini bar opens the fullscreen player. On phones this is the Now playing screen,
  with controls under the cover and lyrics or queue modes.

### Computer name and icon

- **Server:**
  - web.json gets `computers: {cid: {name, icon}}`.
  - `POST /api/web/computer {cid, name, icon}` needs a session, the CSRF header and the settings
    right on that computer (owner, admin, open role or the settings flag).
  - The name is cleaned with `cc_text`, up to 32 characters. Empty means the name the computer
    reports itself.
  - The icon is one of a fixed list. Anything else is rejected.
  - The stored name replaces the label everywhere: computers list, state, multiroom labels and
    logs. A computer whose cid is gone keeps its entry; this is small.
  - The server sends the `computers` and `state` events.
- **Icons:** speaker, tv, home, bed, kitchen, music, party, work, tree, castle, boat, pickaxe.
- **Dashboard:**
  - The device picker shows each computer's icon.
  - Each row in the picker has a ⋮ menu with "Rename..." and "Icon".
  - The Settings card "This computer" has the name field and the icon grid.
  - The bar device button shows the icon.

## Left to the builder

- Exact spacing and colours within the look described here.
- The SVG paths of the new icons.
- How the dominant colour is computed: the average of a 16x16 canvas, darkened and kept away
  from grey.
