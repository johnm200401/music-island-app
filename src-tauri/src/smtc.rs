//! Spotify "now playing" via Windows' System Media Transport Controls.
//!
//! A background thread polls the Spotify SMTC session and emits:
//!   * `now-playing` — metadata + a position *anchor* (position at a unix
//!     timestamp). Emitted only when something changes; the frontend
//!     extrapolates the position itself between anchors.
//!   * `cover` — the album art as a data URL, when the track changes.
//!
//! Commands drive playback through the same session.

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine;

use crate::lang::tr;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::DataReader,
};

/// Milliseconds between 1601-01-01 (FILETIME epoch) and 1970-01-01.
const FILETIME_TO_UNIX_MS: i64 = 11_644_473_600_000;
const POLL: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    /// A Spotify session exists.
    pub present: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub playing: bool,
    /// Position at `anchor_at` (unix ms).
    pub position_ms: i64,
    pub anchor_at: i64,
    pub can_seek: bool,
    pub can_prev: bool,
    pub can_next: bool,
}

impl NowPlaying {
    fn key(&self) -> (String, String, String) {
        (self.title.clone(), self.artist.clone(), self.album.clone())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cover {
    /// Identifies the track this cover belongs to.
    pub key: String,
    pub data_url: Option<String>,
}

#[derive(Default)]
pub struct MediaState {
    now: NowPlaying,
    cover: Cover,
}

pub type SharedMedia = Arc<Mutex<MediaState>>;

fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Err means the manager itself is broken; Ok(None) that Spotify is not there.
fn find_spotify(mgr: &Manager) -> windows::core::Result<Option<Session>> {
    let sessions = mgr.GetSessions()?;
    Ok(sessions.into_iter().find(|s| {
        s.SourceAppUserModelId()
            .map(|id| id.to_string().to_ascii_lowercase().contains("spotify"))
            .unwrap_or(false)
    }))
}

fn read_now_playing(s: &Session) -> windows::core::Result<NowPlaying> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let info = s.GetPlaybackInfo()?;
    let ctl = info.Controls()?;
    let tl = s.GetTimelineProperties()?;

    let playing = info.PlaybackStatus()? == Status::Playing;
    let start = tl.StartTime()?.Duration / 10_000;
    let end = tl.EndTime()?.Duration / 10_000;
    let pos = tl.Position()?.Duration / 10_000 - start;
    let updated = tl.LastUpdatedTime()?.UniversalTime / 10_000 - FILETIME_TO_UNIX_MS;

    Ok(NowPlaying {
        present: true,
        title: props.Title()?.to_string(),
        artist: props.Artist()?.to_string(),
        album: props.AlbumTitle()?.to_string(),
        duration_ms: (end - start).max(0),
        playing,
        position_ms: pos.max(0),
        // Spotify stamps each timeline report; a missing stamp means "now".
        anchor_at: if updated > 0 { updated } else { unix_ms_now() },
        can_seek: ctl.IsPlaybackPositionEnabled()?,
        can_prev: ctl.IsPreviousEnabled()?,
        can_next: ctl.IsNextEnabled()?,
    })
}

fn read_cover(s: &Session) -> windows::core::Result<Option<String>> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let Ok(thumb) = props.Thumbnail() else { return Ok(None) };
    let stream = thumb.OpenReadAsync()?.join()?;
    let size = stream.Size()? as u32;
    if size == 0 {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    let mime = stream.ContentType().map(|c| c.to_string()).unwrap_or_default();
    let mime = if mime.is_empty() { "image/jpeg".into() } else { mime };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Ok(Some(format!("data:{mime};base64,{b64}")))
}

/// Spotify sometimes publishes the new title a moment before the new art,
/// so the cover is read when the track changes and once more shortly after.
const COVER_RETRY_AFTER: u32 = 4; // polls (~1.6 s)

/// Get a fresh session manager after this many polls in a row without a
/// usable Spotify session (~10 s): a stale one can stay silent forever.
const RECONNECT_AFTER: u32 = 25;

pub fn spawn_poller(app: AppHandle, media: SharedMedia) {
    thread::spawn(move || {
        let mut mgr: Option<Manager> = None;
        let mut cover_retry: Option<u32> = None;
        let mut misses = 0u32;
        loop {
            thread::sleep(POLL);

            if misses >= RECONNECT_AFTER {
                misses = 0;
                mgr = None;
            }
            if mgr.is_none() {
                mgr = Manager::RequestAsync().and_then(|op| op.join()).ok();
            }
            let session = match mgr.as_ref().map(find_spotify) {
                Some(Ok(s)) => s,
                Some(Err(e)) => {
                    crate::log::write(&format!("[smtc] lost the media service, reconnecting: {e}"));
                    mgr = None;
                    None
                }
                None => None,
            };
            let now = match &session {
                // A transient read error keeps the last state instead of blinking.
                Some(s) => match read_now_playing(s) {
                    Ok(n) => {
                        misses = 0;
                        n
                    }
                    Err(_) => {
                        misses += 1;
                        continue;
                    }
                },
                None => {
                    misses += 1;
                    NowPlaying::default()
                }
            };

            let (changed, track_changed) = {
                let st = media.lock().unwrap();
                let prev = &st.now;
                let track_changed = prev.key() != now.key();
                // Ignore pure re-stamps of the same position so we do not
                // spam the frontend: only a new anchor or new state counts.
                let changed = prev != &now;
                (changed, track_changed)
            };
            if changed {
                media.lock().unwrap().now = now.clone();
                let _ = app.emit("now-playing", &now);
            }

            if track_changed {
                cover_retry = Some(0);
            }
            if let (Some(n), Some(s)) = (cover_retry, &session) {
                if n == 0 || n == COVER_RETRY_AFTER {
                    let key = format!("{}\u{1f}{}\u{1f}{}", now.title, now.artist, now.album);
                    let data_url = read_cover(s).ok().flatten();
                    let differs = {
                        let st = media.lock().unwrap();
                        st.cover.key != key || st.cover.data_url != data_url
                    };
                    if differs {
                        let cover = Cover { key, data_url };
                        media.lock().unwrap().cover = cover.clone();
                        let _ = app.emit("cover", &cover);
                    }
                }
                cover_retry = (n < COVER_RETRY_AFTER).then_some(n + 1);
            } else if session.is_none() {
                cover_retry = None;
            }
        }
    });
}

// ---------------------------------------------------------------- commands

#[derive(Clone, Copy)]
enum Action {
    Toggle,
    Next,
    Prev,
    Seek(i64),
}

fn run_action(action: Action) -> Result<bool, String> {
    let mgr = Manager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.to_string())?;
    let s = find_spotify(&mgr).map_err(|e| e.to_string())?.ok_or_else(|| tr("Spotify 沒有在執行", "Spotify is not running"))?;
    let op = match action {
        Action::Toggle => s.TryTogglePlayPauseAsync(),
        Action::Next => s.TrySkipNextAsync(),
        Action::Prev => s.TrySkipPreviousAsync(),
        Action::Seek(ms) => {
            let start = s
                .GetTimelineProperties()
                .and_then(|t| t.StartTime())
                .map(|t| t.Duration)
                .unwrap_or(0);
            s.TryChangePlaybackPositionAsync(start + ms.max(0) * 10_000)
        }
    };
    op.and_then(|o| o.join()).map_err(|e| e.to_string())
}

async fn dispatch(action: Action) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || run_action(action))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn media_toggle() -> Result<bool, String> {
    dispatch(Action::Toggle).await
}

#[tauri::command]
pub async fn media_next() -> Result<bool, String> {
    dispatch(Action::Next).await
}

#[tauri::command]
pub async fn media_prev() -> Result<bool, String> {
    dispatch(Action::Prev).await
}

#[tauri::command]
pub async fn media_seek(position_ms: i64) -> Result<bool, String> {
    dispatch(Action::Seek(position_ms)).await
}

/// Current state, for a frontend that (re)loaded after the last events.
#[tauri::command]
pub fn media_snapshot(media: State<SharedMedia>) -> (NowPlaying, Cover) {
    let st = media.lock().unwrap();
    (st.now.clone(), st.cover.clone())
}
