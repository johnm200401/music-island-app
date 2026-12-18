import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  applyCssVars,
  BAR_H,
  barRect,
  type Dock,
  expandedRect,
  handleRect,
  MINI,
  miniRect,
  peekRect,
  type Rect,
  toEdge,
  WIN_H,
  WIN_W,
} from "./layout";

interface Placement {
  up: boolean;
  dock: Dock;
  gap: number;
}
import type { Playlist, Track } from "./types";
import { type Device, Player } from "./player";
import { type Language, setLanguage, t } from "./i18n";
import privacyEn from "../legal/PRIVACY.md?raw";
import privacyZh from "../legal/PRIVACY.zh-TW.md?raw";
import termsEn from "../legal/TERMS.md?raw";
import termsZh from "../legal/TERMS.zh-TW.md?raw";

// Collapse delay used when an interaction ends with the pointer already outside (ms).
// Synced with the tray "收合延遲" setting (default 500 ms).
let collapseDelayMs = 500;
// Movement before a press becomes a drag (px)
const DRAG_THRESHOLD = 4;

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

const island = $("island");
const bar = $("bar");
const cover = $("cover");
const titleEl = $("title");
const artistEl = $("artist");
const timeEl = $("time");
const nextEl = $("next");
const progress = $("progress");
const volFill = $("vol-fill");
const volNum = $("vol-num");
const tabs = $("tabs");
const list = $("list");
const pinBtn = $("pin");

const player = new Player();

// ------------------------------------------------------------------ state

let up = false; // drawer opens upward
let dock: Dock = null; // edge the bar is docked to (auto-hide only when docked)
let gap = 0; // bar ↔ docked edge distance (px)
let open = false; // drawer expanded
let hidden = false; // slid past the docked edge
/** off → "bar" (keep the bar on screen, no drawer) → "open" (drawer locked open). */
type PinMode = "off" | "bar" | "open";
let pinMode: PinMode = "off";
const pinned = () => pinMode !== "off";
let dragging = false;
let hovering = false;
/** After a drag, don't auto-expand until the pointer has left once. */
let collapseTimer = 0;

/** "devices" and "settings" have no tab of their own: toolbar buttons open them. */
type Tab = "queue" | "library" | "recent" | "devices" | "settings" | "terms" | "privacy";
let tab: Tab = "queue";
let openPlaylist: string | null = null;
/** Spotify's design guidelines: at most 20 items in a set, so lists have pages. */
const PAGE = 20;
let page = 0;
let playlistPage = 0; // of the playlist list, to go back to

// ------------------------------------------------------------------ helpers

const fmt = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

const esc = (s: string) =>
  s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

const DEBUG = import.meta.env.DEV;
function log(msg: string) {
  if (DEBUG) invoke("debug_log", { msg }).catch(() => {});
}

/** Area that counts as "pointer is on the island" (native hit test). */
function sendHit(rect: Rect) {
  invoke("set_hit_rect", { rect }).catch(() => {});
}

/** Shape the window so only this area takes clicks (see apply_region).
 *  Replaces any shape still scheduled by an earlier animation. */
function setShape(rect: Rect, radius: number) {
  clearTimeout(shapeTimer);
  invoke("set_region", { rect, radius }).catch(() => {});
}

const EXPANDED_RADIUS = 24; // matches #island.open border-radius
const FOLD_MS = 340; // drawer collapse transition (+ margin)
const SLIDE_MS = 360; // hide / reveal slide transition (+ margin)
let shapeTimer = 0;
let hideTimer = 0;

/** Hit area while visible: the island, stretched to the docked edge so the
 *  pointer can travel from the edge onto the bar without "leaving". */
function visibleHit(): Rect {
  return toEdge(open ? expandedRect(up) : barRect, dock, gap);
}

function shapeLater(ms: number, rect: Rect, radius: number) {
  clearTimeout(shapeTimer);
  shapeTimer = window.setTimeout(() => setShape(rect, radius), ms);
}

// ------------------------------------------------------------------ placement

function setPlacement(p: Placement) {
  up = p.up;
  dock = p.dock;
  gap = p.gap;
  island.classList.toggle("up", up);
  island.classList.toggle("down", !up);
  for (const d of ["top", "bottom", "left", "right"]) {
    document.body.classList.toggle(`dock-${d}`, dock === d);
  }
  document.documentElement.style.setProperty("--gap", `${gap}px`);
  const h = handleRect(dock, gap);
  const root = document.documentElement.style;
  root.setProperty("--handle-x", `${h.x}px`);
  root.setProperty("--handle-y", `${h.y}px`);
  root.setProperty("--handle-w", `${h.w}px`);
  root.setProperty("--handle-h", `${h.h}px`);
  if (dock) {
    const k = peekRect(dock, gap);
    root.setProperty("--peek-x", `${k.x}px`);
    root.setProperty("--peek-y", `${k.y}px`);
    root.setProperty("--peek-w", `${k.w}px`);
    root.setProperty("--peek-h", `${k.h}px`);
  }
}

// ------------------------------------------------------------------ expand / collapse (drawer)

/** A large drawer may not fit above / below the bar: the native side then moves
 *  the window while it is open. */
function fitDrawer() {
  invoke("fit_drawer", { open, up }).catch(() => {});
}

function expand() {
  if (open || dragging || hidden) return;
  open = true;
  clearTimeout(shapeTimer);
  // A few px of slack so the springy overshoot of the open animation is not clipped.
  const r = expandedRect(up);
  setShape({ x: r.x - 8, y: r.y - 8, w: r.w + 16, h: r.h + 16 }, EXPANDED_RADIUS + 8);
  sendHit(visibleHit());
  island.classList.add("open");
  fitDrawer();
  refreshDrawer();
  log("expand");
}

function collapse() {
  clearTimeout(collapseTimer);
  if (!open) return;
  open = false;
  island.classList.remove("open");
  if (!dragging) fitDrawer();
  sendHit(visibleHit());
  // Keep the big shape until the drawer has finished folding away.
  shapeLater(FOLD_MS, barRect, BAR_H / 2);
  log("collapse");
}

// ------------------------------------------------------------------ hide / reveal
// Docked to an edge: slide past it, leaving a little handle.
// Floating anywhere else: shrink to a dot with a progress ring.

function hide() {
  if (hidden || pinned() || seeking || seekingVolume || dragging) return;
  closeMenu();
  const wasOpen = open;
  const d = dock;
  collapse();
  hidden = true;
  log(d ? `hide ${d}` : "mini");
  // From now on only a click on the edge strip (or the dot) brings it back.
  sendHit(d ? peekRect(d, gap) : miniRect);
  clearTimeout(hideTimer);
  hideTimer = window.setTimeout(() => {
    if (d) {
      // Clip at the screen edge (not at the bar) while it slides out,
      // then shrink the window's shape to the strip holding the handle.
      setShape(toEdge(barRect, d, gap), 0);
      island.classList.add("hidden");
      document.body.classList.add("is-hidden");
      shapeLater(SLIDE_MS, peekRect(d, gap), 0);
    } else {
      island.classList.add("mini");
      shapeLater(SLIDE_MS, miniRect, MINI / 2);
    }
  }, wasOpen ? FOLD_MS - 80 : 0);
}

/** Drop every hidden / mini class (no animation bookkeeping). */
function clearHidden() {
  if (island.classList.contains("mini")) {
    island.classList.add("from-dot"); // its background must not fade in
    window.setTimeout(() => island.classList.remove("from-dot"), SLIDE_MS);
  }
  island.classList.remove("hidden", "mini");
  document.body.classList.remove("is-hidden");
}

function reveal() {
  if (!hidden) return;
  hidden = false;
  log("reveal");
  clearTimeout(hideTimer);
  setShape(dock ? toEdge(barRect, dock, gap) : barRect, dock ? 0 : BAR_H / 2);
  clearHidden();
  sendHit(visibleHit());
  shapeLater(SLIDE_MS, barRect, BAR_H / 2);
}

/** Changing the size or resetting the position moves the island away from the
 *  pointer; that must not close it. Holds until the pointer is back on it. */
let holdOpen = false;
let movedAt = 0;

/** Pointer is gone (or an interaction ended away from the island). */
function goIdle() {
  if (holdOpen) return;
  if (pinMode === "open" || seeking || seekingVolume || dragging) return;
  if (pinMode === "bar") collapse();
  else hide();
}

/** Used when something other than the pointer leaving ends an interaction
 *  (unpinning, finishing a scrub) while the pointer is already outside. */
function scheduleIdle() {
  clearTimeout(collapseTimer);
  collapseTimer = window.setTimeout(goIdle, collapseDelayMs);
}

// ------------------------------------------------------------------ hover (from the native hit test)

/** Raw enter/leave (immediate). */
function onHover(inside: boolean) {
  hovering = inside;
  holdOpen = !inside && Date.now() - movedAt < 1000;
  island.classList.toggle("hovering", inside);
  log(`hover ${inside}`);
  // Hovering a hidden island leaves it alone: it comes back on a click.
  if (inside) clearTimeout(collapseTimer);
}

/** Enter/leave that has lasted the dwell time (0.25 s in / 0.5 s out). */
function onHoverIntent(inside: boolean) {
  log(`intent ${inside} open=${open} hidden=${hidden} dock=${dock}`);
  if (dragging || inside !== hovering) return;
  // The drawer only opens on a click (hovering made it too easy to trip).
  if (!inside) {
    closeMenu();
    goIdle();
  }
}

function renderPinTitle() {
  pinBtn.title = pinMode === "open" ? t("取消釘選", "Unpin") : t("只釘住細長條", "Pin the bar only");
}

function setPinMode(m: PinMode) {
  pinMode = m;
  log(`pin ${m}`);
  island.classList.toggle("pin-bar", m === "bar");
  pinBtn.classList.toggle("on", m === "open");
  renderPinTitle();
  if (m === "bar") collapse();
  else if (m === "open") expand();
  else if (!hovering) scheduleIdle();
}

// Pin in the drawer: off → bar-only, locked-open → off.
pinBtn.addEventListener("click", () => setPinMode(pinMode === "open" ? "off" : "bar"));
// Pin on the bar (only shown in bar-only mode): → locked open.
$("bar-pin").addEventListener("click", () => setPinMode("open"));

// ------------------------------------------------------------------ hidden island (peek handle / mini dot): click = reveal+open, drag = move

let swallowClick = false;
let hiddenPress: { x: number; y: number; id: number; el: HTMLElement } | null = null;

// A click brings the island back with its list already open.
function revealOpen() {
  reveal();
  expand();
}

/** The dot is being moved: it stays a dot, unless dropped at a screen edge. */
let dotDrag = false;

function startHiddenDrag() {
  dragging = true;
  if (hidden && !dock) {
    dotDrag = true;
    clearTimeout(hideTimer);
    island.classList.add("mini"); // in case it was still shrinking
    setShape(miniRect, MINI / 2);
  } else if (hidden) {
    hidden = false;
    clearTimeout(hideTimer);
    clearHidden();
    setShape(barRect, BAR_H / 2);
  }
  island.classList.add("dragging");
  invoke("begin_drag").catch(() => {
    dragging = false;
    dotDrag = false;
    island.classList.remove("dragging");
  });
}

function bindHiddenGestures(el: HTMLElement, requireHidden: boolean) {
  el.addEventListener(
    "pointerdown",
    (e) => {
      if (requireHidden && !hidden) return;
      if (e.button !== 0 || dragging) return;
      e.stopPropagation();
      e.preventDefault();
      hiddenPress = { x: e.screenX, y: e.screenY, id: e.pointerId, el };
      el.setPointerCapture(e.pointerId);
    },
    true,
  );

  el.addEventListener(
    "pointermove",
    (e) => {
      if (!hiddenPress || hiddenPress.el !== el || dragging) return;
      if (!(e.buttons & 1)) {
        hiddenPress = null;
        return;
      }
      if (Math.hypot(e.screenX - hiddenPress.x, e.screenY - hiddenPress.y) < DRAG_THRESHOLD) return;
      el.releasePointerCapture(hiddenPress.id);
      hiddenPress = null;
      startHiddenDrag();
    },
    true,
  );

  el.addEventListener(
    "pointerup",
    (e) => {
      if (!hiddenPress || hiddenPress.el !== el) return;
      e.stopPropagation();
      hiddenPress = null;
      if (requireHidden) swallowClick = true;
      revealOpen();
    },
    true,
  );

  el.addEventListener(
    "lostpointercapture",
    () => {
      if (hiddenPress?.el === el && !dragging) hiddenPress = null;
    },
    true,
  );
}

bindHiddenGestures($("peek"), false);
bindHiddenGestures(island, true);

island.addEventListener(
  "click",
  (e) => {
    if (!swallowClick) return;
    swallowClick = false;
    e.stopPropagation();
  },
  true,
);

// ------------------------------------------------------------------ bar drag

let press: { x: number; y: number; id: number } | null = null;
let justDragged = false;

bar.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || hidden || dragging) return;
  if ((e.target as Element).closest(".progress, button")) return;
  press = {
    x: e.screenX,
    y: e.screenY,
    id: e.pointerId,
  };
  bar.setPointerCapture(e.pointerId);
});

bar.addEventListener("pointermove", (e) => {
  if (!press || dragging) return;
  if (!(e.buttons & 1)) {
    press = null; // button was released somewhere we did not see
    return;
  }
  if (Math.hypot(e.screenX - press.x, e.screenY - press.y) < DRAG_THRESHOLD) return;
  // Hand the move over to the native side: it follows the cursor until the
  // button is released, then snaps and reports the new direction.
  dragging = true;
  justDragged = true;
  bar.releasePointerCapture(press.id);
  press = null;
  // The drawer folds away while moving, unless it is pinned open.
  if (pinMode !== "open") collapse();
  island.classList.add("dragging");
  invoke("begin_drag").catch(() => {
    dragging = false;
    justDragged = false;
    island.classList.remove("dragging");
  });
});

bar.addEventListener("pointerup", () => {
  press = null;
});

bar.addEventListener("lostpointercapture", () => {
  if (press && !dragging) {
    press = null;
  }
});

// ------------------------------------------------------------------ progress: scrub → seek

let seeking = false;
let seekPos = 0;

function seekFromEvent(e: PointerEvent) {
  const track = progress.firstElementChild as HTMLElement;
  const r = track.getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
  seekPos = ratio * player.durationMs;
}

progress.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || !player.canSeek || !player.durationMs) return;
  seeking = true;
  progress.setPointerCapture(e.pointerId);
  progress.classList.add("seeking");
  seekFromEvent(e);
});

progress.addEventListener("pointermove", (e) => {
  if (seeking) seekFromEvent(e);
});

function endSeek(commit: boolean) {
  if (!seeking) return;
  seeking = false;
  progress.classList.remove("seeking");
  if (commit) player.seek(seekPos);
  if (!hovering) scheduleIdle();
}

progress.addEventListener("pointerup", () => endSeek(true));
progress.addEventListener("pointercancel", () => endSeek(false));

// ------------------------------------------------------------------ click the bar = open / close the drawer

bar.addEventListener("click", (e) => {
  if (justDragged) {
    justDragged = false;
    return;
  }
  // The progress bar and buttons have jobs of their own.
  if ((e.target as Element).closest(".progress, button")) return;
  if (dragging || hidden) return;
  if (open) {
    if (pinMode === "open") setPinMode("bar");
    collapse();
  } else {
    expand();
  }
});

// ------------------------------------------------------------------ right-click menu

const ctx = $("ctx");
const MENU_W = 196;
let menuOpen = false;

interface MenuItem {
  label: string;
  icon: string;
  run: () => void;
  disabled?: boolean;
}

/** The window shape that matches the island as it is now (no menu). */
function restoreShape() {
  if (open) {
    const r = expandedRect(up);
    setShape({ x: r.x - 8, y: r.y - 8, w: r.w + 16, h: r.h + 16 }, EXPANDED_RADIUS + 8);
  } else {
    setShape(barRect, BAR_H / 2);
  }
  sendHit(visibleHit());
}

function closeMenu() {
  if (!menuOpen) return;
  menuOpen = false;
  ctx.classList.remove("show");
  restoreShape();
}

function trackLink(): string | null {
  const id = player.currentUri?.split(":")[2];
  return id ? `https://open.spotify.com/track/${id}` : null;
}

/** Say something short in the "Next" line for a moment. */
let flashTimer = 0;
function flash(text: string) {
  nextLabel.textContent = "";
  nextEl.textContent = text;
  clearTimeout(flashTimer);
  flashTimer = window.setTimeout(renderNowPlaying, 1600);
}

function openMenu(x: number, y: number) {
  if (hidden || dragging) return;
  const signedIn = player.account === "in";
  const items: (MenuItem | "sep")[] = [
    {
      label: player.liked ? t("從已按讚的歌曲移除", "Remove from Liked") : t("加入已按讚的歌曲", "Add to Liked Songs"),
      icon: player.liked ? "✓" : "+",
      run: like,
      disabled: !signedIn || player.liked === null,
    },
    {
      label: t("複製歌曲連結", "Copy song link"),
      icon: "⧉",
      run: () => {
        const link = trackLink();
        if (link) invoke("copy_text", { text: link }).then(() => flash(t("已複製歌曲連結", "Song link copied")), () => flash(t("複製失敗", "Copy failed")));
      },
      disabled: !trackLink(),
    },
    {
      label: "OPEN SPOTIFY",
      icon: "↗",
      run: () => openSpotify(player.currentUri),
    },
    "sep",
    { label: t("最近播放", "Recently played"), icon: "↺", run: () => showTab("recent"), disabled: !signedIn },
    { label: t("切換播放裝置", "Switch device"), icon: "⇄", run: () => showTab("devices"), disabled: !signedIn },
    { label: t("設定", "Settings"), icon: "⚙\uFE0E", run: () => showTab("settings") },
  ];
  ctx.innerHTML = items
    .map((it, i) =>
      it === "sep"
        ? `<div class="ctx-sep"></div>`
        : `<button class="ctx-item" data-i="${i}" ${it.disabled ? "disabled" : ""}><span class="ctx-icon">${it.icon}</span>${esc(it.label)}</button>`,
    )
    .join("");
  ctx.onclick = (e) => {
    const b = (e.target as Element).closest<HTMLElement>(".ctx-item");
    if (!b) return;
    const it = items[Number(b.dataset.i)];
    closeMenu();
    if (it !== "sep" && !it.disabled) it.run();
  };

  // Place it by the pointer, inside the window, toward the screen's middle.
  const h = items.reduce((s, it) => s + (it === "sep" ? 9 : 32), 12);
  const mx = Math.max(6, Math.min(x - 12, WIN_W - MENU_W - 6));
  const my = up ? Math.max(6, y - h - 6) : Math.min(y + 6, WIN_H - h - 6);
  ctx.style.left = `${mx}px`;
  ctx.style.top = `${my}px`;
  menuOpen = true;
  ctx.classList.add("show");

  // The window must take clicks over the menu too: grow its shape to cover
  // both (the box between them is transparent but briefly clickable).
  const cur = visibleHit();
  const x1 = Math.min(cur.x, mx) - 2;
  const y1 = Math.min(cur.y, my) - 2;
  const x2 = Math.max(cur.x + cur.w, mx + MENU_W) + 2;
  const y2 = Math.max(cur.y + cur.h, my + h) + 2;
  const box = { x: x1, y: y1, w: x2 - x1, h: y2 - y1 };
  clearTimeout(shapeTimer);
  setShape(box, 14);
  sendHit(box);
}

/** Like or unlike, and say so the way Spotify does. */
function like() {
  player.toggleLike().then((on) => {
    if (on !== null) flash(on ? t("已加入已按讚的歌曲", "Added to Liked Songs") : t("已從已按讚的歌曲移除", "Removed from Liked Songs"));
  });
}

function openSpotify(uri?: string | null) {
  invoke("spotify_open", { uri: uri || "spotify:" }).catch(() => {});
}

/** Open the drawer on a given list (from the menu). */
function showTab(next: Tab) {
  expand();
  if (tab !== next) switchTab(next);
}

island.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (menuOpen) closeMenu();
  else openMenu(e.clientX, e.clientY);
});

// Any press outside the menu closes it.
document.addEventListener(
  "pointerdown",
  (e) => {
    if (menuOpen && !ctx.contains(e.target as Node) && e.button !== 2) closeMenu();
  },
  true,
);

// ------------------------------------------------------------------ middle click = mute / unmute

bar.addEventListener("mousedown", (e) => {
  if (e.button === 1) e.preventDefault(); // no auto-scroll cursor
});

bar.addEventListener("auxclick", (e) => {
  if (e.button !== 1 || !player.canSetVolume) return;
  e.preventDefault();
  player.toggleMute();
  showVolume();
});

// ------------------------------------------------------------------ wheel on the bar = volume

let volHideTimer = 0;

bar.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    if (!player.canSetVolume) return;
    // Discrete mouse wheel notches always step by ±5; smooth touchpads scale proportionally.
    const delta = e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY;
    const step = Math.abs(delta) >= 50 ? Math.sign(delta) * 5 : delta / 20;
    player.setVolume((player.volume ?? 0) - step);
    showVolume();
  },
  { passive: false },
);

function showVolume() {
  const v = player.volume ?? 0;
  volFill.style.transform = `scaleX(${v / 100})`;
  volNum.textContent = String(v);
  bar.classList.add("show-vol");
  clearTimeout(volHideTimer);
  volHideTimer = window.setTimeout(() => bar.classList.remove("show-vol"), 1100);
}

// ------------------------------------------------------------------ transport

const btnPrev = $<HTMLButtonElement>("btn-prev");
const btnPlay = $<HTMLButtonElement>("btn-play");
const btnNext = $<HTMLButtonElement>("btn-next");
btnPrev.addEventListener("click", () => player.previous());
btnPlay.addEventListener("click", () => player.togglePlay());
btnNext.addEventListener("click", () => player.next());

// ------------------------------------------------------------------ drawer

function switchTab(next: Tab) {
  tab = next;
  openPlaylist = null;
  page = 0;
  tabs.dataset.active = tab;
  tabs.querySelectorAll<HTMLElement>(".tab").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
  btnDevices.classList.toggle("on", tab === "devices");
  btnSettings.classList.toggle("on", tab === "settings");
  if (tab === "library") player.loadPlaylists();
  if (tab === "recent") player.loadRecent();
  player.deviceNote = null;
  if (tab === "devices") player.loadDevices();
  renderList();
  list.scrollTop = 0;
}

// A phone that just opened Spotify should show up by itself.
window.setInterval(() => {
  if (open && tab === "devices" && player.account === "in") player.loadDevices();
}, 5000);

tabs.addEventListener("click", (e) => {
  const btn = (e.target as HTMLElement).closest<HTMLButtonElement>(".tab");
  if (!btn) return;
  const next = btn.dataset.tab as Tab;
  if (next === tab) {
    if (next === "library" && openPlaylist) {
      openPlaylist = null;
      page = playlistPage;
      renderList();
    }
    return;
  }
  switchTab(next);
});

// ------------------------------------------------------------------ toolbar: like / shuffle / repeat / devices

const btnLike = $<HTMLButtonElement>("btn-like");
const btnShuffle = $<HTMLButtonElement>("btn-shuffle");
const btnRepeat = $<HTMLButtonElement>("btn-repeat");
const btnDevices = $<HTMLButtonElement>("btn-devices");
const btnSettings = $<HTMLButtonElement>("btn-settings");

btnLike.addEventListener("click", like);
btnShuffle.addEventListener("click", () => player.toggleShuffle());
btnRepeat.addEventListener("click", () => player.cycleRepeat());
// The speaker button toggles the device list (back to the queue).
btnDevices.addEventListener("click", () => switchTab(tab === "devices" ? "queue" : "devices"));
btnSettings.addEventListener("click", () => switchTab(tab === "settings" ? "queue" : "settings"));

const repeatTitle = () =>
  ({
    off: t("重複播放：關", "Repeat: off"),
    context: t("重複播放：整個清單", "Repeat: whole list"),
    track: t("重複播放：這首歌", "Repeat: this song"),
  })[player.repeat];

function renderTools() {
  btnLike.disabled = player.liked === null;
  btnLike.classList.toggle("on", player.liked === true);
  btnLike.title = player.liked ? t("從已按讚的歌曲移除", "Remove from Liked") : t("加入已按讚的歌曲", "Add to Liked Songs");
  btnShuffle.disabled = !player.canShuffle;
  btnRepeat.disabled = !player.canRepeat;
  btnShuffle.classList.toggle("on", player.shuffle);
  btnShuffle.classList.toggle("smart", player.smartShuffle);
  btnShuffle.title = player.smartShuffle
    ? t("智慧隨機播放：開（點一下關閉；要開啟請在 Spotify 裡切換）", "Smart Shuffle: on (click to turn off; turn it on in Spotify)")
    : player.shuffle
      ? t("隨機播放：開", "Shuffle: on")
      : t("隨機播放：關", "Shuffle: off");
  btnRepeat.classList.toggle("on", player.repeat !== "off");
  btnRepeat.classList.toggle("one", player.repeat === "track");
  btnRepeat.title = repeatTitle();
  renderVolumeSlider();
}

// ------------------------------------------------------------------ drawer volume slider

const drawerVol = $("drawer-vol");
const btnMute = $<HTMLButtonElement>("btn-mute");
const volSlider = $("vol-slider");
const volSliderNum = $("vol-slider-num");
let seekingVolume = false;

function renderVolumeSlider() {
  const enabled = player.canSetVolume;
  const v = player.volume ?? 0;
  drawerVol.classList.toggle("disabled", !enabled);
  drawerVol.classList.toggle("muted", enabled && v === 0);
  volSlider.style.setProperty("--v", String(enabled ? v / 100 : 0));
  volSliderNum.textContent = enabled ? String(v) : "--";
}

function volumeFromEvent(e: PointerEvent, immediate = false) {
  const track = volSlider.firstElementChild as HTMLElement;
  const r = track.getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
  player.setVolume(ratio * 100, immediate);
  renderVolumeSlider();
}

volSlider.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || !player.canSetVolume) return;
  seekingVolume = true;
  volSlider.setPointerCapture(e.pointerId);
  volSlider.classList.add("dragging");
  volumeFromEvent(e);
});

volSlider.addEventListener("pointermove", (e) => {
  if (seekingVolume) volumeFromEvent(e);
});

function endVolumeSeek(e?: PointerEvent) {
  if (!seekingVolume) return;
  seekingVolume = false;
  volSlider.classList.remove("dragging");
  if (e) volumeFromEvent(e, true);
  if (!hovering) scheduleIdle();
}

volSlider.addEventListener("pointerup", (e) => endVolumeSeek(e));
volSlider.addEventListener("pointercancel", () => endVolumeSeek());
btnMute.addEventListener("click", () => {
  if (!player.canSetVolume) return;
  player.toggleMute();
  renderVolumeSlider();
});

list.addEventListener("click", (e) => {
  const el = (e.target as HTMLElement).closest<HTMLElement>("[data-act]");
  if (!el) return;
  const { act, i, pl, track } = el.dataset;
  if (act === "set") {
    const id = el.dataset.id!;
    if (id === "reset" || id.startsWith("size-")) movedAt = Date.now();
    invoke("choose_setting", { id }).catch(reportError);
  } else if (act === "login") player.login();
  else if (act === "cancel-login") player.cancelLogin();
  else if (act === "dashboard") invoke("spotify_open", { uri: DASHBOARD }).catch(() => {});
  else if (act === "copy-uri") {
    const mark = (done: boolean) => {
      uriCopied = done;
      renderList();
    };
    invoke("copy_text", { text: REDIRECT_URI }).then(() => {
      mark(true);
      window.setTimeout(() => mark(false), 1600);
    }, () => {});
  } else if (act === "paste-id") {
    player.pasteClientId().then(() => {
      if (!player.error) changingId = false;
      renderList();
    });
  } else if (act === "change-id" || act === "keep-id") {
    changingId = act === "change-id";
    player.error = null;
    renderList();
  }
  else if (act === "agree") invoke("choose_setting", { id: `terms-${TERMS_VERSION}` }).catch(reportError);
  else if (act === "show") switchTab(el.dataset.id as Tab);
  else if (act === "logout") player.logout();
  else if (act === "spotify") openSpotify(el.dataset.uri);
  else if (act === "page") {
    page = Number(el.dataset.to);
    renderList();
    list.scrollTop = 0;
  }
  else if (act === "device") player.transferTo(el.dataset.id!);
  else if (act === "recent") player.playRecent(Number(i));
  else if (act === "retry") {
    if (tab === "devices") player.loadDevices();
    else if (tab === "recent") player.loadRecent(true);
    else if (tab === "library" && openPlaylist) {
      if (player.moreTracksFailed(openPlaylist)) player.loadMoreTracks(openPlaylist);
      else player.loadPlaylistTracks(openPlaylist);
    }
    else if (tab === "library") player.loadPlaylists(true);
    else player.refreshQueue();
  } else if (act === "queue") player.skipToQueueIndex(Number(i));
  else if (act === "open") {
    openPlaylist = pl!;
    playlistPage = page;
    page = 0;
    player.loadPlaylistTracks(openPlaylist);
    renderList();
    list.scrollTop = 0;
  } else if (act === "back") {
    openPlaylist = null;
    page = playlistPage;
    renderList();
    list.scrollTop = 0;
  } else if (act === "play") player.playFromPlaylist(pl!, track!);
});

// Size slider: applied on release, as the slider itself moves with the size.
list.addEventListener("input", (e) => {
  const el = e.target as HTMLInputElement;
  if (el.className === "size-range") el.nextElementSibling!.textContent = `${el.value}%`;
});
list.addEventListener("change", (e) => {
  const el = e.target as HTMLInputElement;
  if (el.className !== "size-range") return;
  movedAt = Date.now();
  invoke("choose_setting", { id: `size-${el.value}` })
    .catch(reportError)
    .then(() => {
      // The screen may allow less than was asked for: show what it became.
      lastListHtml = "";
      renderList();
    });
});

/** Called when the drawer opens: make what it shows fresh. */
let lastDrawerRefresh = 0;
function refreshDrawer() {
  if (player.account !== "in" || Date.now() - lastDrawerRefresh < 5000) return;
  lastDrawerRefresh = Date.now();
  player.refreshQueue();
  player.refreshPlayer(); // shuffle / repeat
  if (tab === "library") player.loadPlaylists();
  if (tab === "recent") player.loadRecent();
  if (tab === "devices") player.loadDevices();
}

const LIKED_ICON = `<svg class="plus" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8"/><path d="M12 8.5v7M8.5 12h7"/></svg>`;
const OPEN_ICON = `<svg viewBox="0 0 24 24"><path d="M10 6H6.5A1.5 1.5 0 0 0 5 7.5v10A1.5 1.5 0 0 0 6.5 19h10a1.5 1.5 0 0 0 1.5-1.5V14M13.5 5H19v5.5M19 5l-8 8"/></svg>`;
/** Link back to Spotify that every song and playlist needs. */
const openLink = (uri?: string | null) =>
  uri ? `<span class="row-open" data-act="spotify" data-uri="${esc(uri)}" title="OPEN SPOTIFY">${OPEN_ICON}</span>` : "";
/** Explicit mark; in South Korea it is "19". */
const EXPLICIT = Intl.DateTimeFormat().resolvedOptions().timeZone === "Asia/Seoul" ? "19" : "E";
const BACK_ICON = `<svg viewBox="0 0 24 24"><path d="M15 5l-7 7 7 7"/></svg>`;
const NOTE_ICON = `<svg viewBox="0 0 24 24"><path d="M9 17.5V6l10-2v11.5"/><circle cx="6.5" cy="17.5" r="2.5"/><circle cx="16.5" cy="15.5" r="2.5"/></svg>`;
const EQ = `<span class="eq"><i></i><i></i><i></i></span>`;
const NEUTRAL_COVER = "linear-gradient(135deg, #3a3a42, #1d1d22)";

/** CSS background for a cover image (whole, never cropped), with a neutral placeholder. */
const coverBg = (url?: string | null) =>
  url ? `center / contain no-repeat url("${url}")` : NEUTRAL_COVER;

function nowAsTrack(): Track {
  const n = player.now;
  return { id: "now", uri: player.currentUri ?? undefined, explicit: player.currentExplicit, title: n.title, artist: n.artist, durationMs: n.durationMs, coverUrl: player.coverUrl };
}

function trackRow(tr: Track, attrs: string, lead: string, current = false) {
  return `<button class="row${current ? " current" : ""}" ${attrs}>
    ${lead}
    <span class="row-cover" style='background:${coverBg(tr.coverUrl)}'></span>
    <span class="row-text">
      <div class="row-title" title="${esc(tr.title)}">${esc(tr.title)}${tr.explicit ? `<span class="explicit">${EXPLICIT}</span>` : ""}</div>
      <div class="row-sub" title="${esc(tr.artist)}">${esc(tr.artist)}</div>
    </span>
    <span class="row-meta">${tr.durationMs ? fmt(tr.durationMs) : ""}</span>
    ${openLink(tr.uri)}
  </button>`;
}

function playlistRow(p: Playlist) {
  const bg = p.liked ? NEUTRAL_COVER : coverBg(p.coverUrl);
  return `<button class="row" data-act="open" data-pl="${p.id}">
    <span class="row-cover" style='background:${bg}'>${p.liked ? LIKED_ICON : ""}</span>
    <span class="row-text">
      <div class="row-title" title="${esc(p.name)}">${esc(p.name)}</div>
      <div class="row-sub" title="${esc(p.subtitle)}">${esc(p.subtitle)}</div>
    </span>
    ${openLink(p.liked ? "spotify:collection" : p.uri)}
  </button>`;
}

const DEVICE_ICONS: Record<string, string> = {
  Computer: `<svg viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="10.5" rx="1.5"/><path d="M2.5 19h19"/></svg>`,
  Smartphone: `<svg viewBox="0 0 24 24"><rect x="7" y="3" width="10" height="18" rx="2.2"/><path d="M11 18h2"/></svg>`,
  Speaker: `<svg viewBox="0 0 24 24"><rect x="6" y="3" width="12" height="18" rx="2.5"/><circle cx="12" cy="14" r="3"/><circle cx="12" cy="7.5" r=".9"/></svg>`,
  TV: `<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="12" rx="1.5"/><path d="M8 20h8"/></svg>`,
};

function deviceRow(d: Device) {
  const icon = DEVICE_ICONS[d.kind] ?? DEVICE_ICONS.Speaker;
  return `<button class="row device${d.active ? " current" : ""}" data-act="${d.active ? "none" : "device"}" data-id="${esc(d.id)}" title="${d.active ? t("正在這台播放", "Playing on this device") : t("改到這台播放", "Play on this device")}">
    <span class="row-cover device-icon">${icon}</span>
    <span class="row-text">
      <div class="row-title">${esc(d.name)}</div>
      <div class="row-sub">${d.active ? t("正在播放", "Now playing") : esc(d.kind)}</div>
    </span>
    ${d.active ? `<span class="row-meta">${EQ}</span>` : ""}
  </button>`;
}

// ------------------------------------------------------------------ settings page (same choices and ids as the tray menu)

interface Settings {
  size: number;
  opacity: number;
  glow: boolean;
  terms: number;
  collapse_delay_ms: number;
  skin: "classic" | "black" | "light" | "cover";
  lang: "auto" | "zh" | "en";
}
let settings: Settings | null = null;
let autostart = false;

function settingsPage(s: Settings) {
  const pick = (id: string, label: string, on: boolean) =>
    `<button class="seg${on ? " on" : ""}" data-act="set" data-id="${id}">${label}</button>`;
  const row = (label: string, body: string, cls = "segs") =>
    `<div class="set-row"><span class="set-label">${label}</span><span class="${cls}">${body}</span></div>`;
  const toggle = (id: string, label: string, on: boolean) =>
    `<button class="set-row set-toggle" data-act="set" data-id="${id}" role="switch" aria-checked="${on}"><span class="set-label">${label}</span><span class="switch${on ? " on" : ""}"></span></button>`;
  const page_ = (id: Tab, label: string) => `<button class="seg" data-act="show" data-id="${id}">${label}</button>`;
  const near = (a: number, b: number) => Math.abs(a - b) < 0.01;
  return [
    row(
      t("皮膚", "Skin"),
      pick("skin-classic", t("經典黑", "Classic"), s.skin === "classic") +
        pick("skin-black", t("純黑", "Black"), s.skin === "black") +
        pick("skin-light", t("淺色", "Light"), s.skin === "light") +
        pick("skin-cover", t("封面色", "Album"), s.skin === "cover"),
    ),
    toggle("glow", t("播放時的光暈", "Glow while playing"), s.glow),
    row(
      t("大小", "Size"),
      `<input class="size-range" type="range" min="70" max="200" step="5" value="${Math.round(s.size * 100)}" tabindex="-1" /><span class="size-num">${Math.round(s.size * 100)}%</span>`,
      "size-pick",
    ),
    row(
      t("不透明度", "Opacity"),
      [100, 90, 80, 70].map((v) => pick(`op-${v}`, `${v}%`, near(s.opacity, v / 100))).join(""),
    ),
    row(
      t("收合延遲（秒）", "Collapse delay (s)"),
      [500, 1000, 1500, 2000, 3000]
        .map((v) => pick(`delay-${v}`, String(v / 1000), s.collapse_delay_ms === v))
        .join(""),
    ),
    row(
      "語言 / Language",
      pick("lang-auto", t("系統", "System"), s.lang === "auto") +
        pick("lang-zh", "中文", s.lang === "zh") +
        pick("lang-en", "English", s.lang === "en"),
    ),
    toggle("autostart", t("開機時自動啟動", "Start with Windows"), autostart),
    row(t("位置", "Position"), pick("reset", t("重置位置", "Reset position"), false)),
    row(t("說明", "About"), page_("terms", t("使用者條款", "Terms")) + page_("privacy", t("隱私權政策", "Privacy policy"))),
    player.account === "in"
      ? row(t("Spotify 帳號", "Spotify account"), `<button class="seg" data-act="logout">${t("中斷連結", "Unlink")}</button>`)
      : "",
  ].join("");
}

/** Raise it when legal/*.md changes in a way people must agree to again. */
const TERMS_VERSION = 1;

function agreeCard() {
  return `<div class="connect">
    <div class="connect-title">${t("開始之前", "Before you start")}</div>
    <div class="connect-sub">${t(
      "Music Island 是獨立的程式，不是 Spotify 的產品。<br>連結後會讀取你的播放狀態、待播清單、歌單、已按讚的歌曲、<br>最近播放和裝置，只用來顯示和控制，不會傳給別人。<br>你隨時可以在設定頁中斷連結並刪除資料。",
      "Music Island is independent and not a Spotify product.<br>Once linked it reads your playback, queue, playlists, liked<br>and recent songs and devices, only to show and control them.<br>You can unlink and delete the data in the settings at any time.",
    )}</div>
    <div class="legal-links"><button class="link" data-act="show" data-id="terms">${t("使用者條款", "End-user agreement")}</button><button class="link" data-act="show" data-id="privacy">${t("隱私權政策", "Privacy policy")}</button></div>
    <button class="connect-btn" data-act="agree">${t("我同意", "I agree")}</button>
  </div>`;
}

/** Enough Markdown for legal/*.md. */
function legalPage(md: string) {
  const blocks = md.replace(/\r\n/g, "\n").trim().split(/\n\n+/);
  const html = blocks.map((b) =>
    b.startsWith("#")
      ? `<h3>${esc(b.replace(/^#+ /, ""))}</h3>`
      : b.startsWith("- ")
        ? `<ul>${b.split("\n").map((l) => `<li>${esc(l.slice(2))}</li>`).join("")}</ul>`
        : `<p>${esc(b)}</p>`,
  );
  const back = settings && settings.terms >= TERMS_VERSION ? "settings" : "queue";
  return `<button class="back" data-act="show" data-id="${back}">${BACK_ICON}${t("返回", "Back")}</button><div class="legal">${html.join("")}</div>`;
}

/** Must match REDIRECT_URI in spotify.rs. */
const REDIRECT_URI = "http://127.0.0.1:43821/callback";
const DASHBOARD = "https://developer.spotify.com/dashboard";
let uriCopied = false;
let changingId = false;

function setupCard() {
  return `<div class="connect setup">
    <div class="connect-title">${t("先設定你的 Spotify Client ID", "First, set your Spotify Client ID")}</div>
    <div class="connect-sub">${t("每個人要用自己的，免費申請，只需要做一次", "Everyone uses their own. It is free and only needed once")}</div>
    <div class="step"><b>1</b><span>${t("登入開發者後台，按 Create app", "Sign in to the dashboard, click Create app")}</span><button class="step-btn" data-act="dashboard">${t("開啟網頁", "Open")}</button></div>
    <div class="step"><b>2</b><span>${t("Redirect URI 貼上這個網址，並勾選 Web API", "Paste this URL as Redirect URI, tick Web API")}</span><button class="step-btn" data-act="copy-uri">${uriCopied ? t("已複製", "Copied") : t("複製網址", "Copy URL")}</button></div>
    <div class="step"><b>3</b><span>${t("複製 App 的 Client ID，再按這裡", "Copy the Client ID of the app, then click here")}</span><button class="step-btn main" data-act="paste-id">${t("貼上", "Paste")}</button></div>
    ${player.error ? `<div class="connect-err">${esc(player.error)}</div>` : ""}
    ${player.clientId ? `<button class="link" data-act="keep-id">${t("返回", "Back")}</button>` : ""}
  </div>`;
}

function connectCard() {
  if (!settings) return note(t("載入中…", "Loading…"));
  if (settings.terms < TERMS_VERSION) return agreeCard();
  if (!player.clientId || changingId) return setupCard();
  const connecting = player.account === "connecting";
  return `<div class="connect">
    <div class="connect-icon">${NOTE_ICON}</div>
    <div class="connect-title">${t("連結你的 Spotify 帳號", "Link your Spotify account")}</div>
    <div class="connect-sub">${
      connecting ? t("請在瀏覽器裡登入並按「同意」…", "Sign in and agree in your browser…") : t("顯示待播清單、歌單、已按讚歌曲，<br>也能用滾輪調音量", "See your queue, playlists and liked songs,<br>and change the volume with the wheel")
    }</div>
    ${
      connecting
        ? `<button class="link" data-act="cancel-login">${t("取消", "Cancel")}</button>`
        : `<button class="connect-btn" data-act="login">${t("連結 Spotify", "Link Spotify")}</button>
           <button class="link" data-act="change-id">${t("更換 Client ID", "Change Client ID")}</button>`
    }
    ${player.error ? `<div class="connect-err">${esc(player.error)}</div>` : ""}
  </div>`;
}

const note = (text: string, retry = false) =>
  `<div class="empty">${text}${retry ? `<br><button class="link" data-act="retry">${t("重試", "Retry")}</button>` : ""}</div>`;

/** Replace the list only when it really changed: swapping the rows between
 *  press and release would swallow the click. */
let lastListHtml = "";
function setListHtml(html: string) {
  if (html === lastListHtml) return;
  lastListHtml = html;
  list.innerHTML = html;
}

function renderList() {
  island.classList.toggle("needs-login", player.account === "out" || player.account === "connecting");
  if (tab === "settings") {
    setListHtml(settings ? settingsPage(settings) : note(t("載入中…", "Loading…")));
    return;
  }
  if (tab === "terms" || tab === "privacy") {
    setListHtml(legalPage(tab === "terms" ? t(termsZh, termsEn) : t(privacyZh, privacyEn)));
    return;
  }
  if (player.account === "out" || player.account === "connecting") {
    setListHtml(connectCard());
    return;
  }

  let html = player.error
    ? `<div class="banner">${esc(player.error)}${
        player.needsRelogin ? ` <button class="link" data-act="login">${t("重新連結", "Link again")}</button>` : ""
      }</div>`
    : "";
  if (tab === "devices") {
    html += `<div class="section-label">${t("播放裝置", "Devices")}</div>`;
    if (player.deviceNote && !player.error) html += `<div class="banner">${esc(player.deviceNote)}</div>`;
    const ds = player.devices;
    html += ds && ds.length
      ? ds.map(deviceRow).join("") +
        (ds.length === 1 ? note(t("只有這一台？在手機或音箱上打開 Spotify，<br>就會出現在這裡", "Only this one? Open Spotify on your phone<br>or speaker and it will show up here")) : "")
      : ds
        ? note(t("找不到裝置，請先在手機或電腦上打開 Spotify", "No devices found. Open Spotify on your phone or computer"))
        : player.loading.has("devices")
          ? note(t("尋找裝置中…", "Looking for devices…"))
          : note(t("無法取得裝置清單", "Cannot load devices"), true);
  } else if (tab === "recent") {
    html += `<div class="section-label">${t("最近播放", "Recently played")}</div>`;
    const rs = player.recent;
    html += rs && rs.length
      ? rs
          .map((tr, i) => {
            const current = tr.id === player.currentId;
            const lead = `<span class="row-index">${current ? EQ : i + 1}</span>`;
            return trackRow(tr, `data-act="recent" data-i="${i}" title="${t("從這首開始播", "Play from here")}"`, lead, current);
          })
          .join("")
      : rs
        ? note(t("還沒有播放紀錄", "Nothing played yet"))
        : player.loading.has("recent")
          ? note(t("載入中…", "Loading…"))
          : note(t("無法載入最近播放", "Cannot load recently played"), true);
  } else if (tab === "queue") {
    if (player.now.present) {
      html += `<div class="section-label">${t("正在播放", "Now playing")}</div>`;
      html += trackRow(nowAsTrack(), `data-act="none"`, `<span class="row-index">${EQ}</span>`, true);
    }
    html += `<div class="section-label">${t("接下來", "Next up")}</div>`;
    html += player.queue.length
      ? player.queue
          .slice(0, PAGE)
          .map((tr, i) => trackRow(tr, `data-act="queue" data-i="${i}" title="${t("跳到這首", "Skip to this song")}"`, `<span class="row-index">${i + 1}</span>`))
          .join("")
      : note(player.account === "unknown" ? t("載入中…", "Loading…") : t("待播清單是空的", "The queue is empty"));
  } else if (!openPlaylist) {
    const pls = player.playlists;
    html += pls
      ? pls.slice(page * PAGE, (page + 1) * PAGE).map(playlistRow).join("") + pager(pls.length, false)
      : player.loading.has("playlists")
        ? note(t("載入歌單中…", "Loading playlists…"))
        : note(t("無法載入歌單", "Cannot load playlists"), true);
  } else {
    const p = player.playlists?.find((x) => x.id === openPlaylist);
    const tracks = player.playlistTracks(openPlaylist);
    html += `<button class="back" data-act="back">${BACK_ICON}${esc(p?.name ?? "")}</button>`;
    if (tracks && tracks.length) {
      const from = page * PAGE;
      html += tracks
        .slice(from, from + PAGE)
        .map((tr, k) => {
          const i = from + k;
          const current = tr.id === player.currentId;
          const lead = `<span class="row-index">${current ? EQ : i + 1}</span>`;
          return trackRow(tr, `data-act="play" data-pl="${openPlaylist}" data-track="${tr.id}" title="${t("從這首開始播", "Play from here")}"`, lead, current);
        })
        .join("");
      if (player.moreTracksFailed(openPlaylist)) html += note(t("無法載入更多歌曲", "Cannot load more songs"), true);
      else if (from >= tracks.length) html += note(t("載入中…", "Loading…"));
      html += pager(tracks.length, player.hasMoreTracks(openPlaylist));
    } else if (tracks) {
      html += note(t("這個歌單是空的", "This playlist is empty"));
    } else {
      html += player.loading.has(openPlaylist) ? note(t("載入中…", "Loading…")) : note(t("無法載入這個歌單", "Cannot load this playlist"), true);
    }
  }
  setListHtml(html);
  maybeLoadMore();
}

/** "‹ 21 – 40 ›" under a list with more than one page. */
function pager(loaded: number, more: boolean) {
  const end = Math.min((page + 1) * PAGE, loaded);
  const next = loaded > (page + 1) * PAGE || more;
  if (!page && !next) return "";
  const go = (to: number, label: string, title: string, on: boolean) =>
    `<button class="seg" data-act="page" data-to="${to}" title="${title}" ${on ? "" : "disabled"}>${label}</button>`;
  return `<div class="pager">${go(page - 1, "‹", t("上一頁", "Previous page"), page > 0)}<span>${page * PAGE + 1} – ${Math.max(end, page * PAGE + 1)}</span>${go(page + 1, "›", t("下一頁", "Next page"), next)}</div>`;
}

/** The page on show is not fully loaded yet: fetch more of the playlist. */
function maybeLoadMore() {
  if (tab !== "library" || !openPlaylist || !player.hasMoreTracks(openPlaylist)) return;
  if (player.moreTracksFailed(openPlaylist)) return;
  if ((player.playlistTracks(openPlaylist)?.length ?? 0) < (page + 1) * PAGE) player.loadMoreTracks(openPlaylist);
}

// ------------------------------------------------------------------ now playing

const explicitEl = $("explicit");
explicitEl.textContent = EXPLICIT;
const nextLabel = document.querySelector<HTMLElement>(".next-label")!;
let accentFor: string | null = null;

function renderNowPlaying() {
  const n = player.now;
  island.classList.toggle("absent", !n.present);
  island.classList.toggle("paused", !n.playing);

  if (!n.present) {
    titleEl.textContent = t("Spotify 沒有在播放", "Spotify is not playing");
    artistEl.textContent = "";
    nextLabel.textContent = "";
    nextEl.textContent = t("打開 Spotify 播一首歌吧", "Open Spotify and play a song");
  } else {
    titleEl.textContent = n.title || "—";
    artistEl.textContent = n.artist;
    const upNext = player.queue[0];
    if (upNext) {
      nextLabel.textContent = t("Next：", "Next: ");
      nextEl.textContent = `${upNext.title} · ${upNext.artist}`;
    } else {
      // Until the Web API is connected the queue is unknown; show the album.
      nextLabel.textContent = n.album ? t("專輯：", "Album: ") : "";
      nextEl.textContent = n.album;
    }
  }

  for (const el of [titleEl, artistEl, nextEl]) el.title = el.textContent ?? "";
  explicitEl.hidden = !(n.present && player.currentExplicit);
  // Unlinked or without Premium: play / pause only.
  island.classList.toggle("basic", !player.full);

  cover.style.background = coverBg(player.coverUrl);
  cover.classList.toggle("empty", !player.coverUrl);
  btnPrev.disabled = !n.canPrev;
  btnNext.disabled = !n.canNext;
  btnPlay.disabled = !n.present;
  progress.classList.toggle("locked", !player.canSeek);

  if (player.coverUrl !== accentFor) {
    accentFor = player.coverUrl;
    applyAccent(player.coverUrl);
  }
}

/** Tint the progress bar etc. with the album art's dominant colour. The
 *  "light" skin needs darker shades to stay readable; the "cover" skin also
 *  takes its background from here. */
function applyAccent(url: string | null) {
  const root = document.documentElement.style;
  const light = document.documentElement.dataset.skin === "light";
  const set = (a: string, b: string, h = 240, bgSat = 10) => {
    root.setProperty("--accent", a);
    root.setProperty("--accent-2", b);
    root.setProperty("--cover-bg", `hsl(${h} ${bgSat}% 13%)`);
    root.setProperty("--cover-menu", `hsl(${h} ${bgSat}% 18%)`);
  };
  if (!url) return light ? set("hsl(262 60% 42%)", "hsl(290 55% 50%)") : set("hsl(262 85% 74%)", "hsl(290 60% 56%)");
  const img = new Image();
  img.onload = () => {
    if (url !== accentFor) return;
    const [h, s] = dominantHue(img);
    if (s < 0.18) {
      // greyscale art
      if (light) set("hsl(0 0% 28%)", "hsl(0 0% 52%)", 0, 0);
      else set("hsl(0 0% 88%)", "hsl(0 0% 58%)", 0, 0);
    } else {
      const sat = Math.round(Math.min(90, Math.max(55, s * 100)));
      const h2 = (h + 18) % 360;
      const bgSat = Math.min(sat, 50);
      if (light) set(`hsl(${h} ${sat}% 34%)`, `hsl(${h2} ${sat}% 48%)`, h, bgSat);
      else set(`hsl(${h} ${sat}% 66%)`, `hsl(${h2} ${sat}% 46%)`, h, bgSat);
    }
  };
  img.src = url;
}

function dominantHue(img: HTMLImageElement): [number, number] {
  const N = 24;
  const c = document.createElement("canvas");
  c.width = c.height = N;
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  ctx.drawImage(img, 0, 0, N, N);
  const px = ctx.getImageData(0, 0, N, N).data;
  const bins = new Array(24).fill(0);
  const satSum = new Array(24).fill(0);
  for (let i = 0; i < px.length; i += 4) {
    const r = px[i] / 255, g = px[i + 1] / 255, b = px[i + 2] / 255;
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    const l = (max + min) / 2;
    const d = max - min;
    if (d < 0.06) continue;
    const s = d / (1 - Math.abs(2 * l - 1));
    let h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
    h = (h * 60 + 360) % 360;
    // Prefer vivid, mid-light pixels.
    const w = s * (1 - Math.abs(l - 0.5) * 1.6);
    if (w <= 0) continue;
    const bin = Math.floor(h / 15);
    bins[bin] += w;
    satSum[bin] += s * w;
  }
  let best = 0;
  for (let i = 1; i < bins.length; i++) if (bins[i] > bins[best]) best = i;
  const total = bins.reduce((a, b) => a + b, 0);
  if (total < 2) return [0, 0];
  return [best * 15 + 7, satSum[best] / bins[best]];
}

let lastSec = -1;
let lastP = "";
/** Progress repaint interval while nobody is scrubbing (ms). The bar moves a
 *  pixel or so per step, so repainting every display frame is wasted work. */
const FRAME_MS = 100;

function frame() {
  if (seeking) requestAnimationFrame(frame);
  else window.setTimeout(frame, FRAME_MS);
  // Nothing to see behind a fullscreen app or past the screen edge.
  if (suppressed || (hidden && dock)) return;
  const dur = player.durationMs;
  const pos = seeking ? seekPos : player.position();
  const p = (dur ? Math.min(1, pos / dur) : 0).toFixed(4);
  if (p !== lastP) {
    lastP = p;
    progress.style.setProperty("--p", p);
    island.style.setProperty("--p", p); // the mini dot's ring
  }
  const sec = Math.floor(pos / 1000);
  if (sec !== lastSec || seeking) {
    lastSec = sec;
    timeEl.textContent = !dur ? "" : seeking ? `${fmt(pos)} / ${fmt(dur)}` : `-${fmt(dur - pos)}`;
  }
}

// ------------------------------------------------------------------ glow

/** Moved by a timer instead of CSS animations: those make WebView2 compose at
 *  the full refresh rate of the screen (over half a CPU core at 160 Hz), even
 *  with steps(). The rhythm is fixed and must stay independent of the music:
 *  Spotify's policy forbids syncing visuals to songs and analysing them. */
const MOTION_MS = 50;
const BREATH_MS = 3600;
const glowRim = $("glow-rim");
const glowCore = $("glow-core");
/** The drifting lights: [element, speed, start]. */
const flows = [...glowCore.children].map(
  (el, i) => [el as HTMLElement, [0.35, 0.27, 0.43][i], i * 2] as const,
);
let breath = 0; // 0 – 1
let motionAt = 0;

function motion() {
  const now = performance.now();
  const dt = Math.min(now - motionAt, 4 * MOTION_MS);
  motionAt = now;
  // The dot has its progress ring, so only the bar and the drawer glow.
  const glowing = player.now.present && player.now.playing && !hidden && !!settings?.glow;
  const moving = glowing && !suppressed;
  glowCore.style.opacity = glowing && !open ? "0.7" : "";
  if (!glowing) glowRim.style.opacity = "";
  else if (moving) {
    breath = (breath + dt / BREATH_MS) % 1;
    glowRim.style.opacity = (0.675 - 0.325 * Math.cos(breath * 2 * Math.PI)).toFixed(2);
    if (!open) {
      const s = now / 1000;
      for (const [el, speed, start] of flows) {
        const x = 69 * Math.sin(s * speed + start);
        const y = 10 * Math.cos(s * speed * 1.6 + start);
        el.style.transform = `translate(${x.toFixed(1)}%, ${y.toFixed(1)}%)`;
      }
    }
  }
  window.setTimeout(motion, moving ? MOTION_MS : 250);
}

// ------------------------------------------------------------------ Spotify logo and links

/** Official, unchanged logo files; white on dark skins, black on light. */
const logos = import.meta.glob<string>("./assets/spotify/*.svg", { eager: true, query: "?url", import: "default" });
function showLogos() {
  const tone = document.documentElement.dataset.skin === "light" ? "black" : "white";
  const logo = logos[`./assets/spotify/logo-${tone}.svg`];
  const icon = logos[`./assets/spotify/icon-${tone}.svg`];
  document.querySelector(".spotify-logo")!.innerHTML = logo ? `<img src="${logo}" alt="Spotify" />` : "";
  $("bar-spotify").innerHTML = icon ? `<img src="${icon}" alt="Spotify" />` : "";
}
$("bar-spotify").addEventListener("click", () => openSpotify(player.currentUri));
$("by-spotify").addEventListener("click", () => openSpotify(player.currentUri));

// ------------------------------------------------------------------ peek on track change

/** How long a hidden island shows itself when the song changes. */
const PEEK_MS = 3200;
let peekTimer = 0;
/** A fullscreen app is in front: the window is hidden, so no peeking. */
let suppressed = false;
let lastTrackKey: string | null = null;

/** Slide out for a moment to show the new song, then go back. */
function peek() {
  if (!hidden || suppressed || dragging) return;
  log("peek");
  reveal();
  clearTimeout(peekTimer);
  peekTimer = window.setTimeout(() => {
    if (!hovering) goIdle();
  }, PEEK_MS);
}

player.onChange(() => {
  log(`now-playing "${player.now.title}" playing=${player.now.playing} dur=${player.durationMs} pos=${Math.round(player.position())} cover=${player.coverUrl ? player.coverUrl.length : 0}`);
  renderNowPlaying();
  renderList();
  renderTools();
  const n = player.now;
  const key = n.present && n.title ? `${n.title}\u001f${n.artist}` : null;
  // Not on the very first track we see (that is just start-up).
  if (key && lastTrackKey !== null && key !== lastTrackKey) peek();
  if (key) lastTrackKey = key;
});

// ------------------------------------------------------------------ boot

const reportError = (what: unknown) => {
  const msg = what instanceof Error ? (what.stack ?? String(what)) : String(what);
  invoke("log_error", { msg }).catch(() => {});
};
window.addEventListener("error", (e) => reportError(e.error ?? e.message));
window.addEventListener("unhandledrejection", (e) => reportError(e.reason));

async function boot() {
  applyCssVars(document.documentElement);
  if (!import.meta.env.DEV) window.addEventListener("contextmenu", (e) => e.preventDefault());

  renderNowPlaying();
  renderList();
  requestAnimationFrame(frame);
  motion();
  showLogos();
  await player.start();

  await listen<boolean>("hover", (e) => onHover(e.payload));
  await listen<boolean>("hover-intent", (e) => onHoverIntent(e.payload));
  // Tray settings: size is handled natively (window + zoom); the page does
  // opacity, glow, collapse delay, and skin.
  const applySettings = (s: Settings) => {
    settings = s;
    renderList(); // settings page, or the agreement before linking
    document.documentElement.style.setProperty("--island-opacity", String(s.opacity));
    collapseDelayMs = s.collapse_delay_ms;
    if (document.documentElement.dataset.skin !== s.skin) {
      document.documentElement.dataset.skin = s.skin;
      showLogos();
      applyAccent(player.coverUrl); // the shades depend on the skin
    }
  };
  const applyLanguage = (lang: Language) => {
    setLanguage(lang);
    renderPinTitle();
    player.languageChanged(); // re-renders everything else
  };
  await invoke<Language>("get_language").then(applyLanguage, () => {});
  await listen<Language>("language", (e) => applyLanguage(e.payload));

  invoke<Settings>("get_settings").then(applySettings, () => {});
  await listen<Settings>("settings", (e) => applySettings(e.payload));
  const applyAutostart = (on: boolean) => {
    autostart = on;
    if (tab === "settings") renderList();
  };
  invoke<boolean>("get_autostart").then(applyAutostart, () => {});
  await listen<boolean>("autostart", (e) => applyAutostart(e.payload));

  await listen<boolean>("fullscreen", (e) => {
    suppressed = e.payload;
    document.body.classList.toggle("suppressed", suppressed);
    log(`fullscreen ${suppressed}`);
    if (suppressed) clearTimeout(peekTimer);
  });
  await listen<Placement>("drag-end", (e) => {
    dragging = false;
    window.setTimeout(() => {
      justDragged = false;
    }, 50);
    island.classList.remove("dragging");
    closeMenu();
    const stayDot = dotDrag && !e.payload.dock;
    dotDrag = false;
    if (stayDot) {
      setPlacement(e.payload);
      return;
    }
    if (hidden) {
      // "Reset position" while hidden, or a dot dropped at an edge: come back first.
      hidden = false;
      clearTimeout(hideTimer);
      clearHidden();
      setShape(barRect, BAR_H / 2);
    }
    setPlacement(e.payload);
    if (open) {
      restoreShape(); // the drawer may open the other way now
      fitDrawer();
    } else sendHit(visibleHit());
    log(`placed dock=${dock} gap=${gap} up=${up}`);
    if (!hovering) scheduleIdle();
  });

  const p = await invoke<Placement>("init_layout", { bar: barRect, hit: barRect });
  setPlacement(p);
  sendHit(visibleHit());
  requestAnimationFrame(() => island.classList.add("ready"));
  // Show it briefly on launch, then tuck it away if nobody is pointing at it.
  window.setTimeout(() => {
    if (!hovering) goIdle();
  }, 1500);
}

boot();
