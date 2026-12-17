// A Tauri app is a GUI program. Without this it is built as a CONSOLE program,
// so Windows gives it a black console window next to its real one — and every
// println! keeps it alive. Kept off in debug builds, where that console is where
// the logs are.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The settings tree is one big json! literal (config.rs), and serde_json's macro
// recurses once per key. The default 128 is not enough for a settings object
// this wide — and the error it produces names the macro, not the size, so it
// reads as a bug in serde_json rather than as a limit to raise.
#![recursion_limit = "512"]

//! SpaleVoice: the host process.
//!
//! It serves the same React renderer the Electron build served, in WebView2, and
//! installs the `window.spaleVoice` bridge the renderer already expects — every
//! method on `SpaleVoiceApi`, and the event channel that pushes back. Nothing on
//! the renderer side knows which host it is running under, and that is
//! deliberate: the parity this port is measured against is the renderer being
//! unable to tell.
//!
//! WHAT IS DIFFERENT FROM THE SPALESTUDIO PORT, AND IT IS ONE THING. SpaleVoice
//! records audio. Every sample is captured in a HIDDEN renderer window through
//! `getUserMedia` and Web Audio, and WebView2 does not hand that over for free
//! the way Electron's `setPermissionRequestHandler` does — see `mic.rs`, which
//! is the whole of the difference and is measured rather than assumed.
//!
//! The identifier is `com.spalestudio.spalevoice`, the same one the Electron
//! build sets with `app.setAppUserModelId`, and the data paths are the Electron
//! ones — see `core.rs`. Both builds read each other's state, which is what
//! makes this port testable against the real thing.

mod agent;
mod agent_apps;
mod boot;
mod bridge;
mod bubble;
mod bubblewin;
mod config;
mod core;
mod events;
mod hotkeys;
mod inject;
mod langs;
mod mic;
mod crash;
mod dispatch;
mod localmodel;
mod output;
mod panels;
mod relay;
mod services;
mod splash;
mod startup;
mod textproc;
mod transcribe;
mod tray;
mod trayi18n;
mod types;
mod update;

use std::sync::Arc;

/// stdout is block-buffered when it is not a terminal, so a redirected run shows
/// nothing until the process exits — which is indistinguishable from an app that
/// never called anything. Append straight to a file and flush.
///
/// The file lives in the profile rather than at a fixed path on this machine, so
/// a diagnostic worth having is still there on somebody else's computer.
pub fn logline(msg: &str) {
    use std::io::Write;
    // STAMPED, because half the questions this log gets asked are about time.
    // "The bubble feels slow" is not answerable by a list of things that
    // happened; it is answerable by how many milliseconds apart two of them
    // were. Local wall clock to the millisecond, which is what a person
    // comparing it against their own press needs.
    let msg = &format!("{} {msg}", clock());
    println!("{msg}");
    let _ = std::io::stdout().flush();
    // A TEST RUN MUST NOT WRITE INTO SOMEBODY'S PROFILE. The suite exercises the
    // crash reporter and the output router, both of which log — and on this
    // machine the profile it would log into belongs to the LIVE INSTALL. Found
    // by reading boot.log after a `cargo test` and seeing "uncaught — TypeError
    // (cargo test)" sitting in it.
    #[cfg(test)]
    let dir = std::env::temp_dir().join("spalevoice-test-logs");
    #[cfg(not(test))]
    let dir = core::user_data_path();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("boot.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        // Bounded, because this appends for the life of every run and nothing
        // else ever trims it.
        if f.metadata().map(|m| m.len()).unwrap_or(0) > 1_000_000 {
            drop(f);
            let _ = std::fs::write(&path, b"");
            let Ok(fresh) = std::fs::OpenOptions::new().append(true).open(&path) else { return };
            f = fresh;
        }
        let _ = writeln!(f, "{msg}");
    }
}

/// `HH:MM:SS.mmm`, local time, for the log prefix.
fn clock() -> String {
    let ms = core::now_ms() as i64 + local_offset_ms();
    let tod = ms.rem_euclid(86_400_000);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        tod / 3_600_000,
        (tod % 3_600_000) / 60_000,
        (tod % 60_000) / 1000,
        tod % 1000
    )
}

/// The machine's UTC offset in milliseconds.
///
/// Read once: it is asked on every log line, and a timezone does not change
/// while a dictation is in progress. Daylight saving moving under a long-running
/// tray app shifts the log by an hour and nothing else, which is a fair price
/// for not calling into the OS on every line.
#[cfg(windows)]
fn local_offset_ms() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        unsafe {
            let mut tz = TIME_ZONE_INFORMATION::default();
            // Bias is UTC = local + bias, in MINUTES, so local is UTC minus it.
            let kind = GetTimeZoneInformation(&mut tz);
            let extra = match kind {
                2 => tz.DaylightBias, // TIME_ZONE_ID_DAYLIGHT
                1 => tz.StandardBias, // TIME_ZONE_ID_STANDARD
                _ => 0,
            };
            -((tz.Bias + extra) as i64) * 60_000
        }
    })
}

#[cfg(not(windows))]
fn local_offset_ms() -> i64 {
    0
}

fn main() {
    logline("=== SpaleVoice (tauri) starting ===");
    logline(&format!("[boot] userData {}", core::user_data_path().display()));

    tauri::Builder::default()
        .manage(Arc::new(events::Events::default()))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            bridge::bridge,
            bridge::jslog,
            bridge::events_subscribe
        ])
        // ONE SPALEVOICE PER MACHINE. A second launch opens Settings on the
        // first rather than starting a second recorder against the same
        // microphone and the same hotkey.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            boot::second_instance(app);
        }))
        .setup(|app| {
            boot::run(app.handle());
            Ok(())
        })
        // A TRAY APP STAYS ALIVE WHEN ITS WINDOWS CLOSE. Without this, closing
        // Settings would take the whole program with it — the bubble, the
        // hotkey and the recorder — because Tauri, like Electron, exits when the
        // last window goes.
        .build(tauri::generate_context!())
        .expect("the Tauri host failed to start")
        .run(|_app, event| {
            match event {
                // Closing a window is not closing the app: a tray utility stays
                // alive when its windows go. `code.is_none()` is the difference
                // between "the last window closed" and somebody actually asking
                // to quit.
                tauri::RunEvent::ExitRequested { api, code, .. } => {
                    if code.is_none() {
                        api.prevent_exit();
                    } else {
                        crash::mark_quitting();
                    }
                }
                // Windows logging off or shutting down arrives here too, and it
                // kills everything underneath us the same way a Task Manager
                // kill does — so the crash reporter has to know this was
                // deliberate before the engine window disappears.
                tauri::RunEvent::Exit => crash::mark_quitting(),
                _ => {}
            }
        });
}
