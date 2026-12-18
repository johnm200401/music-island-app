//! Music Island — window shell.
//!
//! The window is a fixed-size transparent canvas big enough for the fully
//! expanded island in either direction. The island itself is drawn and
//! animated purely in CSS; this side only:
//!   * polls the global cursor and toggles click-through so that everything
//!     outside the island's current "hit rect" passes clicks to the desktop,
//!   * moves the window while the album cover is dragged, then snaps it
//!     softly to the work-area edges,
//!   * tells the frontend whether the drawer should open upward or downward.

mod lang;
mod log;
mod smtc;
mod spotify;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewWindow,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::TrayIconBuilder,
};
use tauri_plugin_autostart::ManagerExt;

/// Rectangle in CSS pixels, relative to the window's top-left corner.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

// ---------------------------------------------------------------- size (zoom)

/// Window size in CSS px (must match layout.ts / tauri.conf.json).
const WIN_W: f64 = 460.0;
const WIN_H: f64 = 776.0;
/// Height of the open drawer without the bar (must match layout.ts).
const DRAWER_H: f64 = 340.0;

/// The "size" setting: the webview is zoomed by this and the window grows
/// with it, so the page keeps laying out a 460×776 CSS-px canvas.
static ZOOM_BITS: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000); // 1.0
/// Hover-leave dwell before the island collapses/hides (ms).
static COLLAPSE_DWELL_MS: AtomicU64 = AtomicU64::new(500);

fn zoom() -> f64 {
    f64::from_bits(ZOOM_BITS.load(Ordering::Relaxed))
}

/// Physical pixels per CSS pixel of the page (DPI scale × size setting).
fn css_scale(win: &WebviewWindow) -> f64 {
    win.scale_factor().unwrap_or(1.0) * zoom()
}

// ---------------------------------------------------------------- settings

/// Colors only; the palettes live in styles.css (`data-skin`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Skin {
    #[default]
    Classic,
    Black,
    Light,
    Cover,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// 0.7 – 2.0 (see `fitting_size`)
    size: f64,
    /// Island opacity, 0.7 – 1.0.
    opacity: f64,
    /// Glow while music plays.
    glow: bool,
    /// Hover-leave dwell before collapsing/hiding (ms).
    collapse_delay_ms: u64,
    /// Start-with-Windows was switched on once by default; from then on the
    /// tray item decides.
    autostart_defaulted: bool,
    /// Version of the terms and privacy policy the user agreed to (0 = none).
    terms: u32,
    skin: Skin,
    lang: lang::Lang,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { size: 1.0, opacity: 1.0, glow: true, terms: 0, collapse_delay_ms: 500, autostart_defaulted: false, skin: Skin::Classic, lang: lang::Lang::Auto }
    }
}

fn settings_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("settings.json"))
}

fn load_settings(app: &AppHandle) -> Settings {
    settings_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(app: &AppHandle, s: &Settings) {
    if let Some(p) = settings_path(app) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::to_string_pretty(s).unwrap_or_default());
    }
}

type SharedSettings = Arc<Mutex<Settings>>;

/// Installed copy, as opposed to a dev / test build run from `target`
/// (which must not register itself to start with Windows).
fn is_installed_build() -> bool {
    !cfg!(debug_assertions)
        && std::env::current_exe().is_ok_and(|p| !p.components().any(|c| c.as_os_str() == "target"))
}

// ---------------------------------------------------------------- remembered position

/// Center of the bar in physical screen pixels (`position.json`).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct SavedPosition {
    cx: f64,
    cy: f64,
}

fn position_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("position.json"))
}

fn save_position(win: &WebviewWindow, bar: Rect) {
    let (Ok(pos), Some(path)) = (win.outer_position(), position_path(win.app_handle())) else { return };
    let (x, y, w, h) = bar_on_screen(win, bar, pos.x as f64, pos.y as f64);
    let saved = SavedPosition { cx: x + w / 2.0, cy: y + h / 2.0 };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(path, serde_json::to_string(&saved).unwrap_or_default()) {
        log::write(&format!("[app] cannot save the position: {e}"));
    }
}

/// Put the bar back where it was last left. False if nothing usable was
/// saved, or the monitor it was on is gone.
fn restore_position(win: &WebviewWindow, bar: Rect) -> bool {
    let Some(saved) = position_path(win.app_handle())
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<SavedPosition>(&s).ok())
    else {
        return false;
    };
    let on_screen = win.available_monitors().unwrap_or_default().iter().any(|m| {
        let (p, s) = (m.position(), m.size());
        saved.cx >= p.x as f64
            && saved.cx < p.x as f64 + s.width as f64
            && saved.cy >= p.y as f64
            && saved.cy < p.y as f64 + s.height as f64
    });
    if !on_screen {
        return false;
    }
    let Some(wa) = work_area_at(win, saved.cx, saved.cy) else { return false };
    let s = wa.scale * zoom();
    let (bw, bh) = (bar.w * s, bar.h * s);
    // Keep it fully inside, in case the resolution or taskbar changed.
    let x = (saved.cx - bw / 2.0).min(wa.x + wa.w - bw).max(wa.x);
    let y = (saved.cy - bh / 2.0).min(wa.y + wa.h - bh).max(wa.y);
    let target = PhysicalPosition::new((x - bar.x * s).round() as i32, (y - bar.y * s).round() as i32);
    // Twice: entering a monitor with other scaling resizes the window.
    let _ = win.set_position(target);
    let _ = win.set_position(target);
    if let Some((nx, ny)) = snapped_position(win, bar) {
        let _ = win.set_position(PhysicalPosition::new(nx.round() as i32, ny.round() as i32));
    }
    true
}

type Choose = Arc<dyn Fn(&AppHandle, &str) + Send + Sync>;
struct Chooser(Choose);

/// Pick a setting by its tray menu id ("size-m", "skin-light", "glow"…).
#[tauri::command]
fn choose_setting(app: AppHandle, chooser: State<Chooser>, id: String) {
    const PREFIXES: [&str; 6] = ["terms-", "size-", "op-", "skin-", "lang-", "delay-"];
    if PREFIXES.iter().any(|p| id.starts_with(p)) || matches!(id.as_str(), "glow" | "autostart" | "reset") {
        (chooser.0)(&app, &id);
    }
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn get_settings(settings: State<SharedSettings>) -> Settings {
    *settings.lock().unwrap()
}

/// Resize the window and zoom the page for a new size setting, keeping the
/// bar where it was (same center, same docked edge).
/// Limit a size to what the settings allow and to what lets the open drawer
/// fit on the bar's screen.
fn fitting_size(win: &WebviewWindow, bar: Rect, size: f64) -> f64 {
    let size = size.clamp(0.7, 2.0);
    let Ok(pos) = win.outer_position() else { return size };
    let (bx, by, bw, bh) = bar_on_screen(win, bar, pos.x as f64, pos.y as f64);
    let Some(wa) = work_area_at(win, bx + bw / 2.0, by + bh / 2.0) else { return size };
    let max = (wa.h / (bar.h + DRAWER_H)).min(wa.w / (bar.w + 2.0 * SNAP_GAP_X)) / wa.scale;
    if size <= max { size } else { ((max * 20.0).floor() / 20.0).max(0.7) }
}

/// Only one thread at a time may move the window step by step.
static MOVING: Mutex<()> = Mutex::new(());

/// The drawer opened (or changed while open) / closed: move the window just
/// enough to keep the drawer on the screen, and back again afterwards.
#[tauri::command]
fn fit_drawer(window: WebviewWindow, state: State<SharedState>, open: bool, up: bool) {
    let shared = state.inner().clone();
    thread::spawn(move || {
        let _moving = MOVING.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(pos) = window.outer_position() else { return };
        let (x, y) = (pos.x as f64, pos.y as f64);
        let dy = {
            let (bar, dragging, shift) = {
                let s = shared.lock().unwrap();
                (s.bar, s.dragging, s.shift)
            };
            if dragging {
                return;
            }
            if open {
                let (bx, by, bw, bh) = bar_on_screen(&window, bar, x, y);
                let Some(wa) = work_area_at(&window, bx + bw / 2.0, by + bh / 2.0) else { return };
                let drawer = DRAWER_H * css_scale(&window);
                if up { (wa.y - (by - drawer)).max(0.0) } else { (wa.y + wa.h - (by + bh + drawer)).min(0.0) }.round()
            } else {
                -shift
            }
        };
        if dy != 0.0 {
            shared.lock().unwrap().shift += dy;
            glide_to(&window, x, y + dy);
        }
    });
}

fn apply_size(win: &WebviewWindow, shared: &SharedState, size: f64) {
    // Back to where the bar belongs; the page asks for a new fit afterwards.
    let shift = std::mem::take(&mut shared.lock().unwrap().shift);
    if let (true, Ok(pos)) = (shift != 0.0, win.outer_position()) {
        let _ = win.set_position(PhysicalPosition::new(pos.x, pos.y - shift as i32));
    }
    let (bar, region) = {
        let s = shared.lock().unwrap();
        (s.bar, s.region)
    };
    let Ok(pos) = win.outer_position() else { return };
    let (bx, by, bw, bh) = bar_on_screen(win, bar, pos.x as f64, pos.y as f64);
    let keep_bottom = placement(win, bar).dock == Some("bottom");

    ZOOM_BITS.store(size.to_bits(), Ordering::Relaxed);
    let _ = win.set_size(LogicalSize::new(WIN_W * size, WIN_H * size));
    let _ = win.set_zoom(size);

    let s = css_scale(win);
    let (nw, nh) = (bar.w * s, bar.h * s);
    let nx = bx + bw / 2.0 - nw / 2.0;
    let ny = if keep_bottom { by + bh - nh } else { by };
    let _ = win.set_position(PhysicalPosition::new(
        (nx - bar.x * s).round() as i32,
        (ny - bar.y * s).round() as i32,
    ));
    if let Some((rect, radius)) = region {
        apply_region(win, rect, radius);
    }
}

#[derive(Default)]
struct Shared {
    /// Area that should receive the mouse (collapsed bar or expanded island).
    hit: Rect,
    /// The collapsed bar; used for snapping and for the up/down decision.
    bar: Rect,
    /// Window is being dragged by the cover.
    dragging: bool,
    /// How far the window was moved up / down (physical px) so that the open
    /// drawer fits on the screen; undone when it closes.
    shift: f64,
    /// Window region (logical px + corner radius): the only part of the
    /// window that exists for the mouse. Everything else clicks through.
    region: Option<(Rect, f64)>,
    inside: bool,
}

type SharedState = Arc<Mutex<Shared>>;

/// Gap kept between the bar and the top/bottom work-area edge after
/// snapping (logical px; 0 = flush against the edge).
const SNAP_GAP_Y: f64 = 0.0;
/// Left/right keep a little room: the open drawer is 10 px wider per side
/// than the bar (EXP_W - BAR_W in layout.ts) and must stay on screen.
const SNAP_GAP_X: f64 = 10.0;
/// Distance at which the bar gets pulled to an edge / the center (logical px).
const SNAP_RANGE: f64 = 36.0;

// ---------------------------------------------------------------- win32 bits

#[cfg(windows)]
fn cursor_pos() -> Option<(f64, f64)> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes into the POINT we own.
    let ok = unsafe { GetCursorPos(&mut p) };
    (ok != 0).then(|| (p.x as f64, p.y as f64))
}

#[cfg(windows)]
fn left_button_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    // SAFETY: plain query of the async key state.
    (unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } as u16 & 0x8000) != 0
}

/// Click-through by shaping the window: the window region is set to the
/// island's rounded rect, so clicks outside it fall to whatever is behind.
///
/// (Tauri's `set_ignore_cursor_events` adds WS_EX_LAYERED on Windows, which
/// freezes a transparent WebView2 on its last frame — the island would look
/// stuck open. A region never touches the window's composition mode.)
///
/// Must run on the window's own (main) thread.
#[cfg(windows)]
fn apply_region(win: &WebviewWindow, rect: Rect, radius: f64) {
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    let Ok(hwnd) = win.hwnd() else { return };
    let s = css_scale(win);
    // A hair larger than the CSS shape so its anti-aliased edge isn't cut.
    const PAD: f64 = 2.0;
    let x1 = ((rect.x - PAD) * s).floor() as i32;
    let y1 = ((rect.y - PAD) * s).floor() as i32;
    let x2 = ((rect.x + rect.w + PAD) * s).ceil() as i32 + 1;
    let y2 = ((rect.y + rect.h + PAD) * s).ceil() as i32 + 1;
    let d = (((radius + PAD) * 2.0) * s).round() as i32;
    // SAFETY: the region handle is handed to the system by SetWindowRgn
    // (which then owns it); hwnd is our live window.
    unsafe {
        let rgn = CreateRoundRectRgn(x1, y1, x2, y2, d, d);
        if !rgn.is_null() {
            SetWindowRgn(hwnd.0 as _, rgn, 1);
        }
    }
}

#[cfg(not(windows))]
fn apply_region(_win: &WebviewWindow, _rect: Rect, _radius: f64) {}

#[cfg(not(windows))]
fn cursor_pos() -> Option<(f64, f64)> {
    None
}

#[cfg(not(windows))]
fn left_button_down() -> bool {
    false
}

// ---------------------------------------------------------------- geometry

struct WorkArea {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    scale: f64,
}

/// Work area (physical px) of the monitor containing the given physical point,
/// falling back to the primary monitor.
fn work_area_at(win: &WebviewWindow, px: f64, py: f64) -> Option<WorkArea> {
    let monitors = win.available_monitors().ok()?;
    let mon = monitors
        .iter()
        .find(|m| {
            let p = m.position();
            let s = m.size();
            px >= p.x as f64
                && px < p.x as f64 + s.width as f64
                && py >= p.y as f64
                && py < p.y as f64 + s.height as f64
        })
        .cloned()
        .or_else(|| win.primary_monitor().ok().flatten())?;
    let wa = mon.work_area();
    Some(WorkArea {
        x: wa.position.x as f64,
        y: wa.position.y as f64,
        w: wa.size.width as f64,
        h: wa.size.height as f64,
        scale: mon.scale_factor(),
    })
}

/// Bar rect in physical screen pixels for a given window position.
fn bar_on_screen(win: &WebviewWindow, bar: Rect, wx: f64, wy: f64) -> (f64, f64, f64, f64) {
    let s = css_scale(win);
    (wx + bar.x * s, wy + bar.y * s, bar.w * s, bar.h * s)
}

/// Where the island sits, as far as the frontend cares.
#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Placement {
    /// Drawer opens upward (bar is in the lower half of the screen).
    up: bool,
    /// Edge the bar is docked to ("top" / "bottom" / "left" / "right");
    /// docked islands auto-hide by sliding past that edge, undocked ones
    /// shrink to a dot. Corners count as top / bottom.
    dock: Option<&'static str>,
    /// Distance from the bar to that edge (logical px).
    gap: f64,
}

fn placement(win: &WebviewWindow, bar: Rect) -> Placement {
    let Ok(pos) = win.outer_position() else {
        return Placement::default();
    };
    let (bx, by, bw, bh) = bar_on_screen(win, bar, pos.x as f64, pos.y as f64);
    let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
    let Some(wa) = work_area_at(win, cx, cy) else {
        return Placement::default();
    };
    let s = css_scale(win);
    let top_gap = (by - wa.y) / s;
    let bottom_gap = (wa.y + wa.h - (by + bh)) / s;
    let left_gap = (bx - wa.x) / s;
    let right_gap = (wa.x + wa.w - (bx + bw)) / s;
    // After a snap the gaps are exactly SNAP_GAP_Y / SNAP_GAP_X; allow a
    // little rounding.
    let (dock, gap) = if top_gap <= SNAP_GAP_Y + 2.0 {
        (Some("top"), top_gap.max(0.0))
    } else if bottom_gap <= SNAP_GAP_Y + 2.0 {
        (Some("bottom"), bottom_gap.max(0.0))
    } else if left_gap <= SNAP_GAP_X + 2.0 {
        (Some("left"), left_gap.max(0.0))
    } else if right_gap <= SNAP_GAP_X + 2.0 {
        (Some("right"), right_gap.max(0.0))
    } else {
        (None, 0.0)
    };
    Placement {
        up: cy > wa.y + wa.h / 2.0,
        dock,
        gap,
    }
}

/// Window position after a soft snap to edges / horizontal center.
fn snapped_position(win: &WebviewWindow, bar: Rect) -> Option<(f64, f64)> {
    let pos = win.outer_position().ok()?;
    let (wx, wy) = (pos.x as f64, pos.y as f64);
    let (bx, by, bw, bh) = bar_on_screen(win, bar, wx, wy);
    let wa = work_area_at(win, bx + bw / 2.0, by + bh / 2.0)?;
    // The side gap is in CSS px (it must fit the wider drawer), so it zooms.
    let (gap_x, gap_y) = (SNAP_GAP_X * wa.scale * zoom(), SNAP_GAP_Y * wa.scale);
    let range = SNAP_RANGE * wa.scale;

    let mut nx = bx;
    let mut ny = by;

    // Horizontal: left edge, right edge, or the center line.
    let center_x = wa.x + (wa.w - bw) / 2.0;
    if bx - wa.x < range {
        nx = wa.x + gap_x;
    } else if (wa.x + wa.w) - (bx + bw) < range {
        nx = wa.x + wa.w - bw - gap_x;
    } else if (bx - center_x).abs() < range {
        nx = center_x;
    }

    // Vertical: top edge or bottom edge.
    if by - wa.y < range {
        ny = wa.y + gap_y;
    } else if (wa.y + wa.h) - (by + bh) < range {
        ny = wa.y + wa.h - bh - gap_y;
    }

    Some((wx + (nx - bx), wy + (ny - by)))
}

/// Short ease-out glide to a target position (the "micro snap").
fn glide_to(win: &WebviewWindow, tx: f64, ty: f64) {
    let Ok(pos) = win.outer_position() else {
        return;
    };
    let (sx, sy) = (pos.x as f64, pos.y as f64);
    if (tx - sx).abs() < 1.0 && (ty - sy).abs() < 1.0 {
        return;
    }
    const STEPS: u32 = 14;
    for i in 1..=STEPS {
        let t = i as f64 / STEPS as f64;
        let e = 1.0 - (1.0 - t).powi(3);
        let _ = win.set_position(PhysicalPosition::new(
            (sx + (tx - sx) * e).round() as i32,
            (sy + (ty - sy) * e).round() as i32,
        ));
        thread::sleep(Duration::from_millis(10));
    }
}

/// Put the bar at the top center of the primary work area.
fn place_initial(win: &WebviewWindow, bar: Rect) {
    let Some(mon) = win.primary_monitor().ok().flatten() else {
        return;
    };
    let wa = mon.work_area();
    let s = mon.scale_factor() * zoom();
    let bar_x = wa.position.x as f64 + (wa.size.width as f64 - bar.w * s) / 2.0;
    let bar_y = wa.position.y as f64 + SNAP_GAP_Y * s;
    let _ = win.set_position(PhysicalPosition::new(
        (bar_x - bar.x * s).round() as i32,
        (bar_y - bar.y * s).round() as i32,
    ));
}

// ---------------------------------------------------------------- commands

#[tauri::command]
fn init_layout(
    window: WebviewWindow,
    state: State<SharedState>,
    bar: Rect,
    hit: Rect,
) -> Placement {
    let first = {
        let mut s = state.lock().unwrap();
        let first = s.region.is_none();
        s.bar = bar;
        s.hit = hit;
        s.region = Some((bar, bar.h / 2.0));
        first
    };
    apply_region(&window, bar, bar.h / 2.0);
    if first {
        if !restore_position(&window, bar) {
            place_initial(&window, bar);
        }
    } else {
        // The page was reloaded (crash recovery): stay where the user put it.
        let _ = window.set_zoom(zoom());
    }
    let up = placement(&window, bar);
    let _ = window.show();
    up
}

#[tauri::command]
fn set_hit_rect(state: State<SharedState>, rect: Rect) {
    state.lock().unwrap().hit = rect;
}

#[tauri::command]
fn set_region(window: WebviewWindow, state: State<SharedState>, rect: Rect, radius: f64) {
    state.lock().unwrap().region = Some((rect, radius));
    apply_region(&window, rect, radius);
}

#[tauri::command]
fn begin_drag(window: WebviewWindow, state: State<SharedState>) {
    let shared = state.inner().clone();
    let bar = {
        let mut s = shared.lock().unwrap();
        if s.dragging {
            return;
        }
        s.dragging = true;
        s.shift = 0.0; // it stays where it gets dropped
        s.bar
    };
    thread::spawn(move || {
        let _moving = MOVING.lock().unwrap_or_else(|e| e.into_inner());
        let start = cursor_pos();
        let pos = window.outer_position().ok();
        if let (Some((cx, cy)), Some(pos)) = (start, pos) {
            let (ox, oy) = (cx - pos.x as f64, cy - pos.y as f64);
            let mut last = (pos.x, pos.y);
            while left_button_down() {
                if let Some((cx, cy)) = cursor_pos() {
                    let next = ((cx - ox).round() as i32, (cy - oy).round() as i32);
                    if next != last {
                        let _ = window.set_position(PhysicalPosition::new(next.0, next.1));
                        last = next;
                    }
                }
                thread::sleep(Duration::from_millis(4));
            }
            if let Some((tx, ty)) = snapped_position(&window, bar) {
                glide_to(&window, tx, ty);
            }
            save_position(&window, bar);
        }
        let up = placement(&window, bar);
        {
            let mut s = shared.lock().unwrap();
            s.dragging = false;
        }
        let _ = window.emit("drag-end", up);
    });
}

// ---------------------------------------------------------------- hit polling

/// Pointer must rest on the island this long before it expands.
const EXPAND_DWELL: Duration = Duration::from_millis(250);

/// ~60 Hz loop: is the cursor over the island? Emits two events:
///   * `hover`        — raw enter/leave, immediately;
///   * `hover-intent` — the same state once it has lasted the dwell time.
/// The dwell timing lives here rather than in JS timers so it keeps working
/// even if the webview throttles a page it considers in the background.
fn spawn_hit_poller(app: AppHandle, shared: SharedState) {
    thread::spawn(move || {
        let mut changed_at = Instant::now();
        let mut intent_sent = true;
        loop {
            thread::sleep(Duration::from_millis(16));
            let Some(win) = app.get_webview_window("main") else {
                continue;
            };
            if !win.is_visible().unwrap_or(false) {
                continue;
            }
            let (Some((cx, cy)), Ok(pos)) = (cursor_pos(), win.outer_position()) else {
                continue;
            };
            let scale = css_scale(&win);
            let lx = (cx - pos.x as f64) / scale;
            let ly = (cy - pos.y as f64) / scale;

            // Decide under the lock, call into Tauri after releasing it.
            let (over, entered_or_left) = {
                let mut s = shared.lock().unwrap();
                let over = s.hit.contains(lx, ly);
                let changed = over != s.inside;
                s.inside = over;
                (over, changed)
            };
            if entered_or_left {
                changed_at = Instant::now();
                intent_sent = false;
                let _ = win.emit("hover", over);
            }
            let dwell = if over {
                EXPAND_DWELL
            } else {
                Duration::from_millis(COLLAPSE_DWELL_MS.load(Ordering::Relaxed))
            };
            if !intent_sent && changed_at.elapsed() >= dwell {
                intent_sent = true;
                let _ = win.emit("hover-intent", over);
            }
        }
    });
}

// ---------------------------------------------------------------- fullscreen

/// True when the window in front is a fullscreen app (video, game, slides)
/// covering the monitor the island is on. The desktop, the taskbar and
/// ordinary maximized windows (they keep a title bar) do not count.
#[cfg(windows)]
fn fullscreen_in_front(ours: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW,
        GetWindowRect, WS_CAPTION,
    };

    // SAFETY: plain Win32 queries; every out-param is a local we own.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let fg = GetAncestor(fg, GA_ROOT);
        if fg.is_null() || fg == ours {
            return false;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
        if (GetWindowLongW(fg, GWL_STYLE) as u32) & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut r) == 0 {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(ours, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Hides the whole window while a fullscreen app is in front and shows it
/// again (without taking focus) afterwards. Emits "fullscreen".
#[cfg(windows)]
fn spawn_fullscreen_watcher(app: AppHandle, shared: SharedState) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};

    thread::spawn(move || {
        let mut away = false;
        loop {
            thread::sleep(Duration::from_millis(500));
            let Some(win) = app.get_webview_window("main") else {
                continue;
            };
            let Ok(hwnd) = win.hwnd() else { continue };
            let hwnd = hwnd.0 as windows_sys::Win32::Foundation::HWND;
            if shared.lock().unwrap().dragging {
                continue;
            }
            let full = fullscreen_in_front(hwnd);
            if full {
                // Also covers being shown (start-up, tray reset) mid-fullscreen.
                if win.is_visible().unwrap_or(false) {
                    // SAFETY: hwnd is our live window.
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
                if !away {
                    away = true;
                    let _ = win.emit("fullscreen", true);
                }
            } else if away {
                away = false;
                unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
                let _ = win.emit("fullscreen", false);
            }
        }
    });
}

// ---------------------------------------------------------------- crash recovery

/// WebView2 runs in separate processes that can die on their own (typically
/// when Windows runs out of memory) and Tauri does not react to that on
/// Windows: the island would stay blank until restarted by hand.
#[cfg(windows)]
fn watch_webview_crashes(app: &AppHandle) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED as BROWSER,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED as RENDERER,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE as UNRESPONSIVE,
        },
        ProcessFailedEventHandler,
    };

    let Some(win) = app.get_webview_window("main") else { return };
    let app = app.clone();
    let _ = win.with_webview(move |webview| {
        /// A reload / restart is already on its way.
        static RECOVERING: AtomicBool = AtomicBool::new(false);

        let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(args) = args {
                // SAFETY: fills the local we own.
                unsafe { args.ProcessFailedKind(&mut kind)? };
            }
            log::write(&format!("[webview] process failed, kind={}", kind.0));
            // Other kinds (GPU, utility…) are restarted by WebView2 itself.
            if ![BROWSER, RENDERER, UNRESPONSIVE].contains(&kind) || RECOVERING.swap(true, Ordering::SeqCst) {
                return Ok(());
            }
            let app = app.clone();
            thread::spawn(move || {
                // Give a machine that just ran out of memory a moment.
                thread::sleep(Duration::from_secs(3));
                RECOVERING.store(false, Ordering::SeqCst);
                if kind == BROWSER {
                    // The whole webview is gone; only a new process helps.
                    log::write("[webview] restarting the app");
                    app.request_restart();
                } else if let Some(win) = app.get_webview_window("main") {
                    let r = win.reload();
                    log::write(&format!("[webview] reloading the page: {r:?}"));
                }
            });
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: plain COM calls on the live webview, on its own thread.
        let r = unsafe {
            webview.controller().CoreWebView2().and_then(|core| core.add_ProcessFailed(&handler, &mut token))
        };
        if let Err(e) = r {
            log::write(&format!("[webview] cannot watch for crashes: {e}"));
        }
    });
}

#[tauri::command]
fn debug_log(msg: String) {
    eprintln!("[ui] {msg}");
}

// ---------------------------------------------------------------- app

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let shared: SharedState = Arc::new(Mutex::new(Shared::default()));
    let dpi_shared = shared.clone();

    tauri::Builder::default()
        // Only one island: launching it again just brings the running one back.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let bar = app.state::<SharedState>().lock().unwrap().bar;
                let _ = win.emit("drag-end", placement(&win, bar));
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(shared.clone())
        .manage(smtc::SharedMedia::default())
        // The region is in physical pixels: rebuild it on a DPI change
        // (e.g. the island was dragged onto a monitor with other scaling).
        .on_window_event(move |window, event| {
            if let tauri::WindowEvent::ScaleFactorChanged { .. } = event {
                let region = dpi_shared.lock().unwrap().region;
                if let (Some((rect, radius)), Some(win)) = (
                    region,
                    window.app_handle().get_webview_window(window.label()),
                ) {
                    apply_region(&win, rect, radius);
                }
            }
        })
        .setup(move |app| {
            if let Ok(dir) = app.path().app_data_dir() {
                log::init(dir);
            }
            #[cfg(windows)]
            watch_webview_crashes(app.handle());
            app.manage(spotify::Spotify::new(app.handle()));

            // Settings: size (window + zoom), opacity, glow, and collapse delay.
            let mut settings = load_settings(app.handle());
            if !settings.autostart_defaulted && is_installed_build() {
                let r = app.autolaunch().enable();
                log::write(&format!("[app] start with Windows switched on: {r:?}"));
                settings.autostart_defaulted = r.is_ok();
                save_settings(app.handle(), &settings);
            }
            COLLAPSE_DWELL_MS.store(settings.collapse_delay_ms, Ordering::Relaxed);
            let shared_settings: SharedSettings = Arc::new(Mutex::new(settings));
            app.manage(shared_settings.clone());
            if (settings.size - 1.0).abs() > 0.001 {
                if let Some(win) = app.get_webview_window("main") {
                    ZOOM_BITS.store(settings.size.to_bits(), Ordering::Relaxed);
                    let _ = win.set_size(LogicalSize::new(WIN_W * settings.size, WIN_H * settings.size));
                    let _ = win.set_zoom(settings.size);
                }
            }
            spawn_hit_poller(app.handle().clone(), shared.clone());
            #[cfg(windows)]
            spawn_fullscreen_watcher(app.handle().clone(), shared.clone());
            smtc::spawn_poller(
                app.handle().clone(),
                app.state::<smtc::SharedMedia>().inner().clone(),
            );

            lang::apply(settings.lang);

            let reset = MenuItem::with_id(app, "reset", "重置位置", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "結束 Music Island", true, None::<&str>)?;
            let signout =
                MenuItem::with_id(app, "signout", "中斷 Spotify 帳號連結", true, None::<&str>)?;
            let autostart_on = app.autolaunch().is_enabled().unwrap_or(false);
            let autostart = CheckMenuItem::with_id(
                app,
                "autostart",
                "開機時自動啟動",
                true,
                autostart_on,
                None::<&str>,
            )?;
            // Size / opacity / collapse delay are radio-like groups of check items.
            const SIZES: [(&str, &str, f64); 4] =
                [("size-s", "小", 0.85), ("size-m", "中", 1.0), ("size-l", "大", 1.2), ("size-xl", "特大", 1.5)];
            const OPACITIES: [(&str, &str, f64); 4] =
                [("op-100", "不透明", 1.0), ("op-90", "90%", 0.9), ("op-80", "80%", 0.8), ("op-70", "70%", 0.7)];
            const COLLAPSE_DELAYS: [(&str, &str, u64); 5] = [
                ("delay-500", "0.5 秒（預設）", 500),
                ("delay-1000", "1 秒", 1000),
                ("delay-1500", "1.5 秒", 1500),
                ("delay-2000", "2 秒", 2000),
                ("delay-3000", "3 秒", 3000),
            ];
            const SKINS: [(&str, &str, Skin); 4] = [
                ("skin-classic", "經典黑", Skin::Classic),
                ("skin-black", "純黑", Skin::Black),
                ("skin-light", "淺色", Skin::Light),
                ("skin-cover", "封面色", Skin::Cover),
            ];
            const LANGS: [(&str, &str, lang::Lang); 3] = [
                ("lang-auto", "跟隨系統 / System", lang::Lang::Auto),
                ("lang-zh", "中文", lang::Lang::Zh),
                ("lang-en", "English", lang::Lang::En),
            ];
            let lang_items = LANGS
                .iter()
                .map(|(id, label, v)| CheckMenuItem::with_id(app, *id, *label, true, settings.lang == *v, None::<&str>))
                .collect::<Result<Vec<_>, _>>()?;
            let skin_items = SKINS
                .iter()
                .map(|(id, label, v)| CheckMenuItem::with_id(app, *id, *label, true, settings.skin == *v, None::<&str>))
                .collect::<Result<Vec<_>, _>>()?;
            let size_items = SIZES
                .iter()
                .map(|(id, label, v)| {
                    CheckMenuItem::with_id(app, *id, *label, true, (settings.size - v).abs() < 0.01, None::<&str>)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let op_items = OPACITIES
                .iter()
                .map(|(id, label, v)| {
                    CheckMenuItem::with_id(app, *id, *label, true, (settings.opacity - v).abs() < 0.01, None::<&str>)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let delay_items = COLLAPSE_DELAYS
                .iter()
                .map(|(id, label, v)| {
                    CheckMenuItem::with_id(app, *id, *label, true, settings.collapse_delay_ms == *v, None::<&str>)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let skin_menu = Submenu::with_items(app, "皮膚", true, &menu_refs(&skin_items))?;
            let lang_menu = Submenu::with_items(app, "語言 / Language", true, &menu_refs(&lang_items))?;
            let size_menu = Submenu::with_items(app, "大小", true, &menu_refs(&size_items))?;
            let op_menu = Submenu::with_items(app, "透明度", true, &menu_refs(&op_items))?;
            let delay_menu = Submenu::with_items(app, "收合延遲", true, &menu_refs(&delay_items))?;
            let glow = CheckMenuItem::with_id(app, "glow", "播放時的光暈", true, settings.glow, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(
                app,
                &[&skin_menu, &size_menu, &op_menu, &delay_menu, &glow, &lang_menu, &sep2, &reset, &autostart, &signout, &sep, &quit],
            )?;
            // The menu is built in Chinese; this puts it in the current language.
            let mut labels: Vec<(Box<dyn Fn(&str) + Send + Sync>, &'static str, &'static str)> = Vec::new();
            macro_rules! label {
                ($item:expr, $zh:expr, $en:expr) => {{
                    let item = $item.clone();
                    labels.push((
                        Box::new(move |s: &str| {
                            let _ = item.set_text(s);
                        }),
                        $zh,
                        $en,
                    ));
                }};
            }
            label!(reset, "重置位置", "Reset position");
            label!(quit, "結束 Music Island", "Quit Music Island");
            label!(signout, "中斷 Spotify 帳號連結", "Unlink Spotify account");
            label!(autostart, "開機時自動啟動", "Start with Windows");
            label!(skin_menu, "皮膚", "Skin");
            label!(size_menu, "大小", "Size");
            label!(op_menu, "透明度", "Opacity");
            label!(delay_menu, "收合延遲", "Collapse delay");
            label!(glow, "播放時的光暈", "Glow while playing");
            for ((item, (_, zh, _)), en) in size_items.iter().zip(SIZES).zip(["Small", "Medium", "Large", "Extra large"]) {
                label!(item, zh, en);
            }
            label!(op_items[0], "不透明", "Opaque");
            for ((item, (_, zh, _)), en) in delay_items.iter().zip(COLLAPSE_DELAYS).zip([
                "0.5 s (default)",
                "1 s",
                "1.5 s",
                "2 s",
                "3 s",
            ]) {
                label!(item, zh, en);
            }
            for ((item, (_, zh, _)), en) in
                skin_items.iter().zip(SKINS).zip(["Classic dark", "Pure black", "Light", "Album color"])
            {
                label!(item, zh, en);
            }
            let translate_menu = move || labels.iter().for_each(|(set, zh, en)| set(lang::tr(zh, en)));
            translate_menu();

            let tray_settings = shared_settings.clone();
            let glow_item = glow.clone();
            let autostart_item = autostart.clone();
            let tray_shared = shared.clone();
            // One handler for the tray menu and the settings page in the drawer.
            let choose: Choose = Arc::new(move |app: &AppHandle, id: &str| match id {
                    "quit" => app.exit(0),
                    id if id.starts_with("size-")
                        || id.starts_with("op-")
                        || id.starts_with("skin-")
                        || id.starts_with("lang-")
                        || id.starts_with("delay-")
                        || id.starts_with("terms-")
                        || id == "glow" =>
                    {
                        let mut s = *tray_settings.lock().unwrap();
                        if let Some((_, _, v)) = SIZES.iter().find(|(i, _, _)| *i == id) {
                            s.size = *v;
                        } else if let Some(p) = id.strip_prefix("size-").and_then(|p| p.parse::<u32>().ok()) {
                            s.size = p as f64 / 100.0; // any size, from the settings page
                        } else if let Some((_, _, v)) = OPACITIES.iter().find(|(i, _, _)| *i == id) {
                            s.opacity = *v;
                        } else if let Some((_, _, v)) = COLLAPSE_DELAYS.iter().find(|(i, _, _)| *i == id) {
                            s.collapse_delay_ms = *v;
                        } else if let Some((_, _, v)) = SKINS.iter().find(|(i, _, _)| *i == id) {
                            s.skin = *v;
                        } else if let Some((_, _, v)) = LANGS.iter().find(|(i, _, _)| *i == id) {
                            s.lang = *v;
                            lang::apply(s.lang);
                            translate_menu();
                            let _ = app.emit("language", lang::get_language());
                        } else if id == "glow" {
                            s.glow = !s.glow;
                        } else if let Some(v) = id.strip_prefix("terms-").and_then(|v| v.parse().ok()) {
                            s.terms = v;
                        }
                        if let Some(win) = app.get_webview_window("main") {
                            let bar = tray_shared.lock().unwrap().bar;
                            s.size = fitting_size(&win, bar, s.size);
                        }
                        // Keep the check marks radio-like.
                        for ((_, _, v), item) in SIZES.iter().zip(&size_items) {
                            let _ = item.set_checked((s.size - v).abs() < 0.01);
                        }
                        for ((_, _, v), item) in OPACITIES.iter().zip(&op_items) {
                            let _ = item.set_checked((s.opacity - v).abs() < 0.01);
                        }
                        for ((_, _, v), item) in COLLAPSE_DELAYS.iter().zip(&delay_items) {
                            let _ = item.set_checked(s.collapse_delay_ms == *v);
                        }
                        for ((_, _, v), item) in SKINS.iter().zip(&skin_items) {
                            let _ = item.set_checked(s.skin == *v);
                        }
                        for ((_, _, v), item) in LANGS.iter().zip(&lang_items) {
                            let _ = item.set_checked(s.lang == *v);
                        }
                        let _ = glow_item.set_checked(s.glow);

                        let resized = (s.size - zoom()).abs() > 0.001;
                        COLLAPSE_DWELL_MS.store(s.collapse_delay_ms, Ordering::Relaxed);
                        *tray_settings.lock().unwrap() = s;
                        save_settings(app, &s);
                        if let Some(win) = app.get_webview_window("main") {
                            if resized {
                                apply_size(&win, &tray_shared, s.size);
                                let bar = tray_shared.lock().unwrap().bar;
                                save_position(&win, bar);
                                let _ = win.emit("drag-end", placement(&win, bar));
                            }
                            let _ = win.emit("settings", s);
                        }
                    }
                    "autostart" => {
                        let al = app.autolaunch();
                        let on = al.is_enabled().unwrap_or(false);
                        let _ = if on { al.disable() } else { al.enable() };
                        let on = al.is_enabled().unwrap_or(!on);
                        let _ = autostart_item.set_checked(on);
                        let _ = app.emit("autostart", on);
                    }
                    "signout" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = spotify::spotify_logout(app.clone(), app.state()).await;
                        });
                    }
                    "reset" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let bar = {
                                let mut s = tray_shared.lock().unwrap();
                                s.shift = 0.0;
                                s.bar
                            };
                            place_initial(&win, bar);
                            save_position(&win, bar);
                            let _ = win.emit("drag-end", placement(&win, bar));
                        }
                    }
                    _ => {}
                });
            app.manage(Chooser(choose.clone()));
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Music Island")
                .menu(&menu)
                .on_menu_event(move |app, event| choose(app, event.id.as_ref()))
                .build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            init_layout,
            set_hit_rect,
            set_region,
            begin_drag,
            fit_drawer,
            get_settings,
            choose_setting,
            get_autostart,
            debug_log,
            log::log_error,
            lang::get_language,
            smtc::media_toggle,
            smtc::media_next,
            smtc::media_prev,
            smtc::media_seek,
            smtc::media_snapshot,
            spotify::spotify_status,
            spotify::spotify_client_id,
            spotify::spotify_paste_client_id,
            spotify::spotify_cancel_login,
            spotify::spotify_login,
            spotify::spotify_logout,
            spotify::spotify_queue,
            spotify::spotify_player,
            spotify::spotify_set_volume,
            spotify::spotify_seek,
            spotify::spotify_skip,
            spotify::spotify_playlists,
            spotify::spotify_playlist_tracks,
            spotify::spotify_play,
            spotify::spotify_saved,
            spotify::spotify_set_saved,
            spotify::spotify_shuffle,
            spotify::spotify_repeat,
            spotify::spotify_devices,
            spotify::spotify_transfer,
            spotify::spotify_recent,
            spotify::spotify_play_uris,
            spotify::spotify_open,
            copy_text,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

// ---------------------------------------------------------------- clipboard

/// Put text on the clipboard (the page cannot: the window never has focus).
#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        const CF_UNICODETEXT: u32 = 13;
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        // SAFETY: standard clipboard sequence; the HGLOBAL is handed to the
        // system by SetClipboardData and only freed by us if that fails.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("clipboard busy".into());
            }
            EmptyClipboard();
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
            let mut ok = false;
            if !mem.is_null() {
                let p = GlobalLock(mem) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                    GlobalUnlock(mem);
                    ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
                }
                if !ok {
                    GlobalFree(mem);
                }
            }
            CloseClipboard();
            if !ok {
                return Err("clipboard write failed".into());
            }
        }
    }
    Ok(())
}

/// Text on the clipboard, if any (the page cannot read it, see copy_text).
#[cfg(windows)]
pub fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the handle belongs to the clipboard and is only read, within
    // its size, while the clipboard is open and the memory locked.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mut text = None;
        let mem = GetClipboardData(CF_UNICODETEXT);
        if !mem.is_null() {
            let p = GlobalLock(mem) as *const u16;
            if !p.is_null() {
                let wide = std::slice::from_raw_parts(p, GlobalSize(mem) / 2);
                let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
                text = Some(String::from_utf16_lossy(&wide[..end]));
                GlobalUnlock(mem);
            }
        }
        CloseClipboard();
        text
    }
}

#[cfg(not(windows))]
pub fn clipboard_text() -> Option<String> {
    None
}

/// Borrow check items as the trait objects Submenu::with_items wants.
fn menu_refs<'a>(v: &'a [CheckMenuItem<tauri::Wry>]) -> Vec<&'a dyn tauri::menu::IsMenuItem<tauri::Wry>> {
    v.iter().map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>).collect()
}
