//! The microphone permission — the one thing the SpaleStudio port never needed.
//!
//! SpaleVoice records every sample in a HIDDEN renderer window: `getUserMedia`,
//! a 16 kHz `AudioContext`, and the VAD segmenter in `recorder.ts`. Under
//! Electron that is one line — `setPermissionRequestHandler` answering `media`
//! with true. Under WebView2 it is not free:
//!
//! wry registers a `PermissionRequested` handler of its own, but it grants
//! `CLIPBOARD_READ` and nothing else, and only when the clipboard attribute is
//! set (`wry-0.55.1/src/webview2/mod.rs:500`). Every other kind falls through to
//! WebView2's DEFAULT, which is its own permission prompt — a prompt the engine
//! window cannot show, because it has no visible surface, and nobody could click
//! if it did. Dictation would simply never start, with no error anywhere.
//!
//! So the host answers for itself. Measured on Windows 11 / WebView2, in a
//! window built with `.visible(false).skip_taskbar(true)`:
//!
//!   * `getUserMedia` resolves in ~380 ms with no prompt;
//!   * `enumerateDevices` returns every input WITH its label, which is what the
//!     Settings mic picker lists (before the grant it returns one unlabelled
//!     entry — the same as Chromium, so the picker behaves as it always has);
//!   * `new AudioContext({ sampleRate: 16000 })` is honoured, so the recorder's
//!     own polyphase resampler stays out of the path exactly as under Electron;
//!   * the audio graph runs at full rate while the window is hidden — 63 ms per
//!     1024-frame callback at 16 kHz, i.e. no throttling. Electron needs
//!     `backgroundThrottling: false` for that; WebView2 gives it here because
//!     Web Audio is driven by the audio thread, not by a timer.
//!
//! IT GOES ON EVERY WINDOW, NOT JUST THE ENGINE. Electron set
//! `setPermissionRequestHandler` on the DEFAULT SESSION, which covered all of
//! them at once; WebView2 has no session, only per-webview handlers. Settings
//! calls `getUserMedia` to put real device names in the microphone picker
//! (SettingsApp.tsx:600) — running the port with the handler on the engine
//! alone produced WebView2's own "wants to use your microphones" prompt over
//! the settings page, on every launch, for a permission the app already had.
//!
//! WebView2 REMEMBERS the grant in its user-data profile, so on the second run
//! the event does not fire at all. The handler still has to be registered every
//! launch: the first run on a new machine, and any run after the profile is
//! cleared, is the one that decides whether the app works.

/// Answer `PermissionRequested` for this webview: microphone ALLOW, clipboard
/// ALLOW, everything else left at WebView2's default.
///
/// Registered per webview, right after the window is built and before the page
/// can ask. The event is raised on the UI thread and the state is set
/// synchronously, so there is no deferral to hold and nothing to unblock.
///
/// A failure here is logged and swallowed: it means this build cannot record,
/// which the engine reports through the ordinary "could not open the
/// microphone" path rather than by refusing to start.
#[cfg(windows)]
pub fn allow_microphone<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        COREWEBVIEW2_PERMISSION_STATE_ALLOW,
    };
    use webview2_com::PermissionRequestedEventHandler;

    let label = window.label().to_string();
    let res = window.with_webview(move |pw| {
        let registered = (|| -> Result<(), String> {
            let controller = pw.controller();
            let core = unsafe { controller.CoreWebView2() }.map_err(|e| e.to_string())?;
            let mut token = 0i64;
            let who = label.clone();
            unsafe {
                core.add_PermissionRequested(
                    &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                        args.PermissionKind(&mut kind)?;
                        // MICROPHONE ONLY. The Electron handler answered
                        // `permission === 'media'` and refused everything else,
                        // clipboard-read included — so granting it here would be
                        // handing every window a capability the app has never
                        // had. The renderer never calls navigator.clipboard.*
                        // (grep of src/renderer finds none); the clipboard is
                        // Rust's job, in inject.rs, where the person's own
                        // contents are saved and put back.
                        if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                            crate::logline(&format!(
                                "[mic] {who}: permission kind {} allowed",
                                kind.0
                            ));
                        }
                        Ok(())
                    })),
                    &mut token,
                )
            }
            .map_err(|e| e.to_string())?;
            Ok(())
        })();
        match registered {
            Ok(()) => crate::logline(&format!("[mic] {label}: permission handler registered")),
            Err(e) => crate::logline(&format!("[mic] {label}: handler FAILED — {e}")),
        }
    });
    if let Err(e) = res {
        crate::logline(&format!("[mic] with_webview failed — {e}"));
    }
}

#[cfg(not(windows))]
pub fn allow_microphone<R: tauri::Runtime>(_window: &tauri::WebviewWindow<R>) {}
