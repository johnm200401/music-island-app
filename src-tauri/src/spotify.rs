//! Spotify Web API: PKCE sign-in, token refresh, and the handful of
//! endpoints the island needs (queue, library, volume, seek, play).
//!
//! Live "now playing" still comes from SMTC (smtc.rs); this module is for
//! what SMTC cannot do. All responses are reduced to small, UI-shaped structs
//! here so the frontend never sees raw API JSON.

use std::{path::PathBuf, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Method, StatusCode};

use crate::lang::tr;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{Mutex, Notify},
    time::Instant,
};

const REDIRECT_PORT: u16 = 43821;
const REDIRECT_URI: &str = "http://127.0.0.1:43821/callback";
const SCOPES: &str = "user-read-playback-state user-modify-playback-state \
    user-read-currently-playing playlist-read-private playlist-read-collaborative \
    user-library-read user-library-modify user-read-recently-played";
const API: &str = "https://api.spotify.com/v1";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

// ---------------------------------------------------------------- state

struct Tokens {
    access: String,
    expires_at: Instant,
    refresh: String,
}

pub struct Spotify {
    http: reqwest::Client,
    store: PathBuf,
    /// Public identifier of the user's own Spotify developer app (not a
    /// secret; PKCE needs no client secret). Everyone brings their own: an
    /// app in Spotify's development mode only admits a handful of users.
    client_id: Mutex<Option<String>>,
    client_id_file: PathBuf,
    cancel_login: Notify,
    tokens: Mutex<Option<Tokens>>,
    /// Refresh token loaded from disk but not yet exchanged.
    saved_refresh: Mutex<Option<String>>,
    user_id: Mutex<Option<String>>,
    login: Mutex<()>,
    /// Held while tokens are replaced: two requests must never redeem the
    /// same refresh token, or the loser looks like a revoked sign-in.
    refreshing: Mutex<()>,
}

struct TokenError {
    /// Spotify rejected the refresh token / code itself.
    invalid_grant: bool,
    msg: String,
}

impl From<String> for TokenError {
    fn from(msg: String) -> Self {
        Self { invalid_grant: false, msg }
    }
}

impl Spotify {
    pub fn new(app: &AppHandle) -> Self {
        let dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("music-island"));
        let _ = std::fs::create_dir_all(&dir);
        let store = dir.join("spotify-token.bin");
        let saved = std::fs::read(&store)
            .ok()
            .and_then(|b| dpapi::unprotect(&b))
            .and_then(|b| String::from_utf8(b).ok());
        let config = app.path().app_config_dir().unwrap_or_else(|_| dir.clone());
        let _ = std::fs::create_dir_all(&config);
        let client_id_file = config.join("client-id.txt");
        let client_id = std::fs::read_to_string(&client_id_file).ok().and_then(|s| parse_client_id(&s));
        Self {
            client_id: Mutex::new(client_id),
            client_id_file,
            cancel_login: Notify::new(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .expect("http client"),
            store,
            tokens: Mutex::new(None),
            saved_refresh: Mutex::new(saved),
            user_id: Mutex::new(None),
            login: Mutex::new(()),
            refreshing: Mutex::new(()),
        }
    }

    async fn signed_in(&self) -> bool {
        self.client_id.lock().await.is_some()
            && (self.tokens.lock().await.is_some() || self.saved_refresh.lock().await.is_some())
    }

    async fn client_id(&self) -> Result<String, String> {
        self.client_id.lock().await.clone().ok_or_else(|| "NOT_SIGNED_IN".into())
    }

    fn persist(&self, refresh: &str) {
        if let Some(enc) = dpapi::protect(refresh.as_bytes()) {
            let _ = std::fs::write(&self.store, enc);
        }
    }

    pub async fn forget(&self) {
        // Wait out a running refresh, or it would sign us back in.
        let _guard = self.refreshing.lock().await;
        self.clear().await;
    }

    async fn clear(&self) {
        *self.tokens.lock().await = None;
        *self.saved_refresh.lock().await = None;
        *self.user_id.lock().await = None;
        let _ = std::fs::remove_file(&self.store);
    }

    // ------------------------------------------------------------ tokens

    async fn token_request(&self, form: &[(&str, &str)]) -> Result<Tokens, TokenError> {
        let res = self
            .http
            .post(TOKEN_URL)
            .form(form)
            .send()
            .await
            .map_err(|e| {
                crate::log::write(&format!("[spotify] cannot connect: {}", e.without_url()));
                "OFFLINE".to_string()
            })?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = body["error_description"].as_str().or(body["error"].as_str()).unwrap_or("");
            return Err(TokenError {
                invalid_grant: body["error"].as_str() == Some("invalid_grant"),
                msg: format!("{} ({status}) {msg}", tr("Spotify 授權失敗", "Spotify authorization failed")),
            });
        }
        let access = body["access_token"].as_str().ok_or_else(|| tr("回應缺少 access_token", "The response has no access_token").to_string())?.to_string();
        let expires = body["expires_in"].as_u64().unwrap_or(3600);
        // A refresh may or may not rotate the refresh token.
        let refresh = body["refresh_token"].as_str().map(str::to_string).unwrap_or_default();
        Ok(Tokens { access, expires_at: Instant::now() + Duration::from_secs(expires), refresh })
    }

    /// Call with `refreshing` held.
    async fn refresh_with(&self, refresh: String) -> Result<String, String> {
        let client_id = self.client_id().await?;
        let t = self
            .token_request(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", &client_id),
            ])
            .await;
        let mut t = match t {
            Ok(t) => t,
            Err(e) => {
                crate::log::write(&format!("[spotify] token refresh failed: {}", e.msg));
                // A revoked / expired refresh token means: signed out.
                if e.invalid_grant {
                    self.clear().await;
                    return Err("SIGNED_OUT".into());
                }
                return Err(e.msg);
            }
        };
        if t.refresh.is_empty() {
            t.refresh = refresh;
        } else {
            self.persist(&t.refresh);
        }
        let access = t.access.clone();
        *self.tokens.lock().await = Some(t);
        Ok(access)
    }

    /// The current access token, unless it is close to expiry or is the one
    /// Spotify just `rejected`.
    async fn usable_token(&self, rejected: Option<&str>) -> Option<String> {
        let toks = self.tokens.lock().await;
        toks.as_ref()
            .filter(|t| t.expires_at > Instant::now() + Duration::from_secs(60))
            .filter(|t| rejected != Some(t.access.as_str()))
            .map(|t| t.access.clone())
    }

    /// A valid access token, refreshing it when needed.
    async fn access_token(&self, rejected: Option<&str>) -> Result<String, String> {
        if let Some(t) = self.usable_token(rejected).await {
            return Ok(t);
        }
        let _guard = self.refreshing.lock().await;
        // Another request may have refreshed it while we waited.
        if let Some(t) = self.usable_token(rejected).await {
            return Ok(t);
        }
        let refresh = self.tokens.lock().await.as_ref().map(|t| t.refresh.clone());
        let refresh = match refresh {
            Some(r) => r,
            None => self.saved_refresh.lock().await.clone().ok_or("NOT_SIGNED_IN")?,
        };
        self.refresh_with(refresh).await
    }

    // ------------------------------------------------------------ requests

    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Option<Value>, String> {
        let mut rejected: Option<String> = None;
        for attempt in 0..2 {
            let token = self.access_token(rejected.as_deref()).await?;
            let mut req = self.http.request(method.clone(), format!("{API}{path}")).bearer_auth(&token).query(query);
            req = match &body {
                Some(b) => req.json(b),
                // Spotify wants a Content-Length on bodiless PUT/POST.
                None if method != Method::GET => req.header("Content-Length", "0"),
                None => req,
            };
            let res = req.send().await.map_err(|e| {
                crate::log::write(&format!("[spotify] cannot connect: {}", e.without_url()));
                "OFFLINE".to_string()
            })?;
            let status = res.status();
            if status == StatusCode::UNAUTHORIZED && attempt == 0 {
                rejected = Some(token);
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).unwrap_or("?");
                let path = without_id(path);
                crate::log::write(&format!("[spotify] rate limited on {path}, retry after {wait} s"));
                return Err(format!("RATE_LIMITED:{wait}"));
            }
            let text = res.text().await.unwrap_or_default();
            if !status.is_success() {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let reason = v["error"]["reason"].as_str().unwrap_or("");
                let msg = v["error"]["message"].as_str().unwrap_or("");
                // Signed in before a feature needed a new permission.
                if status == StatusCode::FORBIDDEN && msg.to_ascii_lowercase().contains("scope") {
                    return Err("NEED_RELOGIN".into());
                }
                let path = without_id(path);
                crate::log::write(&format!("[spotify] {method} {path} -> {status} {reason} {msg}"));
                return Err(if reason.is_empty() { format!("{status} {msg}") } else { reason.to_string() });
            }
            if text.trim().is_empty() {
                return Ok(None);
            }
            return Ok(serde_json::from_str(&text).ok());
        }
        Err(tr("Spotify 授權失敗", "Spotify authorization failed").into())
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, String> {
        Ok(self.call(Method::GET, path, query, None).await?.unwrap_or(Value::Null))
    }

    /// Player commands fail with NO_ACTIVE_DEVICE when Spotify is open but
    /// idle; retry once against this computer's Spotify.
    async fn player_cmd(
        &self,
        method: Method,
        path: &str,
        mut query: Vec<(&str, String)>,
        body: Option<Value>,
    ) -> Result<(), String> {
        match self.call(method.clone(), path, &query, body.clone()).await {
            Err(e) if e.contains("NO_ACTIVE_DEVICE") || e.starts_with("404") => {
                let id = self.pick_device().await?;
                query.push(("device_id", id));
                self.call(method, path, &query, body).await.map(|_| ())
            }
            r => r.map(|_| ()),
        }
    }

    async fn pick_device(&self) -> Result<String, String> {
        let v = self.get("/me/player/devices", &[]).await?;
        let devices = v["devices"].as_array().cloned().unwrap_or_default();
        let pick = devices
            .iter()
            .find(|d| d["is_active"].as_bool() == Some(true))
            .or_else(|| devices.iter().find(|d| d["type"].as_str() == Some("Computer")))
            .or_else(|| devices.first());
        pick.and_then(|d| d["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| "NO_ACTIVE_DEVICE".into())
    }

    async fn user_id(&self) -> Result<String, String> {
        if let Some(id) = self.user_id.lock().await.clone() {
            return Ok(id);
        }
        let me = self.get("/me", &[]).await?;
        let id = me["id"].as_str().ok_or_else(|| tr("無法取得帳號資料", "Cannot read your account"))?.to_string();
        *self.user_id.lock().await = Some(id.clone());
        Ok(id)
    }
}

// ---------------------------------------------------------------- UI shapes

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackOut {
    id: String,
    uri: String,
    title: String,
    artist: String,
    duration_ms: u64,
    explicit: bool,
    cover_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistOut {
    id: String,
    uri: String,
    name: String,
    subtitle: String,
    cover_url: Option<String>,
    liked: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerOut {
    volume: Option<u64>,
    supports_volume: bool,
    context_uri: Option<String>,
    shuffle: bool,
    /// Smart Shuffle (undocumented field; read-only: the API cannot turn it on).
    smart_shuffle: bool,
    /// Spotify allows changing it right now.
    can_shuffle: bool,
    can_repeat: bool,
    /// "off" / "context" / "track".
    repeat: String,
}

/// A path for the log, without the id of the user's playlist.
fn without_id(path: &str) -> &str {
    if path.starts_with("/playlists/") { "/playlists/…" } else { path }
}

/// Smallest image that is still at least `min` px wide (lists use ~34 px).
fn pick_image(images: &Value, min: u64) -> Option<String> {
    let imgs = images.as_array()?;
    let mut best: Option<(u64, &str)> = None;
    for i in imgs {
        let (Some(url), w) = (i["url"].as_str(), i["width"].as_u64().unwrap_or(0)) else { continue };
        let better = match best {
            None => true,
            Some((bw, _)) => (w >= min && (bw < min || w < bw)) || (bw < min && w > bw),
        };
        if better {
            best = Some((w, url));
        }
    }
    best.map(|(_, u)| u.to_string())
}

fn track_out(t: &Value) -> Option<TrackOut> {
    let uri = t["uri"].as_str()?;
    // Local files and podcast episodes have different shapes; keep what fits.
    let artist = t["artists"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "))
        .filter(|s| !s.is_empty())
        .or_else(|| t["show"]["name"].as_str().map(str::to_string))
        .unwrap_or_default();
    let images = if t["album"]["images"].is_array() { &t["album"]["images"] } else { &t["images"] };
    Some(TrackOut {
        id: t["id"].as_str().unwrap_or(uri).to_string(),
        uri: uri.to_string(),
        title: t["name"].as_str().unwrap_or("").to_string(),
        artist,
        duration_ms: t["duration_ms"].as_u64().unwrap_or(0),
        explicit: t["explicit"].as_bool().unwrap_or(false),
        cover_url: pick_image(images, 64),
    })
}

/// Playlist / library items wrap the track as `track` (or `item` in newer
/// API revisions).
fn item_track(item: &Value) -> Option<TrackOut> {
    let t = if item["track"].is_object() { &item["track"] } else { &item["item"] };
    track_out(t)
}

// ---------------------------------------------------------------- sign-in

fn random_b64(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("os random");
    URL_SAFE_NO_PAD.encode(buf)
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the browser shows after the sign-in.
fn page(ok: bool) -> String {
    let (mark, title, text) = if ok {
        ("✓", tr("已連結 Spotify", "Spotify is linked"), tr("可以關閉這個分頁了。", "You can close this tab."))
    } else {
        ("", tr("沒有完成連結", "Not linked"), tr("請回到動態島再試一次。", "Go back to the island and try again."))
    };
    format!(
        "<!doctype html><meta charset=utf-8><title>Music Island</title>\
<body style=\"font:16px 'Segoe UI','Microsoft JhengHei UI',sans-serif;background:#17131f;color:#fff;\
display:grid;place-items:center;height:100vh;margin:0\"><div style=text-align:center>\
<div style=font-size:42px>{mark}</div><h2>{title}</h2><p style=color:#aaa>{text}</p></div>"
    )
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, html: &str) {
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = stream.write_all(msg.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Wait for Spotify to redirect the browser back to us with `?code=`.
async fn wait_for_code(listener: TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
        let Some(query) = target.strip_prefix("/callback?") else {
            respond(&mut stream, "404 Not Found", "").await; // favicon etc.
            continue;
        };
        if query_param(query, "state").as_deref() != Some(state) {
            respond(&mut stream, "400 Bad Request", &page(false)).await;
            continue;
        }
        if let Some(code) = query_param(query, "code") {
            respond(&mut stream, "200 OK", &page(true)).await;
            return Ok(code);
        }
        respond(&mut stream, "200 OK", &page(false)).await;
        let why = query_param(query, "error").unwrap_or_default();
        return Err(if why == "access_denied" { tr("你取消了授權", "You declined the authorization").into() } else { format!("{}: {why}", tr("授權失敗", "Authorization failed")) });
    }
}

/// False if Windows has no program for it.
fn open_in_browser(url: &str) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (op, file) = (wide("open"), wide(url));
        // SAFETY: both strings are NUL-terminated and outlive the call.
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) as usize > 32
        }
    }
    #[cfg(not(windows))]
    false
}

// ---------------------------------------------------------------- commands

type Sp<'a> = State<'a, Spotify>;

#[tauri::command]
pub async fn spotify_status(sp: Sp<'_>) -> Result<bool, String> {
    Ok(sp.signed_in().await)
}

/// A Client ID is 32 hex digits.
fn parse_client_id(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

#[tauri::command]
pub async fn spotify_client_id(sp: Sp<'_>) -> Result<Option<String>, String> {
    Ok(sp.client_id.lock().await.clone())
}

/// Take the Client ID from the clipboard: the island never has keyboard
/// focus, so it cannot be typed. Anything else on the clipboard is ignored.
#[tauri::command]
pub async fn spotify_paste_client_id(app: AppHandle, sp: Sp<'_>) -> Result<String, String> {
    let id = crate::clipboard_text()
        .and_then(|s| parse_client_id(&s))
        .ok_or_else(|| tr("剪貼簿裡不是 Client ID（應該是 32 個英數字）", "That is not a Client ID (32 letters and digits)"))?;
    let old = sp.client_id.lock().await.clone();
    if old.as_ref().is_some_and(|o| *o != id) {
        sp.forget().await; // tokens belong to the app they were issued for
    }
    std::fs::write(&sp.client_id_file, &id).map_err(|e| format!("{}: {e}", tr("無法儲存 Client ID", "Cannot save the Client ID")))?;
    *sp.client_id.lock().await = Some(id.clone());
    let _ = app.emit("spotify-auth", sp.signed_in().await);
    Ok(id)
}

#[tauri::command]
pub fn spotify_cancel_login(sp: Sp<'_>) {
    sp.cancel_login.notify_waiters();
}

#[tauri::command]
pub async fn spotify_login(app: AppHandle, sp: Sp<'_>) -> Result<(), String> {
    let _guard = sp.login.try_lock().map_err(|_| tr("已經在等待瀏覽器授權了", "Already waiting for the browser").to_string())?;
    let client_id = sp.client_id().await?;

    let verifier = random_b64(64);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_b64(16);

    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
        .await
        .map_err(|e| format!("{} {REDIRECT_PORT}: {e}", tr("無法使用連接埠", "Cannot use port")))?;
    let url = reqwest::Url::parse_with_params(
        "https://accounts.spotify.com/authorize",
        &[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("scope", SCOPES),
            ("redirect_uri", REDIRECT_URI),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
            ("state", &state),
        ],
    )
    .map_err(|e| e.to_string())?;
    open_in_browser(url.as_str());

    // E.g. the browser only shows "INVALID_CLIENT" and never comes back.
    let code = tokio::select! {
        r = tokio::time::timeout(LOGIN_TIMEOUT, wait_for_code(listener, &state)) => {
            r.map_err(|_| tr("等待授權逾時", "Timed out waiting for the browser").to_string())??
        }
        _ = sp.cancel_login.notified() => return Err(tr("已取消連結", "Cancelled").into()),
    };

    let t = sp
        .token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ])
        .await
        .map_err(|e| e.msg)?;
    let _refreshing = sp.refreshing.lock().await;
    sp.persist(&t.refresh);
    *sp.saved_refresh.lock().await = Some(t.refresh.clone());
    *sp.tokens.lock().await = Some(t);
    let _ = app.emit("spotify-auth", true);
    Ok(())
}

#[tauri::command]
pub async fn spotify_logout(app: AppHandle, sp: Sp<'_>) -> Result<(), String> {
    sp.forget().await;
    let _ = app.emit("spotify-auth", false);
    // Cover art the browser part kept.
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.clear_all_browsing_data();
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueOut {
    current: Option<TrackOut>,
    queue: Vec<TrackOut>,
}

#[tauri::command]
pub async fn spotify_queue(sp: Sp<'_>) -> Result<QueueOut, String> {
    let v = sp.get("/me/player/queue", &[]).await?;
    Ok(QueueOut {
        current: track_out(&v["currently_playing"]),
        queue: v["queue"].as_array().map(|a| a.iter().filter_map(track_out).collect()).unwrap_or_default(),
    })
}

#[tauri::command]
pub async fn spotify_player(sp: Sp<'_>) -> Result<Option<PlayerOut>, String> {
    let v = sp.get("/me/player", &[]).await?;
    if v.is_null() {
        return Ok(None); // nothing active right now
    }
    let off = |what: &str| v["actions"]["disallows"][what].as_bool().unwrap_or(false);
    Ok(Some(PlayerOut {
        volume: v["device"]["volume_percent"].as_u64(),
        supports_volume: v["device"]["supports_volume"].as_bool().unwrap_or(true),
        context_uri: v["context"]["uri"].as_str().map(str::to_string),
        shuffle: v["shuffle_state"].as_bool().unwrap_or(false),
        can_shuffle: !off("toggling_shuffle"),
        can_repeat: !off("toggling_repeat_context") && !off("toggling_repeat_track"),
        smart_shuffle: v["smart_shuffle"].as_bool().unwrap_or(false),
        repeat: v["repeat_state"].as_str().unwrap_or("off").to_string(),
    }))
}

#[tauri::command]
pub async fn spotify_set_volume(sp: Sp<'_>, volume: u8) -> Result<(), String> {
    sp.player_cmd(Method::PUT, "/me/player/volume", vec![("volume_percent", volume.min(100).to_string())], None)
        .await
}

#[tauri::command]
pub async fn spotify_seek(sp: Sp<'_>, position_ms: u64) -> Result<(), String> {
    sp.player_cmd(Method::PUT, "/me/player/seek", vec![("position_ms", position_ms.to_string())], None).await
}

/// Jump `count` places ahead in the queue (the API has no "play queue item
/// N"; skipping is how Spotify's own clients do it).
#[tauri::command]
pub async fn spotify_skip(sp: Sp<'_>, count: u32) -> Result<(), String> {
    for i in 0..count.clamp(1, 50) {
        sp.player_cmd(Method::POST, "/me/player/next", vec![], None).await?;
        if i + 1 < count {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    Ok(())
}

fn songs(n: u64) -> String {
    format!("{n} {}", if n == 1 { tr("首歌", "song") } else { tr("首歌", "songs") })
}

#[tauri::command]
pub async fn spotify_playlists(sp: Sp<'_>) -> Result<Vec<PlaylistOut>, String> {
    let liked = sp.get("/me/tracks", &[("limit", "1".into())]).await?;
    let mut out = vec![PlaylistOut {
        id: "liked".into(),
        uri: String::new(),
        name: tr("已按讚的歌曲", "Liked Songs").into(),
        subtitle: songs(liked["total"].as_u64().unwrap_or(0)),
        cover_url: None,
        liked: true,
    }];
    let v = sp.get("/me/playlists", &[("limit", "50".into())]).await?;
    for p in v["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(uri)) = (p["id"].as_str(), p["uri"].as_str()) else { continue };
        let total = p["tracks"]["total"].as_u64().or(p["items"]["total"].as_u64());
        let owner = p["owner"]["display_name"].as_str().unwrap_or("");
        let subtitle = match total {
            Some(n) if owner.is_empty() => songs(n),
            Some(n) => format!("{owner} · {}", songs(n)),
            None => owner.to_string(),
        };
        out.push(PlaylistOut {
            id: id.into(),
            uri: uri.into(),
            name: p["name"].as_str().unwrap_or("").into(),
            subtitle,
            cover_url: pick_image(&p["images"], 64),
            liked: false,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn spotify_playlist_tracks(sp: Sp<'_>, id: String, offset: u32) -> Result<TracksPage, String> {
    // Both lists come in pages; the drawer shows one page at a time.
    let q = [("limit", PAGE.to_string()), ("offset", offset.to_string())];
    let v = if id == "liked" {
        sp.get("/me/tracks", &q).await?
    } else {
        match sp.get(&format!("/playlists/{id}/items"), &q).await {
            Ok(v) => v,
            Err(_) => sp.get(&format!("/playlists/{id}/tracks"), &q).await?,
        }
    };
    let raw = v["items"].as_array().cloned().unwrap_or_default();
    // Count raw items for the offset: unplayable / local ones are skipped below.
    let next = (!v["next"].is_null() && !raw.is_empty()).then(|| offset + raw.len() as u32);
    Ok(TracksPage { tracks: raw.iter().filter_map(item_track).collect(), next })
}

/// Spotify's design guidelines: at most 20 items in a set.
const PAGE: u32 = 20;

#[derive(Clone, Debug, Serialize)]
pub struct TracksPage {
    tracks: Vec<TrackOut>,
    /// Offset of the next page, if there is one.
    next: Option<u32>,
}

/// Play `track_uri` inside a playlist (or Liked Songs, given its visible
/// track list as fallback) so the rest of it keeps playing afterwards.
#[tauri::command]
pub async fn spotify_play(
    sp: Sp<'_>,
    playlist_id: String,
    playlist_uri: String,
    track_uri: String,
    fallback_uris: Vec<String>,
) -> Result<(), String> {
    let context = if playlist_id == "liked" {
        format!("spotify:user:{}:collection", sp.user_id().await?)
    } else {
        playlist_uri
    };
    let body = json!({ "context_uri": context, "offset": { "uri": track_uri } });
    if sp.player_cmd(Method::PUT, "/me/player/play", vec![], Some(body)).await.is_ok() {
        return Ok(());
    }
    // Some contexts refuse an offset; play the visible list from that track.
    let start = fallback_uris.iter().position(|u| *u == track_uri).unwrap_or(0);
    let uris: Vec<&String> = fallback_uris.iter().skip(start).take(100).collect();
    sp.player_cmd(Method::PUT, "/me/player/play", vec![], Some(json!({ "uris": uris }))).await
}

// ---------------------------------------------------------------- DPAPI

/// The refresh token is stored encrypted for the current Windows user.
mod dpapi {
    #[cfg(windows)]
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB},
    };

    #[cfg(windows)]
    fn run(data: &[u8], protect: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: input points at `data` for the call; the output buffer is
        // allocated by the system and released with LocalFree below.
        unsafe {
            let ok = if protect {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out)
            };
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }

    #[cfg(windows)]
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        run(data, true)
    }

    #[cfg(windows)]
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        run(data, false)
    }

    #[cfg(not(windows))]
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }

    #[cfg(not(windows))]
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
}

// ---------------------------------------------------------------- like / shuffle / repeat / devices

/// Is this track in the user's Liked Songs?
#[tauri::command]
pub async fn spotify_saved(sp: Sp<'_>, uri: String) -> Result<bool, String> {
    let v = sp.get("/me/library/contains", &[("uris", uri)]).await?;
    Ok(v[0].as_bool().unwrap_or(false))
}

/// Add the track to (or remove it from) Liked Songs.
#[tauri::command]
pub async fn spotify_set_saved(sp: Sp<'_>, uri: String, saved: bool) -> Result<(), String> {
    let method = if saved { Method::PUT } else { Method::DELETE };
    sp.call(method, "/me/library", &[("uris", uri)], None).await.map(|_| ())
}

#[tauri::command]
pub async fn spotify_shuffle(sp: Sp<'_>, state: bool) -> Result<(), String> {
    sp.player_cmd(Method::PUT, "/me/player/shuffle", vec![("state", state.to_string())], None).await
}

/// mode: "off" / "context" / "track".
#[tauri::command]
pub async fn spotify_repeat(sp: Sp<'_>, mode: String) -> Result<(), String> {
    if !matches!(mode.as_str(), "off" | "context" | "track") {
        return Err("bad repeat mode".into());
    }
    sp.player_cmd(Method::PUT, "/me/player/repeat", vec![("state", mode)], None).await
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOut {
    id: String,
    name: String,
    /// Spotify's device type: "Computer", "Smartphone", "Speaker", "TV"…
    kind: String,
    active: bool,
}

#[tauri::command]
pub async fn spotify_devices(sp: Sp<'_>) -> Result<Vec<DeviceOut>, String> {
    let v = sp.get("/me/player/devices", &[]).await?;
    Ok(v["devices"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|d| d["is_restricted"].as_bool() != Some(true))
                .filter_map(|d| {
                    Some(DeviceOut {
                        id: d["id"].as_str()?.to_string(),
                        name: d["name"].as_str().unwrap_or("?").to_string(),
                        kind: d["type"].as_str().unwrap_or("").to_string(),
                        active: d["is_active"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Move playback to another device and keep it playing there.
#[tauri::command]
pub async fn spotify_transfer(sp: Sp<'_>, id: String) -> Result<(), String> {
    let body = serde_json::json!({ "device_ids": [id], "play": true });
    sp.call(Method::PUT, "/me/player", &[], Some(body)).await.map(|_| ())
}

// ---------------------------------------------------------------- recently played / open

/// Recently played tracks, newest first, without repeats.
#[tauri::command]
pub async fn spotify_recent(sp: Sp<'_>) -> Result<Vec<TrackOut>, String> {
    let v = sp.get("/me/player/recently-played", &[("limit", "40".into())]).await?;
    let mut seen = std::collections::HashSet::new();
    Ok(v["items"]
        .as_array()
        .map(|a| a.iter().filter_map(item_track).filter(|t| seen.insert(t.id.clone())).take(20).collect())
        .unwrap_or_default())
}

/// Play a plain list of tracks (no playlist behind it).
#[tauri::command]
pub async fn spotify_play_uris(sp: Sp<'_>, uris: Vec<String>) -> Result<(), String> {
    let uris: Vec<&String> = uris.iter().take(100).collect();
    sp.player_cmd(Method::PUT, "/me/player/play", vec![], Some(json!({ "uris": uris }))).await
}

/// Open a track in the Spotify app (or a Spotify web link in the browser).
#[tauri::command]
pub fn spotify_open(uri: String) -> Result<(), String> {
    if !(uri.starts_with("spotify:") || uri.starts_with("https://open.spotify.com/") || uri.starts_with("https://developer.spotify.com/")) {
        return Err("not a Spotify link".into());
    }
    if !open_in_browser(&uri)
        && let Some(rest) = uri.strip_prefix("spotify:")
    {
        // No Spotify app: use the web player.
        open_in_browser(&format!("https://open.spotify.com/{}", rest.replace(':', "/")));
    }
    Ok(())
}
