//! THE BRIDGE — `window.spaleVoice`, and the one command behind it.
//!
//! The renderer is the Electron one, unchanged. It calls `window.spaleVoice.x()`
//! 129 times across 25 files and must not be able to tell which host answers.
//! Under Electron a preload script built that object out of `ipcRenderer.invoke`
//! and `ipcRenderer.send`; here an `initialization_script` installs a `Proxy`
//! that funnels every method into a single `invoke('bridge', {method, args})`,
//! and every `on*` into one event channel.
//!
//! WHY A PROXY RATHER THAN A LIST. There are ~140 methods on `SpaleVoiceApi`.
//! Writing them out would mean a second place to forget one, and a method that
//! is missing from a hand-written shim is `undefined` — which in the renderer is
//! "x is not a function" at the moment somebody presses a hotkey, not at build
//! time. The Proxy cannot forget.
//!
//! THREE SHAPES THAT ARE NOT ORDINARY CALLS, and each one is a real trap:
//!
//!   * `role()` MUST answer synchronously. `main.tsx:15` does
//!     `window.spaleVoice?.role?.() ?? 'engine'` and a Promise is TRUTHY, so
//!     returning one makes every window mount the ENGINE — a second microphone
//!     recorder in a window that was supposed to be showing settings. It is
//!     answered entirely in JS, from `location.search`, exactly as the preload
//!     did.
//!   * `on*` methods must return an UNSUBSCRIBE FUNCTION synchronously. The
//!     renderer stores the return value in a `useEffect` cleanup; a Promise
//!     there means the listener is never removed.
//!   * nothing may look thenable, or `await window.spaleVoice` hangs forever.

use std::sync::Arc;

use crate::events::Events;

/// The renderer's own errors, routed somewhere a terminal can see them.
///
/// `fault` is set only by the page's `error` and `unhandledrejection`
/// listeners (INIT below): something threw and nothing caught it. Those also
/// become a problem code — which window, and the error's CLASS name
/// (`TypeError`), never its message, which can quote anything on the page.
#[tauri::command]
pub fn jslog(window: tauri::Window, level: String, message: String, fault: Option<String>) {
    crate::logline(&format!("[renderer:{level}] {message}"));
    if let Some(name) = fault {
        crate::crash::problem(renderer_problem(&level), window.label(), Some(&name));
    }
}

fn renderer_problem(level: &str) -> crate::crash::Problem {
    if level == "reject" {
        crate::crash::Problem::RendererRejection
    } else {
        crate::crash::Problem::RendererUncaught
    }
}

// ─── THE NAVIGATION LOCK ─────────────────────────────────────────────────────
//
// `lockNavigation()` in windows.ts, and it is the load-bearing half of this
// port's security, not a formality.
//
// Every window here is granted the full bridge by `capabilities/default.json` —
// the microphone, the text injector, the clipboard, the account. That is
// correct for pages WE serve and catastrophic for any page we do not: a window
// that can be navigated somewhere else carries all of it to whatever loads
// next. The renderer never navigates on purpose, so anything that tries is
// either a bug or content that should not be there, and both answers are "no".
//
// Electron denied `window.open` outright and allowed navigation only to
// `file://`, `http://localhost:` and `devtools://`. The equivalents here are the
// embedded asset protocol in a release build and the Vite dev server in a dev
// one.

/// Whether the webview may navigate to `url`. Anything not served by this app
/// is refused.
pub fn navigation_allowed(url: &tauri::Url) -> bool {
    let ok = match url.scheme() {
        // What Tauri serves the embedded bundle from on Windows, and the
        // about:blank a webview starts on.
        "tauri" | "about" | "devtools" => true,
        // The dev server, and only ever on the loopback. `http://localhost:` was
        // the Electron rule; a bare `starts_with` on the string would also have
        // matched `http://localhost.evil.com`, which is why this asks the parsed
        // host instead.
        "http" | "https" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "tauri.localhost" | "[::1]")),
        _ => false,
    };
    if !ok {
        crate::logline(&format!("[security] navigation refused: {url}"));
    }
    ok
}

/// Channels are a special argument type, so the subscription cannot ride the
/// generic funnel.
#[tauri::command]
pub fn events_subscribe(
    window: tauri::Window,
    channel: tauri::ipc::Channel<serde_json::Value>,
    events: tauri::State<'_, Arc<Events>>,
) {
    let label = window.label().to_string();
    events.subscribe(label.clone(), channel);
    crate::logline(&format!("[bridge] {label} subscribed ({} live)", events.len()));
    if label == crate::panels::AGENT {
        crate::agent::tell_plate(&events);
    }
}

/// Every call the renderer makes, through one door.
///
/// ASYNC ON PURPOSE — see the header of `dispatch.rs`. A synchronous command
/// runs on the thread that owns the event loop, and half the arms behind this
/// one build a window.
#[tauri::command]
pub async fn bridge(
    app: tauri::AppHandle,
    window: tauri::Window,
    method: String,
    args: Vec<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let started = std::time::Instant::now();
    let out = crate::dispatch::dispatch(&app, &window, &method, &args);
    // ANYTHING A PERSON CAN FEEL IS LOGGED. A tap on the bubble that takes a
    // fifth of a second to do anything reads as a broken button, and after the
    // fact there is no way to tell a slow bridge from a slow microphone — so
    // the call that was slow says so, by name.
    //
    // The threshold is above the calls that are SUPPOSED to be slow: a paste
    // holds its worker for ~710 ms by design (inject.rs), and a transcription
    // waits on somebody else's server.
    let ms = started.elapsed().as_millis();
    if ms >= 120 && !matches!(method.as_str(), "transcribe" | "injectText" | "outputSegment"
        | "dictationEnd" | "modelDownload" | "modelDelete")
    {
        crate::logline(&format!("[bridge] SLOW: {method} took {ms} ms"));
    }
    out
}

/// Installed into every window before its page runs: `src/native/bridge-init.js`.
pub static INIT: &str = include_str!("../../src/native/bridge-init.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_nothing_caught_becomes_a_problem_code() {
        assert_eq!(renderer_problem("reject"), crate::crash::Problem::RendererRejection);
        assert_eq!(renderer_problem("error"), crate::crash::Problem::RendererUncaught);
    }
}
