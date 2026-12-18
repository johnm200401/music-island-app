//! Interface language: Traditional Chinese or English. Follows Windows by
//! default; the tray menu can pin either one.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Auto,
    Zh,
    En,
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn apply(lang: Lang) {
    let english = match lang {
        Lang::Auto => !system_is_chinese(),
        Lang::Zh => false,
        Lang::En => true,
    };
    ENGLISH.store(english, Ordering::Relaxed);
}

/// Pick the text for the current language.
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) { en } else { zh }
}

/// "zh" / "en", for the page.
#[tauri::command]
pub fn get_language() -> &'static str {
    tr("zh", "en")
}

#[cfg(windows)]
fn system_is_chinese() -> bool {
    const LANG_CHINESE: u16 = 0x04;
    // SAFETY: plain query; the low 10 bits are the primary language.
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    id & 0x3ff == LANG_CHINESE
}

#[cfg(not(windows))]
fn system_is_chinese() -> bool {
    false
}
