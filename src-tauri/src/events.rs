//! The push half of the bridge.
//!
//! Under Electron every `webContents.send(channel, ...)` reached one window.
//! Here one `tauri::ipc::Channel` per window carries every event, tagged by
//! name, and the shim in `bridge.rs` routes it to whoever subscribed.
//!
//! `emit` was the alternative and it is the wrong tool: it serialises to JSON
//! and evaluates a JS string per delivery. SpaleVoice pushes a microphone level
//! roughly fifteen times a second for the whole length of a dictation, into a
//! window that is drawing an animation off it, and that is the one path where
//! the difference is visible.
//!
//! ADDRESSED, NOT ANNOUNCED — and for SpaleVoice this matters more than it did
//! for SpaleStudio, because the fan-out here is deliberately uneven. The
//! dictation triggers go to the ENGINE alone: broadcasting `dictation:toggle`
//! would have the settings window and the bubble each start their own recorder
//! against the same microphone. `splash:phase` goes to the splash. `popup:text`
//! goes to the popup. Only the broadcast-shaped ones — `config:changed`,
//! `settings:changed`, `account:state`, `voice:stateUpdate` — go to everybody.

use std::sync::Mutex;

#[derive(Default)]
pub struct Events(Mutex<Vec<(String, tauri::ipc::Channel<serde_json::Value>)>>);

impl Events {
    pub fn subscribe(&self, label: String, ch: tauri::ipc::Channel<serde_json::Value>) {
        self.0.lock().unwrap().push((label, ch));
    }

    /// Everyone listening.
    pub fn emit(&self, name: &str, payload: serde_json::Value) {
        self.deliver(name, payload, None);
    }

    /// ONE window, by label.
    pub fn emit_to(&self, label: &str, name: &str, payload: serde_json::Value) {
        self.deliver(name, payload, Some(label));
    }

    fn deliver(&self, name: &str, payload: serde_json::Value, only: Option<&str>) {
        let message = serde_json::json!({ "event": name, "payload": payload });
        let mut subs = self.0.lock().unwrap();
        // A window that has gone away leaves a channel that fails to send. Reaped
        // here rather than on window close, because a webview reload replaces the
        // channel without any close event and the dead one would accumulate for
        // the life of the process — one per reload, each getting a copy of every
        // microphone level.
        subs.retain(|(label, ch)| {
            if only.is_some_and(|want| want != label) {
                return true;
            }
            ch.send(message.clone()).is_ok()
        });
    }

    /// How many live subscriptions there are, for the boot log.
    pub fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}
