# AGENTS.md

Project guide for AI coding agents working on **Music Island** — a Windows-only, frameless, always-on-top desktop widget built with **Tauri v2 + TypeScript + Rust**.

## Quick Commands

- Dev mode: `npm run tauri dev`
- Type-check & build frontend: `npm run build` (`tsc && vite build`)
- Build NSIS installer: `npm run tauri build` (output in `src-tauri/target/release/bundle/nsis`) or double-click `build.bat`
- Inspect live Windows SMTC output from Spotify: `cd src-tauri; cargo run --example smtc_probe`

## Architecture & Module Map

### Frontend (`src/`)
- `src/layout.ts` — Geometry constants and helpers for the fixed transparent window (`WIN_W = 460`, `WIN_H = 776`), collapsed pill (`380 × 56`), expanded drawer (`400 × 340`), docked auto-hide peek strip/handle, and undocked mini dot (`56 × 56`).
- `src/main.ts` — UI state machine (collapsed / expanded / docked-hidden / mini-idle / pinned), drag-to-move, progress scrubbing, wheel volume control, context menu, album-art accent color extraction, and drawer tabs (Queue, Playlists / Liked Songs, Recent, Devices).
- `src/player.ts` — Playback state store, SMTC progress anchor extrapolation, and wrappers around Tauri commands for SMTC & Spotify Web API.
- `src/i18n.ts` — `t(zh, en)` and the language switch. Every user-facing text needs both versions: `t()` in TS, `lang::tr()` in Rust, `data-en` / `data-en-title` in `index.html`. Errors the page reacts to are codes (`OFFLINE`, `SIGNED_OUT`, `NO_ACTIVE_DEVICE`…), never matched by their text.
- `src/types.ts` — Reduced UI shapes (`Track`, `Playlist`, `Account`).
- `index.html` & `src/styles.css` — Capsule & drawer DOM and CSS transitions.

### Rust Backend (`src-tauri/src/`)
- `src-tauri/src/lib.rs` — Window shell, Win32 click-through region (`SetWindowRgn`), cursor hit/hover polling (`spawn_hit_poller`), drag & edge snapping (`begin_drag`, `snapped_position`, `glide_to`), placement calculation (up/down drawer direction & screen-edge docking), fullscreen foreground detection (`spawn_fullscreen_watcher`), system tray menu, settings persistence (`settings.json` in `app_config_dir`), remembered bar position (`position.json`), start-with-Windows default (installed build only, offered once), and clipboard (`copy_text`, needed because the window is non-focusable).
- `src-tauri/src/smtc.rs` — Polls Windows SMTC (`GlobalSystemMediaTransportControlsSession`) every 400 ms for Spotify's `NowPlaying` metadata, playback state, time anchors, and album art (`cover` data URL), plus basic media commands (`media_toggle`, `media_next`, `media_prev`, `media_seek`, `media_snapshot`).
- `src-tauri/src/spotify.rs` — Spotify Web API client using OAuth2 PKCE (`http://127.0.0.1:43821/callback`) with the Client ID each user brings (`client-id.txt` in `app_config_dir`; never put one in the source) with refresh tokens encrypted via Windows DPAPI (`spotify-token.bin` in `app_data_dir`). Handles queue, playlists, liked tracks, recently played, volume, seek, skip, shuffle/repeat, device transfer, and playing specific URIs. Reduces all API JSON into small UI-shaped structs before returning to the frontend.
- `src-tauri/src/lang.rs` — Interface language (auto = follows Windows / zh / en), chosen in the tray menu.
- `src-tauri/src/log.rs` — Persistent log (`island.log` in `app_data_dir`, rotated at 512 KB): WebView2 crashes, Spotify API failures, page script errors. Never log tokens.
- Crash recovery (`watch_webview_crashes` in `lib.rs`): reloads the page when the WebView2 renderer dies, restarts the app when its browser process dies.

## Critical Design Invariants (Do Not Break)

1. **Fixed Window Size & `SetWindowRgn` Click-Through**
   - The Tauri window (`main` in `src-tauri/tauri.conf.json`) is **non-resizable, transparent, non-focusable, always-on-top**, and sized `460 × 776` CSS px.
   - `WIN_W` / `WIN_H` must stay identical across `src-tauri/tauri.conf.json`, `src/layout.ts`, and `src-tauri/src/lib.rs`.
   - Transparent areas outside the island pass clicks through via Win32 `SetWindowRgn` (`apply_region` in `lib.rs`). **Do NOT switch to Tauri's `set_ignore_cursor_events`**: it sets `WS_EX_LAYERED`, which causes transparent WebView2 rendering to freeze.
   - Because the window is `focusable: false`, browser clipboard APIs cannot be used; use the `copy_text` Tauri command instead.

2. **CSS Animation & Hit-Region Synchronization**
   - Drawer expand/collapse, edge-hide, and mini-dot transitions are pure CSS animations inside the fixed canvas.
   - `src/main.ts` uses `setShape` / `shapeLater` and `sendHit` (`set_region` / `set_hit_rect`) to keep the Win32 `SetWindowRgn` and hover-polling rect aligned with CSS transition timings. If you change animation durations in `styles.css`, update the matching `shapeLater` delays in `main.ts`.

3. **Data Source Split: SMTC vs. Spotify Web API**
   - **SMTC (`smtc.rs`)** is the source of truth for live "now playing" (title, artist, album, cover art, play/pause state, and position anchor). Progress is extrapolated every 100 ms (every frame while scrubbing) in `main.ts` / `player.ts` between anchors—do not poll Spotify Web API for progress bars.
   - **Spotify Web API (`spotify.rs`)** is used only for features SMTC cannot provide (queue, playlists, saved/liked state, recent tracks, volume, device transfer, playing specific tracks/contexts).

4. **Windows-Only Dependencies & WebView2 Flags**
   - `lib.rs`, `smtc.rs`, and `spotify.rs` (DPAPI) rely on `windows` and `windows-sys` crates.
   - `src-tauri/tauri.conf.json` sets `additionalBrowserArgs` to disable occlusion/background timer throttling so `requestAnimationFrame` and animations continue smoothly when the window is unfocused.

## IPC Contract (Rust -> Frontend Events)

- `now-playing` (`smtc.rs`): `NowPlaying` metadata + `(positionMs, anchorAt)`
- `cover` (`smtc.rs`): `{ key, dataUrl }`
- `hover` / `hover-intent` (`lib.rs`): `boolean` (cursor inside `hit_rect`)
- `drag-end` (`lib.rs`): `Placement` (`up`, `dock`, `gap`)
- `fullscreen` (`lib.rs`): `boolean` (whether a non-island fullscreen window is in front)
- `settings` (`lib.rs`): `Settings` (`size`, `opacity`, `glow`, `terms`, `collapse_delay_ms`, `skin`, `lang`)
- `autostart` (`lib.rs`): `boolean`
- `language` (`lib.rs`): `"zh" | "en"`
- `spotify-auth` (`spotify.rs` / `lib.rs`): `boolean` (login/logout status)

## Git Workflow

- After completing feature changes or fixes, **ask the user** whether they want to `git add` and `git commit` the changes (do not commit automatically without confirmation).
- Write commit messages in Traditional Chinese, matching the existing repository history (concise summary of changes).

## Skins

- `Skin` in `lib.rs` (tray menu) -> `data-skin` on `<html>` -> palettes at the top of `styles.css`. Use `--fg` / `--dim` / `--label` / `--ink` etc. for colors on the island; a hard-coded white disappears in the light skin.
- `applyAccent` in `main.ts` picks darker accents for `light` and the background for `cover`.

## Size

- 70–200 % (`size-<percent>`), limited by `fitting_size` so that the open drawer fits on the screen. When the bar is too close to the middle for a large drawer, `fit_drawer` moves the window while the drawer is open and back when it closes.

## Performance

- No endless CSS animations on parts that stay visible: they make WebView2 compose at the full refresh rate. `motion()` in `main.ts` moves the glow 20 times a second and idles when nothing plays or shows.

## Spotify Rules (Do Not Break)

This edition follows Spotify's Developer Terms, Developer Policy and Design Guidelines. Check them again before adding features.

- **No visuals driven by the music, no audio capture or analysis.** The glow runs at its own fixed pace.
- **Cover art**: whole, square with 4 px corners, never cropped, rotated, blurred, dimmed or covered by text and buttons. The dot shows our own mark instead.
- **Attribution**: the official Spotify logo, unchanged (`src/assets/spotify`), full logo at least 70 px wide, icon at least 21 px, white on dark and black on light. Every song and playlist has a link back; its text is "OPEN SPOTIFY".
- At most 20 items per list page. Cut-off names need a tooltip with the whole text. Explicit songs are marked. Liking uses a plus icon and says "Added to Liked Songs".
- Without a linked Premium account there is only play / pause, no skipping or seeking.
- Nothing from Spotify is stored except the encrypted token and WebView2's short-lived cover cache. Unlinking deletes both. No song or playlist names in the log.
- `legal/*.md` is shown in the app and by the installer (`npm run legal`). Raise `TERMS_VERSION` in `main.ts` when people must agree again.
- No Spotify green, no Spotify fonts, nothing that looks like Spotify's own app; no donations or other commercial use; no content from other music services or lyrics.

## Settings

- The tray menu and the settings page in the drawer (`settingsPage` in `main.ts`) share the same ids and one handler (`Choose` in `lib.rs`, reached through `choose_setting`). Add a new option to both.

## Open Source

- The product is called **Music Island**; do not use "Spotify" in its name, icon or logo (it is a third-party app *for* Spotify). The identifier is `app.musicisland.desktop`: user data lives under it.
- MIT licensed. After changing dependencies run `npm run licenses` to refresh `THIRD_PARTY_LICENSES.txt` (shipped with the installer).
- The window cannot take keyboard focus, so text input goes through the clipboard (see `spotify_paste_client_id`).

## Packaging Rule (from the user)

- **Do not build the installer after every change.** Finish the whole batch of features / fixes first.
- Before packaging, **ask the user whether anything else should go in**. Only run `npm run tauri build` / `build.bat` once they confirm there is nothing to add.
- Build installers for other people with `build.bat`: it keeps the Windows user name out of the program (`--remap-path-prefix`). A plain `npm run tauri build` does not.
- To compile for testing without producing an installer: `npm run tauri build -- --no-bundle`.
