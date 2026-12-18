// Geometry of the fixed transparent window and the island inside it (CSS px).
// The window never resizes: it is tall enough for the drawer to open either
// way, with the collapsed bar parked exactly in the vertical middle.

export const WIN_W = 460; // must match tauri.conf.json
export const WIN_H = 776; // must match tauri.conf.json

export const BAR_W = 380;
export const BAR_H = 56;
export const EXP_W = 400;
export const DRAWER_H = 340;

export const BAR_TOP = (WIN_H - BAR_H) / 2;
export const BAR_BOTTOM = BAR_TOP + BAR_H;

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const barRect: Rect = { x: (WIN_W - BAR_W) / 2, y: BAR_TOP, w: BAR_W, h: BAR_H };

export function expandedRect(up: boolean): Rect {
  const h = BAR_H + DRAWER_H;
  return { x: (WIN_W - EXP_W) / 2, y: up ? BAR_BOTTOM - h : BAR_TOP, w: EXP_W, h };
}

// ------------------------------------------------------------ auto-hide

export type Dock = "top" | "bottom" | "left" | "right" | null;

/** Thickness of the strip along the screen edge that a hidden island
 *  keeps (holds the handle; clicking it brings the island back). */
export const PEEK_H = 8;
/** Length of that strip on the top / bottom edge (kept short so it does not
 *  steal clicks from e.g. browser tabs along the screen edge). */
export const PEEK_LONG = 120;
const PEEK_X = (WIN_W - PEEK_LONG) / 2;
/** The little pill left on the edge while hidden (long × thick). */
export const HANDLE_LONG = 64;
export const HANDLE_SHORT = 4;
/** Shorter pill for the left / right edges (the bar is only 56 px tall). */
export const HANDLE_LONG_SIDE = 36;
/** Size of the dot an undocked island shrinks to. */
export const MINI = BAR_H;

const BAR_LEFT = (WIN_W - BAR_W) / 2;
const BAR_RIGHT = BAR_LEFT + BAR_W;

/** Coordinate of the docked screen edge, in window coordinates
 *  (a y for top / bottom, an x for left / right). */
export function edgeAt(dock: Dock, gap: number): number {
  switch (dock) {
    case "bottom":
      return BAR_BOTTOM + gap;
    case "left":
      return BAR_LEFT - gap;
    case "right":
      return BAR_RIGHT + gap;
    default:
      return BAR_TOP - gap;
  }
}

/** Grow a rect so it reaches the docked screen edge (no dead gap). */
export function toEdge(r: Rect, dock: Dock, gap: number): Rect {
  const e = edgeAt(dock, gap);
  switch (dock) {
    case "top":
      return { ...r, y: e, h: r.y + r.h - e };
    case "bottom":
      return { ...r, h: e - r.y };
    case "left":
      return { ...r, x: e, w: r.x + r.w - e };
    case "right":
      return { ...r, w: e - r.x };
    default:
      return r;
  }
}

/** Sensor strip along the edge that brings a hidden island back. */
export function peekRect(dock: Dock, gap: number): Rect {
  const e = edgeAt(dock, gap);
  switch (dock) {
    case "bottom":
      return { x: PEEK_X, y: e - PEEK_H, w: PEEK_LONG, h: PEEK_H };
    case "left":
      return { x: e, y: BAR_TOP, w: PEEK_H, h: BAR_H };
    case "right":
      return { x: e - PEEK_H, y: BAR_TOP, w: PEEK_H, h: BAR_H };
    default:
      return { x: PEEK_X, y: e, w: PEEK_LONG, h: PEEK_H };
  }
}

/** Where the handle pill is drawn (window coordinates). */
export function handleRect(dock: Dock, gap: number): Rect {
  const e = edgeAt(dock, gap);
  const midX = (WIN_W - HANDLE_LONG) / 2;
  const midY = BAR_TOP + (BAR_H - HANDLE_LONG_SIDE) / 2;
  switch (dock) {
    case "bottom":
      return { x: midX, y: e - 3 - HANDLE_SHORT, w: HANDLE_LONG, h: HANDLE_SHORT };
    case "left":
      return { x: e + 3, y: midY, w: HANDLE_SHORT, h: HANDLE_LONG_SIDE };
    case "right":
      return { x: e - 3 - HANDLE_SHORT, y: midY, w: HANDLE_SHORT, h: HANDLE_LONG_SIDE };
    default:
      return { x: midX, y: e + 3, w: HANDLE_LONG, h: HANDLE_SHORT };
  }
}

/** The dot an undocked island shrinks to (centered on the bar). */
export const miniRect: Rect = { x: (WIN_W - MINI) / 2, y: BAR_TOP, w: MINI, h: MINI };

export function applyCssVars(root: HTMLElement) {
  const vars: Record<string, string> = {
    "--bar-w": `${BAR_W}px`,
    "--bar-h": `${BAR_H}px`,
    "--exp-w": `${EXP_W}px`,
    "--drawer-h": `${DRAWER_H}px`,
    "--bar-top": `${BAR_TOP}px`,
    "--bar-bottom-gap": `${WIN_H - BAR_BOTTOM}px`,
  };
  for (const [k, v] of Object.entries(vars)) root.style.setProperty(k, v);
}
