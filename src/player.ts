// Playback model.
//
// * Now playing (title, cover, position anchor, play state) comes from
//   Windows SMTC — instant and free of API quota (src-tauri/src/smtc.rs).
// * Queue, library, volume, seek and "play this" go through the Spotify
//   Web API (src-tauri/src/spotify.rs).
//
// SMTC gives a position *anchor* ("at unix time T the position was P"); the
// frame loop extrapolates from it. A new anchor only replaces the current one
// when it disagrees noticeably (seek, skip, stall), so the bar never jitters.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { t } from "./i18n";
import type { Account, Playlist, Track } from "./types";

export interface NowPlaying {
  present: boolean;
  title: string;
  artist: string;
  album: string;
  durationMs: number;
  playing: boolean;
  positionMs: number;
  anchorAt: number; // unix ms
  canSeek: boolean;
  canPrev: boolean;
  canNext: boolean;
}

interface Cover {
  key: string;
  dataUrl: string | null;
}

interface TracksPage {
  tracks: Track[];
  /** Offset of the next page, or null at the end. */
  next: number | null;
}

interface QueueOut {
  current: Track | null;
  queue: Track[];
}

interface PlayerOut {
  volume: number | null;
  supportsVolume: boolean;
  contextUri: string | null;
  shuffle: boolean;
  smartShuffle: boolean;
  repeat: Repeat;
  canShuffle: boolean;
  canRepeat: boolean;
}

export type Repeat = "off" | "context" | "track";

export interface Device {
  id: string;
  name: string;
  /** Spotify device type: "Computer", "Smartphone", "Speaker", "TV"… */
  kind: string;
  active: boolean;
}

type Listener = () => void;

/** Re-anchor only when the reported position drifts more than this (ms). */
const DRIFT_TOLERANCE = 900;
/** Background refresh of queue + volume while signed in (ms). */
const POLL_MS = 20_000;
/** The Web API lags SMTC a little after a track change (ms). */
const QUEUE_AFTER_TRACK_CHANGE = 900;
/** Library lists are re-fetched at most this often (ms). */
const LIBRARY_TTL = 5 * 60_000;

export class Player {
  now: NowPlaying = {
    present: false,
    title: "",
    artist: "",
    album: "",
    durationMs: 0,
    playing: false,
    positionMs: 0,
    anchorAt: 0,
    canSeek: false,
    canPrev: false,
    canNext: false,
  };
  coverUrl: string | null = null;

  account: Account = "unknown";
  /** The user's own Spotify app; needed before signing in. */
  clientId: string | null = null;
  /** Last user-facing problem (cleared on the next success). */
  error: string | null = null;

  queue: Track[] = [];
  /** Web API id of the playing track, to highlight it in lists. */
  currentId: string | null = null;
  currentExplicit = false;
  playlists: Playlist[] | null = null;
  private playlistsAt = 0;
  /** Loaded part of each playlist; `next` = offset of the page still to load. */
  private tracks = new Map<string, { at: number; list: Track[]; next: number | null; failed?: boolean }>();
  loading = new Set<string>();

  volume: number | null = null;

  /** Web API uri of the playing track (for the heart). */
  currentUri: string | null = null;
  /** Is the playing track in Liked Songs? null = not known yet. */
  liked: boolean | null = null;
  shuffle = false;
  /** Spotify's Smart Shuffle is on. Only readable: the Web API has no way to
   *  turn it on, but turning shuffle off ends it too. */
  smartShuffle = false;
  repeat: Repeat = "off";
  /** What Spotify allows right now. */
  canShuffle = true;
  canRepeat = true;
  /** Spotify refused something that needs Premium. */
  private premium = true;
  /** Ignore polled shuffle / repeat briefly after we changed them. */
  private modesHeldUntil = 0;
  devices: Device[] | null = null;
  /** Why the last switch to another device did not work. */
  deviceNote: string | null = null;
  private transfer = 0; // number of the latest switch
  private transferring = false;
  /** The account was linked before a feature needed a new permission. */
  needsRelogin = false;

  /** Anchor in the page's clock (performance.now()). */
  private anchorPos = 0;
  private anchorAt = 0;
  /** Seek target held until SMTC confirms it, so the knob does not snap back. */
  private pendingSeek: { pos: number; until: number } | null = null;
  private listeners = new Set<Listener>();

  private queueTimer = 0;
  private pollTimer = 0;
  private volumeTimer = 0;
  private resyncTimer = 0;
  /** Ignore polled volume briefly after the wheel moved it. */
  private volumeHeldUntil = 0;
  private rateLimitedUntil = 0;

  async start() {
    await listen<NowPlaying>("now-playing", (e) => this.apply(e.payload));
    await listen<Cover>("cover", (e) => this.applyCover(e.payload));
    await listen<boolean>("spotify-auth", (e) => this.setAccount(e.payload ? "in" : "out"));
    const [now, cover] = await invoke<[NowPlaying, Cover]>("media_snapshot");
    this.apply(now);
    this.applyCover(cover);
    this.clientId = await invoke<string | null>("spotify_client_id").catch(() => null);
    const signedIn = await invoke<boolean>("spotify_status").catch(() => false);
    this.setAccount(signedIn ? "in" : "out");
  }

  onChange(fn: Listener) {
    this.listeners.add(fn);
  }

  /** Drop texts that were made in the previous language. */
  languageChanged() {
    this.error = null;
    if (this.playlists) this.loadPlaylists(true);
    this.emit();
  }

  private emit() {
    for (const fn of this.listeners) fn();
  }

  get playing() {
    return this.now.playing;
  }

  get durationMs() {
    return this.now.durationMs;
  }

  /** Skipping and seeking are for linked Premium accounts; everyone else gets
   *  play / pause, as Spotify's guidelines ask. */
  get full() {
    return this.account === "in" && this.premium;
  }

  get canSeek() {
    return this.full && this.now.canSeek;
  }

  // ---------------------------------------------------------------- SMTC side

  /** Current position, extrapolated from the anchor. */
  position(t = performance.now()): number {
    if (this.pendingSeek && t < this.pendingSeek.until) return this.pendingSeek.pos;
    const p = this.now.playing ? this.anchorPos + (t - this.anchorAt) : this.anchorPos;
    return Math.max(0, Math.min(p, this.now.durationMs || p));
  }

  private apply(n: NowPlaying) {
    const prev = this.now;
    const trackChanged = n.title !== prev.title || n.artist !== prev.artist || n.album !== prev.album;
    const stateChanged = trackChanged || n.playing !== prev.playing || n.present !== prev.present;

    // SMTC's anchor converted to "position right now" in the page clock.
    const t = performance.now();
    const reported = n.playing ? n.positionMs + (Date.now() - n.anchorAt) : n.positionMs;

    const drift = Math.abs(reported - this.position(t));
    if (stateChanged || drift > DRIFT_TOLERANCE) {
      this.anchorPos = reported;
      this.anchorAt = t;
    }
    if (this.pendingSeek && (trackChanged || Math.abs(reported - this.pendingSeek.pos) < 1500)) {
      this.pendingSeek = null;
    }

    this.now = n;
    if (trackChanged) {
      if (!n.present) this.coverUrl = null;
      this.currentUri = null;
      this.currentExplicit = false;
      this.liked = null;
      // Drop the old head of the queue right away if it is what started.
      if (this.queue[0] && this.queue[0].title === n.title) this.queue = this.queue.slice(1);
      this.scheduleQueueRefresh(QUEUE_AFTER_TRACK_CHANGE);
    }
    // Position-only updates are absorbed by the frame loop; no re-render.
    if (stateChanged || n.canSeek !== prev.canSeek || n.durationMs !== prev.durationMs) this.emit();
  }

  private applyCover(c: Cover) {
    const key = `${this.now.title}\u001f${this.now.artist}\u001f${this.now.album}`;
    if (c.key && c.key !== key) return; // art for a track we already left
    if (c.dataUrl === this.coverUrl) return;
    this.coverUrl = c.dataUrl;
    this.emit();
  }

  // ---------------------------------------------------------------- account

  private setAccount(a: Account) {
    this.account = a;
    clearInterval(this.pollTimer);
    if (a === "in") {
      this.premium = true;
      this.error = null;
      this.needsRelogin = false;
      this.refreshQueue();
      this.refreshPlayer();
      this.pollTimer = window.setInterval(() => {
        this.refreshQueue();
        this.refreshPlayer();
      }, POLL_MS);
    } else if (a === "out") {
      this.queue = [];
      this.currentId = null;
      this.playlists = null;
      this.tracks.clear();
      this.volume = null;
      this.currentUri = null;
      this.currentExplicit = false;
      this.liked = null;
      this.devices = null;
      this.deviceNote = null;
      this.transfer++;
      this.transferring = false;
      this.recent = null;
    }
    this.emit();
  }

  async login() {
    if (this.account === "connecting") return;
    this.account = "connecting";
    this.error = null;
    this.emit();
    try {
      await invoke("spotify_login");
      this.setAccount("in");
    } catch (e) {
      // Linking again may fail while the old sign-in still works.
      const still = await invoke<boolean>("spotify_status").catch(() => false);
      this.setAccount(still ? "in" : "out");
      this.error = friendlyError(String(e));
      this.emit();
    }
  }

  /** Unlink the account and delete its data from this computer. */
  logout() {
    invoke("spotify_logout").catch(() => {});
  }

  cancelLogin() {
    invoke("spotify_cancel_login").catch(() => {});
  }

  /** The window cannot be typed into, so the Client ID is pasted. */
  async pasteClientId() {
    try {
      this.clientId = await invoke<string>("spotify_paste_client_id");
      this.error = null;
    } catch (e) {
      this.error = String(e);
    }
    this.emit();
  }

  /** Run a Web API command; map auth / quota failures to UI state. */
  private async api<T>(cmd: string, args?: Record<string, unknown>): Promise<T | undefined> {
    if (this.account !== "in") return undefined;
    if (Date.now() < this.rateLimitedUntil) return undefined;
    try {
      const r = await invoke<T>(cmd, args);
      if (this.error) {
        this.error = null;
        this.emit();
      }
      return r;
    } catch (e) {
      const msg = String(e);
      if (msg === "NEED_RELOGIN") {
        this.needsRelogin = true;
        this.error = t("這個功能需要重新連結 Spotify（多一個權限）", "Link Spotify again to use this (new permission)");
        this.emit();
      } else if (msg === "NOT_SIGNED_IN" || msg === "SIGNED_OUT") {
        this.error = msg === "NOT_SIGNED_IN" ? null : friendlyError(msg);
        this.setAccount("out");
        this.logout(); // access was withdrawn: delete what is left
      } else if (msg.startsWith("RATE_LIMITED")) {
        const secs = Number(msg.split(":")[1]) || 30;
        this.rateLimitedUntil = Date.now() + secs * 1000;
        this.error = t(`Spotify 請求太頻繁，${secs} 秒後再試`, `Too many requests, try again in ${secs} s`);
        this.emit();
      } else if (/^5\d\d/.test(msg)) {
        // Spotify hiccup (502/503…): the next poll will recover quietly.
      } else {
        if (msg.includes("PREMIUM_REQUIRED")) this.premium = false;
        this.error = friendlyError(msg);
        this.emit();
      }
      return undefined;
    }
  }

  // ---------------------------------------------------------------- queue / player

  scheduleQueueRefresh(ms: number) {
    clearTimeout(this.queueTimer);
    this.queueTimer = window.setTimeout(() => this.refreshQueue(), ms);
  }

  async refreshQueue() {
    const q = await this.api<QueueOut>("spotify_queue");
    if (!q) return;
    this.queue = q.queue;
    this.currentId = q.current?.id ?? null;
    this.currentExplicit = q.current?.explicit ?? false;
    const uri = q.current?.uri ?? null;
    if (uri !== this.currentUri) {
      this.currentUri = uri;
      this.liked = null;
      this.checkLiked();
    }
    this.emit();
  }

  async refreshPlayer() {
    const p = await this.api<PlayerOut | null>("spotify_player");
    if (p && (p.canShuffle !== this.canShuffle || p.canRepeat !== this.canRepeat)) {
      this.canShuffle = p.canShuffle;
      this.canRepeat = p.canRepeat;
      this.emit();
    }
    if (
      p &&
      performance.now() > this.modesHeldUntil &&
      (p.shuffle !== this.shuffle || p.smartShuffle !== this.smartShuffle || p.repeat !== this.repeat)
    ) {
      this.shuffle = p.shuffle;
      this.smartShuffle = p.shuffle && p.smartShuffle;
      this.repeat = p.repeat;
      this.emit();
    }
    if (p === undefined || performance.now() < this.volumeHeldUntil) return;
    const v = p && p.supportsVolume ? p.volume : null;
    if (v !== this.volume) {
      this.volume = v;
      this.emit();
    }
  }

  // ---------------------------------------------------------------- library

  async loadPlaylists(force = false) {
    if (!force && this.playlists && Date.now() - this.playlistsAt < LIBRARY_TTL) return;
    if (this.loading.has("playlists")) return;
    this.loading.add("playlists");
    this.emit();
    const list = await this.api<Playlist[]>("spotify_playlists");
    this.loading.delete("playlists");
    if (list) {
      this.playlists = list;
      this.playlistsAt = Date.now();
    }
    this.emit();
  }

  playlistTracks(id: string): Track[] | null {
    return this.tracks.get(id)?.list ?? null;
  }

  /** More songs exist past what is loaded. */
  hasMoreTracks(id: string): boolean {
    return this.tracks.get(id)?.next != null;
  }

  /** The last "load more" failed: wait for the user to retry. Retrying on
   *  our own would loop, since every change re-renders the list. */
  moreTracksFailed(id: string): boolean {
    return !!this.tracks.get(id)?.failed;
  }

  /** First page; the rest comes from loadMoreTracks. */
  async loadPlaylistTracks(id: string) {
    const cached = this.tracks.get(id);
    if (cached && Date.now() - cached.at < LIBRARY_TTL) return;
    if (this.loading.has(id)) return;
    this.loading.add(id);
    this.emit();
    const page = await this.api<TracksPage>("spotify_playlist_tracks", { id, offset: 0 });
    this.loading.delete(id);
    if (page) this.tracks.set(id, { at: Date.now(), list: page.tracks, next: page.next });
    this.emit();
  }

  async loadMoreTracks(id: string) {
    const cached = this.tracks.get(id);
    if (!cached || cached.next == null || this.loading.has(id)) return;
    this.loading.add(id);
    cached.failed = false;
    this.emit();
    const page = await this.api<TracksPage>("spotify_playlist_tracks", { id, offset: cached.next });
    this.loading.delete(id);
    cached.failed = !page;
    // Ignore it if the list was reloaded meanwhile.
    if (page && this.tracks.get(id) === cached) {
      const seen = new Set(cached.list.map((t) => t.id));
      cached.list = cached.list.concat(page.tracks.filter((t) => !seen.has(t.id)));
      cached.next = page.next;
    }
    this.emit();
  }

  // ---------------------------------------------------------------- controls

  togglePlay() {
    if (!this.now.present) return;
    // Flip locally right away; SMTC confirms a moment later.
    this.anchorPos = this.position();
    this.anchorAt = performance.now();
    this.now = { ...this.now, playing: !this.now.playing };
    this.emit();
    const resync = () =>
      invoke<[NowPlaying, Cover]>("media_snapshot").then(([now]) => this.apply(now), () => {});
    // SMTC only reports changes, so a refused toggle would leave our guess
    // on screen: read the real state back.
    clearTimeout(this.resyncTimer);
    this.resyncTimer = window.setTimeout(resync, 2000);
    invoke<boolean>("media_toggle").then((ok) => (ok ? undefined : resync()), resync);
  }

  next() {
    invoke("media_next").catch(() => {});
  }

  previous() {
    invoke("media_prev").catch(() => {});
  }

  seek(ms: number) {
    const pos = Math.max(0, Math.min(ms, this.now.durationMs));
    this.pendingSeek = { pos, until: performance.now() + 2500 };
    this.anchorPos = pos;
    this.anchorAt = performance.now();
    const positionMs = Math.round(pos);
    if (this.account === "in") {
      // Web API seek, with SMTC as the fallback if the API refuses.
      invoke("spotify_seek", { positionMs }).catch(() => invoke("media_seek", { positionMs }).catch(() => {}));
    } else {
      invoke("media_seek", { positionMs }).catch(() => {});
    }
  }

  get canSetVolume() {
    return this.account === "in" && this.volume !== null;
  }

  setVolume(v: number, immediate = false) {
    if (this.volume === null) return;
    const next = Math.round(Math.max(0, Math.min(100, v)));
    const changed = next !== this.volume;
    this.volume = next;
    this.volumeHeldUntil = performance.now() + 2500;
    if (changed) this.emit();
    // Send at most a few requests per second while dragging/scrolling; flush on release.
    clearTimeout(this.volumeTimer);
    if (immediate) {
      this.api("spotify_set_volume", { volume: this.volume });
    } else {
      this.volumeTimer = window.setTimeout(() => {
        this.api("spotify_set_volume", { volume: this.volume });
      }, 180);
    }
  }

  /** Volume to go back to after a mute. */
  private unmuteTo = 40;

  /** Middle click: mute, and back to the old volume next time. */
  toggleMute() {
    if (this.volume === null) return;
    if (this.volume > 0) {
      this.unmuteTo = this.volume;
      this.setVolume(0);
    } else {
      this.setVolume(this.unmuteTo || 40);
    }
  }

  async skipToQueueIndex(i: number) {
    const target = this.queue[i];
    if (!target) return;
    // Show the jump immediately; the real queue arrives shortly after.
    this.queue = this.queue.slice(i);
    this.emit();
    await this.api("spotify_skip", { count: i + 1 });
    this.scheduleQueueRefresh(QUEUE_AFTER_TRACK_CHANGE);
  }

  // ---------------------------------------------------------------- like / shuffle / repeat

  private async checkLiked() {
    const uri = this.currentUri;
    if (!uri) return;
    const v = await this.api<boolean>("spotify_saved", { uri });
    if (v !== undefined && uri === this.currentUri) {
      this.liked = v;
      this.emit();
    }
  }

  /** The new state, or null if nothing changed. */
  async toggleLike(): Promise<boolean | null> {
    const uri = this.currentUri;
    if (!uri || this.liked === null) return null;
    const want = !this.liked;
    this.liked = want;
    this.emit();
    const r = await this.api("spotify_set_saved", { uri, saved: want });
    if (r === undefined) {
      if (uri === this.currentUri) this.liked = !want; // refused: put it back
    } else {
      this.tracks.delete("liked"); // the Liked Songs list changed
    }
    this.emit();
    return r === undefined ? null : want;
  }

  async toggleShuffle() {
    const want = !this.shuffle;
    this.shuffle = want;
    this.smartShuffle = false; // off ends it; on can only be plain shuffle
    this.modesHeldUntil = performance.now() + 4000;
    this.emit();
    if ((await this.api("spotify_shuffle", { state: want })) === undefined) {
      this.shuffle = !want;
      this.emit();
    } else {
      this.scheduleQueueRefresh(QUEUE_AFTER_TRACK_CHANGE); // the order changed
    }
  }

  /** off → whole list → this song → off. */
  async cycleRepeat() {
    const prev = this.repeat;
    const want: Repeat = prev === "off" ? "context" : prev === "context" ? "track" : "off";
    this.repeat = want;
    this.modesHeldUntil = performance.now() + 4000;
    this.emit();
    if ((await this.api("spotify_repeat", { mode: want })) === undefined) {
      this.repeat = prev;
      this.emit();
    }
  }

  // ---------------------------------------------------------------- recently played

  recent: Track[] | null = null;
  private recentAt = 0;

  async loadRecent(force = false) {
    // Short TTL: this list changes with every song.
    if (!force && this.recent && Date.now() - this.recentAt < 30_000) return;
    if (this.loading.has("recent")) return;
    this.loading.add("recent");
    this.emit();
    const list = await this.api<Track[]>("spotify_recent");
    this.loading.delete("recent");
    if (list) {
      this.recent = list;
      this.recentAt = Date.now();
    }
    this.emit();
  }

  /** Play recently played track i, then the ones that came before it. */
  async playRecent(i: number) {
    const uris = (this.recent ?? []).slice(i).map((t) => t.uri).filter(Boolean);
    if (!uris.length) return;
    await this.api("spotify_play_uris", { uris });
    this.scheduleQueueRefresh(QUEUE_AFTER_TRACK_CHANGE);
  }

  // ---------------------------------------------------------------- devices

  async loadDevices() {
    if (this.loading.has("devices")) return;
    this.loading.add("devices");
    this.emit();
    const turn = this.transfer;
    const list = await this.api<Device[]>("spotify_devices");
    this.loading.delete("devices");
    // While switching, transferTo() decides what the list shows.
    if (list && !this.transferring && turn === this.transfer) this.devices = list;
    this.emit();
  }

  async transferTo(id: string) {
    const turn = ++this.transfer;
    const name = this.devices?.find((d) => d.id === id)?.name ?? "";
    this.transferring = true;
    this.deviceNote = null;
    if (this.devices) this.devices = this.devices.map((d) => ({ ...d, active: d.id === id }));
    this.emit();
    const sent = (await this.api("spotify_transfer", { id })) !== undefined;
    // Spotify accepts the switch even when the device is asleep: read back
    // where it really plays, a few times because waking up takes a moment.
    let list: Device[] | undefined;
    let moved = false;
    for (let i = 0; i < (sent ? 4 : 1) && !moved; i++) {
      if (sent) await new Promise((r) => setTimeout(r, 1500));
      if (turn !== this.transfer) return; // another device was chosen meanwhile
      list = (await this.api<Device[]>("spotify_devices")) ?? list;
      moved = sent && !!list?.some((d) => d.id === id && d.active);
    }
    if (turn !== this.transfer) return;
    this.transferring = false;
    if (list) this.devices = list;
    else if (!moved) this.devices = null; // unknown: the next refresh fills it
    if (!moved && (!sent || list)) {
      this.deviceNote = t(`「${name}」沒有回應，請先在那台裝置上打開 Spotify 再試一次`, `"${name}" did not respond. Open Spotify on it and try again`);
    }
    this.emit();
    this.refreshPlayer();
  }

  async playFromPlaylist(playlistId: string, trackId: string) {
    const pl = this.playlists?.find((p) => p.id === playlistId);
    const list = this.playlistTracks(playlistId) ?? [];
    const tr = list.find((t) => t.id === trackId);
    if (!pl || !tr?.uri) return;
    await this.api("spotify_play", {
      playlistId,
      playlistUri: pl.uri ?? "",
      trackUri: tr.uri,
      fallbackUris: list.map((t) => t.uri).filter(Boolean),
    });
    this.scheduleQueueRefresh(QUEUE_AFTER_TRACK_CHANGE);
  }
}

function friendlyError(msg: string): string {
  if (msg.includes("PREMIUM_REQUIRED")) return t("這個操作需要 Spotify Premium", "This needs Spotify Premium");
  if (msg.includes("NO_ACTIVE_DEVICE")) return t("請先打開 Spotify", "Open Spotify first");
  if (msg === "SIGNED_OUT") return t("Spotify 登入已失效，請重新連結", "Your Spotify sign-in expired, link it again");
  if (msg.includes("403")) return t("Spotify 拒絕了這個操作", "Spotify refused this");
  if (msg === "OFFLINE") return t("連不上 Spotify，請檢查網路", "Cannot reach Spotify, check your network");
  return msg.length > 90 ? `${msg.slice(0, 90)}…` : msg;
}
