//! Where things live on disk, and the clock.
//!
//! `%APPDATA%\spalevoice` holds the app's own state: settings, history, usage,
//! the bubble's place and downloaded models.
//!
//! Tauri's own `app_data_dir()` is deliberately NOT used. It derives the folder
//! from the bundle identifier and would hand back
//! `%APPDATA%\com.spalestudio.spalevoice` — an empty directory beside the real
//! one, with the app apparently having forgotten every setting.

use std::path::{Path, PathBuf};

/// `%APPDATA%` (roaming). Electron's `app.getPath('appData')`.
pub fn roaming_app_data() -> PathBuf {
    if let Ok(p) = std::env::var("APPDATA") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    // Only reached on a profile with no APPDATA, which on Windows means
    // something is very wrong; the fallback keeps the app from panicking on the
    // first path it builds.
    std::env::var("USERPROFILE")
        .map(|h| PathBuf::from(h).join("AppData").join("Roaming"))
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// `%APPDATA%\spalevoice` — Electron's `app.getPath('userData')`. Holds
/// config.json, history.json, usage.json, bubble-bounds.json, models/ and the
/// `.env` that OUTRANKS the repo one.
///
/// LOWERCASE, AND VERIFIED ON DISK RATHER THAN GUESSED. Electron names the
/// folder after package.json's `name` ("spalevoice"), not after
/// electron-builder's `build.productName` ("SpaleVoice") — those are different
/// fields for different jobs, and only the first one reaches `getPath`. A
/// directory listing of %APPDATA% shows `spalevoice`, `spalestudio` and
/// `spalehub`, all lowercase. Windows would not have punished the wrong casing,
/// which is exactly why it was worth checking: it would have been wrong
/// everywhere and failed nowhere.
pub fn user_data_path() -> PathBuf {
    roaming_app_data().join("spalevoice")
}

pub fn data_file(name: &str) -> PathBuf {
    user_data_path().join(name)
}

/// Write a file in one piece: beside it first, then in its place. SpaleVoice can
/// be ended at any moment (an installer closes it), and a settings file cut off
/// halfway reads as no settings at all.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut beside = path.as_os_str().to_os_string();
    beside.push(".new");
    let beside = PathBuf::from(beside);
    let put = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&beside)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&beside, path)
    };
    put().or_else(|_| {
        // Something holds the old file open: better written the plain way than not.
        let _ = std::fs::remove_file(&beside);
        std::fs::write(path, bytes)
    })
}

/// Milliseconds since 1970, as JavaScript's `Date.now()`.
pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paths_are_the_electron_ones() {
        // Not the identifier-derived folder Tauri would pick on its own.
        assert!(
            user_data_path().ends_with("spalevoice"),
            "lowercase, as Electron writes it"
        );
    }
}
