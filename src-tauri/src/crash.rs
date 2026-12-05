//! What happens when something falls over: it is written to the log, and
//! nothing is sent anywhere.
//!
//! The engine window's revive path asks `is_quitting`, so a recorder that went
//! away because the program is closing is not rebuilt three seconds later.

use std::sync::atomic::{AtomicBool, Ordering};

static QUITTING: AtomicBool = AtomicBool::new(false);

/// The app is on its way out: called from `RunEvent::ExitRequested` and
/// `RunEvent::Exit`.
pub fn mark_quitting() {
    QUITTING.store(true, Ordering::SeqCst);
}

/// Whether the app is on its way out.
pub fn is_quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// A failure worth a line in the log. A code is never a sentence and never
/// carries a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A window refused to close when asked to.
    WindowCloseFailed,
    /// A page threw and nothing caught it.
    RendererUncaught,
    /// A promise on a page was rejected and nothing handled it.
    RendererRejection,
}

impl Problem {
    fn code(self) -> &'static str {
        match self {
            Problem::WindowCloseFailed => "window-close-failed",
            Problem::RendererUncaught => "renderer-uncaught",
            Problem::RendererRejection => "renderer-rejection",
        }
    }
}

/// Note one occurrence of `p` in `place`. Never fails, never opens a window.
pub fn problem(p: Problem, place: &str, error: Option<&str>) {
    crate::logline(&format!("[problem] {} in {place}{}", p.code(), error.map(|e| format!(" ({e})")).unwrap_or_default()));
}

/// A panic is logged WITHOUT stopping the unwind, and the default hook still
/// runs after it.
pub fn install_crash_handlers() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panicked".to_string());
        let place = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        crate::logline(&format!("[crash] panic at {place}: {message}"));
        previous(info);
    }));
}

/// A renderer window went away. Logged unless the app is quitting.
pub fn renderer_gone(label: &str, reason: &str, exit_code: i32) {
    if is_quitting() {
        return;
    }
    crate::logline(&format!("[crash] {label} gone: {reason}, exit code {exit_code}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_fixed_words() {
        assert_eq!(Problem::RendererUncaught.code(), "renderer-uncaught");
        assert_eq!(Problem::RendererRejection.code(), "renderer-rejection");
        assert_eq!(Problem::WindowCloseFailed.code(), "window-close-failed");
    }
}
