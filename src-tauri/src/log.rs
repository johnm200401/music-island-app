//! Small persistent log (`island.log` in the app data dir) so problems that
//! happen while nobody is watching can be looked up later. Never log tokens.

use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// The file is moved to `island.log.old` once it grows past this.
const MAX_BYTES: u64 = 512 * 1024;
/// The same line is written at most this often (e.g. while offline).
const REPEAT_AFTER: Duration = Duration::from_secs(600);

static FILE: OnceLock<PathBuf> = OnceLock::new();
static RECENT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

pub fn init(dir: PathBuf) {
    let _ = fs::create_dir_all(&dir);
    let _ = FILE.set(dir.join("island.log"));
    std::panic::set_hook(Box::new(|info| write(&format!("[panic] {info}"))));
    write(&format!("[app] start v{}", env!("CARGO_PKG_VERSION")));
}

pub fn write(msg: &str) {
    eprintln!("{msg}");
    let Some(path) = FILE.get() else { return };
    // try_lock: logging must never block (or deadlock a panic hook).
    let Ok(mut guard) = RECENT.try_lock() else { return };
    let recent = guard.get_or_insert_with(HashMap::new);
    if recent.get(msg).is_some_and(|t| t.elapsed() < REPEAT_AFTER) {
        return;
    }
    if recent.len() > 200 {
        recent.clear();
    }
    recent.insert(msg.to_string(), Instant::now());

    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(path, path.with_extension("log.old"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {}", timestamp(), msg.replace(['\r', '\n'], " "));
    }
}

#[cfg(windows)]
fn timestamp() -> String {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    // SAFETY: GetLocalTime only fills the struct we own.
    let t = unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(not(windows))]
fn timestamp() -> String {
    String::new()
}

/// Script errors reported by the page.
#[tauri::command]
pub fn log_error(msg: String) {
    write(&format!("[ui] {}", msg.chars().take(600).collect::<String>()));
}
