//! EVERY BRIDGE CALL, IN ONE PLACE — `registerIpc()` from `src/main/index.ts`.
//!
//! One arm per method on `SpaleVoiceApi`. The names are the PRELOAD's method
//! names, not the IPC channel strings: the Proxy in `bridge.rs` forwards
//! whatever property the renderer touched, so `window.spaleVoice.getSettings()`
//! arrives here as `"getSettings"`.
//!
//! IT IS ASYNC, AND THAT IS NOT A STYLE CHOICE. A synchronous Tauri command runs
//! ON THE THREAD THAT OWNS THE EVENT LOOP. Half the arms here build a window,
//! and building a window from that thread deadlocks — it asks the event loop to
//! do work while it is in the middle of running this call. `async fn` puts the
//! whole dispatcher on a worker instead, where opening a window, waiting on a
//! network call and sleeping through a 700 ms paste are all merely slow.
//!
//! A METHOD THIS BUILD DOES NOT ANSWER IS AN ERROR, LOUDLY. The Electron preload
//! had ~140 methods; a Proxy cannot forget one, but it also cannot notice that
//! nothing is behind it. The fallthrough logs and returns an error rather than
//! resolving to `undefined`, because `undefined` reaches the renderer as a blank
//! screen with nothing in any log.

use serde_json::{json, Value};
use tauri::{AppHandle, Manager, Window};

use crate::relay::Source;

fn s(args: &[Value], i: usize) -> String {
    args.get(i).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn b(args: &[Value], i: usize) -> bool {
    args.get(i).and_then(Value::as_bool).unwrap_or(false)
}

fn f(args: &[Value], i: usize) -> f64 {
    args.get(i).and_then(Value::as_f64).unwrap_or(0.0)
}

/// When a piece of speech was spoken: the argument says how many milliseconds ago.
fn spoken(args: &[Value], i: usize) -> std::time::Instant {
    use std::time::{Duration, Instant};
    let ago = Duration::from_millis(f(args, i).clamp(0.0, 600_000.0) as u64);
    Instant::now().checked_sub(ago).unwrap_or_else(Instant::now)
}

pub fn dispatch(
    app: &AppHandle,
    window: &Window,
    method: &str,
    args: &[Value],
) -> Result<Value, String> {
    let out = match method {
        // ── engine ⇄ main ─────────────────────────────────────────────────────
        //
        // The engine renderer reporting that the recorder is live is the only
        // honest "app is ready" signal there is.
        "engineReady" => {
            crate::splash::set_phase(app, "ready");
            // A (re)started engine holds no state of its own yet, so the truth
            // is re-published here: a bubble left mid-arming by an engine that
            // died on the first tap settles back to what is actually happening
            // instead of spinning for the life of the process.
            let st = if crate::relay::dictating() { "recording" } else { "idle" };
            crate::relay::broadcast_voice_state(app, json!({ "state": st }));
            Value::Null
        }

        "transcribe" => {
            // Length first: an empty or tiny payload is the difference between
            // "the recorder heard nothing" and "the upload failed", and after
            // the fact there is no other way to tell.
            let wav = s(args, 0);
            crate::logline(&format!(
                "[engine] transcribe requested — {} base64 chars (~{} KB of wav), lang {:?}",
                wav.len(),
                wav.len() * 3 / 4 / 1024,
                s(args, 1)
            ));
            transcribe(app, &wav, &s(args, 1), spoken(args, 2))
        }

        "injectText" => {
            let r = crate::inject::inject_text(&s(args, 0));
            if r.ok {
                crate::logline("[inject] ok");
            } else {
                crate::logline(&format!(
                    "[inject] failed: {}",
                    r.error.clone().unwrap_or_default()
                ));
            }
            inject_result(&r)
        }

        // Per-segment buffering, plus the live insert.
        "outputSegment" => {
            // A segment that was already in flight when the person hit cancel.
            // It has been paid for and it is too late not to have recognised it,
            // but it does not get to appear in their document a second after
            // they said no.
            if crate::relay::cancelled() {
                crate::logline("[cancel] dropped a late segment");
                json!({ "ok": true })
            } else if crate::relay::for_agent() {
                crate::agent::hear(app, &s(args, 0), spoken(args, 1));
                json!({ "ok": true })
            } else {
                let text = s(args, 0);
                let mode = output_mode();
                crate::logline(&format!(
                    "[engine] segment: {} chars, mode {mode}",
                    text.chars().count()
                ));
                deliver(app, crate::output::segment(&text, &mode))
            }
        }

        // In a conversation with the AI: somebody began to speak, and the pause
        // after which what they said is a whole request.
        "dictationSpeaking" => {
            if crate::relay::for_agent() {
                crate::agent::speaking(app);
            }
            Value::Null
        }
        "dictationTurn" => {
            if crate::relay::for_agent() && !crate::relay::cancelled() {
                crate::agent::turn(app);
            }
            Value::Null
        }

        "dictationEnd" => {
            crate::logline("[engine] dictation ended");
            // Cancel already tore the session down; finalising would re-apply
            // the trailing-space trim and the Enter to text that is no longer
            // there.
            if crate::relay::cancelled() {
                crate::logline("[cancel] session closed");
                crate::relay::set_recording(app, false);
            } else if crate::relay::for_agent() {
                crate::agent::finish(app);
            } else {
                apply_finish(app, crate::output::finish(&output_mode()));
            }
            Value::Null
        }

        "micLevelPush" => {
            crate::relay::broadcast_mic_level(app, f(args, 0));
            Value::Null
        }

        "statePush" => {
            let state = args.first().cloned().unwrap_or(Value::Null);
            // The bubble turns red and says nothing else, so without this the
            // only record of a failure is a colour nobody can copy into a bug
            // report.
            if state.get("state").and_then(Value::as_str) == Some("error") {
                crate::logline(&format!(
                    "[engine] error: {}",
                    state.get("error").and_then(Value::as_str).unwrap_or("(no message)")
                ));
            }
            crate::logline(&format!(
                "[engine] state -> {}",
                state.get("state").and_then(Value::as_str).unwrap_or("?")
            ));
            // First, because it says whose recording this is.
            let now = state.get("state").and_then(Value::as_str).unwrap_or("").to_string();
            // `live` is a phrase that went wrong while the microphone stays open.
            let live = state.get("live").and_then(Value::as_bool) == Some(true);
            if !live {
                crate::relay::set_recording(app, now == "recording");
            }
            // The pill is native and draws its own state. A request to the AI
            // has another one, at the top of the screen, and neither the pill
            // nor the card on Home is about it: they show dictation.
            if crate::relay::asked_for_agent() {
                crate::bubble::voice_state("idle");
                crate::relay::broadcast_voice_state(app, json!({ "state": "idle" }));
                if now == "error" {
                    crate::agent::not_heard(app, live);
                }
            } else {
                if !now.is_empty() {
                    crate::bubble::voice_state(&now);
                }
                crate::relay::broadcast_voice_state(app, state);
            }
            crate::tray::refresh(app);
            Value::Null
        }

        // ── the bubble ────────────────────────────────────────────────────────
        "bubbleToggleDictation" => {
            crate::relay::toggle(app, Source::Bubble);
            Value::Null
        }
        // Hold-to-talk: pointer DOWN explicitly starts, pointer UP explicitly
        // stops. The same relays a held mouse-button hotkey uses, so the pill
        // and the button cannot drift apart. (The pill itself is native now —
        // bubblewin.rs — and calls relay directly; these arms remain for the
        // engine and for anything that still speaks the old bridge.)
        "bubbleCancel" => {
            crate::relay::cancel(app, "bubble");
            Value::Null
        }

        "bubbleHoldStart" => {
            crate::relay::hold_start(app, Source::Bubble);
            Value::Null
        }
        "bubbleHoldStop" => {
            crate::relay::hold_stop(app, Source::Bubble);
            Value::Null
        }

        // ── the forced dictation language ─────────────────────────────────────
        "setDictationLang" => {
            crate::relay::set_dictation_lang(app, &s(args, 0));
            Value::Null
        }
        "getDictationLang" => json!(crate::relay::dictation_lang()),

        // ── config / settings ─────────────────────────────────────────────────
        "openSettings" => {
            let _ = crate::panels::open_settings(app);
            Value::Null
        }
        "getConfig" | "checkApiStatus" => {
            crate::transcribe::refresh_api_status(app.clone());
            crate::config::public_config()
        },
        "setKey" => {
            crate::config::set_key(&s(args, 0));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "clearKey" => {
            crate::config::clear_key();
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "setElevenKey" => {
            crate::config::set_eleven_key(&s(args, 0));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "clearElevenKey" => {
            crate::config::clear_eleven_key();
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        // The optional key for the person's own server. Its address and model
        // name are ordinary settings and arrive through `patchSettings`.
        // The second argument, when there is one, is the saved server the key
        // belongs to; without it, the server in use.
        "setServerKey" => {
            crate::config::set_server_key_for(&s(args, 0), &s(args, 1));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "clearServerKey" => {
            crate::config::clear_server_key_for(&s(args, 0));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "switchServerKey" => {
            crate::config::switch_server_key(&s(args, 0), &s(args, 1));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "forgetServerKey" => {
            crate::config::forget_server_key(&s(args, 0));
            json!({ "ok": true })
        }
        // Which model a saved server really answers with (the one in use when
        // no id is given). Sends it one second of silence; blocks this worker
        // for as long as the server takes, which is why it is its own call.
        "checkServer" => json!(crate::transcribe::check_server(&s(args, 0))),
        // The models a saved server lists, to choose from. A read; no audio.
        "serverModels" => crate::transcribe::server_models(&s(args, 0)),
        "serverKeyIds" => {
            let ids: Vec<String> = args
                .first()
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            json!(crate::config::server_key_ids(&ids))
        }
        "setModel" => {
            crate::config::set_model(&s(args, 0));
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        "setMic" => {
            let id = s(args, 0);
            crate::config::set_mic(&id);
            if let Some(e) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
                e.emit_to("engine", "engine:setMic", json!(id));
            }
            crate::relay::broadcast_config(app);
            json!({ "ok": true })
        }
        // Shortcut profiles: (op, id, name). Answers the settings either way.
        "hotkeyProfile" => {
            let s = crate::config::settings();
            let arg = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or("");
            match crate::config::hotkey_profile_patch(&s, arg(0), arg(1), arg(2)) {
                Some(patch) => apply_settings_patch(app, &patch),
                None => s,
            }
        }
        "suspendHotkeys" => {
            crate::relay::suspend_hotkeys(app, b(args, 0));
            Value::Null
        }
        "setHotkey" => set_hotkey(
            app,
            &crate::hotkeys::accelerators(args.first()),
            args.get(1).and_then(Value::as_str).unwrap_or("hotkeyToggleRecord"),
        ),

        "getSettings" => crate::config::settings(),
        "patchSettings" => {
            let patch = args.first().cloned().unwrap_or(json!({}));
            apply_settings_patch(app, &patch)
        }

        // ── dictation from the Settings status card ───────────────────────────
        "toggleDictation" => {
            crate::relay::toggle(app, Source::Menu);
            Value::Null
        }

        // ── pause / the floating cloud ────────────────────────────────────────
        "togglePause" => {
            let now = !crate::relay::paused();
            crate::relay::set_paused(app, now);
            crate::tray::refresh(app);
            Value::Null
        }
        "setPaused" => {
            crate::relay::set_paused(app, b(args, 0));
            crate::tray::refresh(app);
            Value::Null
        }
        "showCloud" => {
            set_cloud_enabled(app, true);
            Value::Null
        }
        "hideCloud" => {
            set_cloud_enabled(app, false);
            Value::Null
        }
        "toggleCloud" => {
            let visible = crate::bubble::is_visible();
            set_cloud_enabled(app, !visible);
            Value::Null
        }
        "resetCloudPosition" => {
            let _ = crate::bubble::open(app);
            crate::bubble::reset_position(app);
            Value::Null
        }
        "listDisplays" => crate::bubble::list_displays(app),

        // ── version ───────────────────────────────────────────────────────────
        "updateGet" => json!({ "version": env!("CARGO_PKG_VERSION") }),
        "updateCheck" => crate::update::check(),
        "updateInstall" => {
            let progress = |percent: u32| {
                if let Some(e) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
                    e.emit_to(crate::panels::SETTINGS, "update:progress", json!({ "percent": percent }));
                }
            };
            match crate::update::install(&progress) {
                Ok(started) => {
                    if started {
                        // The answer reaches the window first, then the installer finds nothing to close.
                        let app = app.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(900));
                            app.exit(0);
                        });
                    }
                    json!({ "ok": started })
                }
                Err(error) => json!({ "ok": false, "error": error }),
            }
        }

        // ── local models ──────────────────────────────────────────────────────
        "modelsSystem" => serde_json::to_value(crate::localmodel::system_check())
            .map_err(|e| e.to_string())?,
        "modelsList" => serde_json::to_value(crate::localmodel::list_models())
            .map_err(|e| e.to_string())?,
        "modelDownload" => {
            let id = s(args, 0);
            let r = if id == crate::localmodel::ENGINE_ID {
                crate::localmodel::download_engine()
            } else {
                crate::localmodel::download_model(&id)
            };
            serde_json::to_value(r).map_err(|e| e.to_string())?
        }
        "modelDelete" => {
            let id = s(args, 0);
            let r = if id == crate::localmodel::ENGINE_ID {
                crate::localmodel::delete_engine()
            } else {
                crate::localmodel::delete_model(&id)
            };
            serde_json::to_value(r).map_err(|e| e.to_string())?
        }
        "modelCancel" => {
            crate::localmodel::cancel_model_download(&s(args, 0));
            Value::Null
        }
        // The whole-computer walk: start one, and how the last one went.
        "modelsScan" => Value::Bool(crate::localmodel::start_deep_scan()),
        "modelsScanStatus" => crate::localmodel::scan_status(),

        // ── local history ─────────────────────────────────────────────────────
        "historyList" => serde_json::to_value(crate::services::list_history())
            .map_err(|e| e.to_string())?,
        "historyDelete" => serde_json::to_value(crate::services::delete_history(&s(args, 0)))
            .map_err(|e| e.to_string())?,
        "historyClear" => serde_json::to_value(crate::services::clear_history())
            .map_err(|e| e.to_string())?,

        // ── usage / spend ─────────────────────────────────────────────────────
        "usageGet" => serde_json::to_value(crate::services::get_usage())
            .map_err(|e| e.to_string())?,
        "usageReset" => serde_json::to_value(crate::services::reset_usage())
            .map_err(|e| e.to_string())?,

        // ── the transcript popup ──────────────────────────────────────────────
        "popupCopy" => {
            crate::inject::clipboard_write(&s(args, 0));
            Value::Null
        }
        "popupInsert" => {
            crate::panels::close_popup(app);
            let r = crate::inject::inject_text(&s(args, 0));
            if !r.ok {
                crate::logline(&format!(
                    "[popup] insert failed: {}",
                    r.error.clone().unwrap_or_default()
                ));
            }
            Value::Null
        }
        "popupDismiss" => {
            crate::panels::close_popup(app);
            Value::Null
        }

        // ── AI control ────────────────────────────────────────────────────────
        // `agentCheck` starts Freefall once and waits for its answer, which is
        // why it is its own call.
        "agentCheck" => crate::agent::check(),
        // The models the maker, the plan or the server has. With a key that is
        // typed but not saved yet, for that one.
        "agentModels" => crate::agent::models(args.first().unwrap_or(&Value::Null), &s(args, 1)),
        // Waits for the person to sign in, in their browser.
        "agentSignIn" => crate::agent::sign_in(&s(args, 0)),
        "agentKeys" => json!(crate::config::agent_keys()),
        "setAgentKey" => {
            crate::config::set_agent_key(&s(args, 0), &s(args, 1));
            crate::agent::key_changed(app);
            json!({ "ok": true })
        }
        "agentApps" => json!(crate::agent::open_apps()),
        "agentState" => crate::agent::plate_state(),
        "agentAnswer" => {
            use crate::agent::Reply;
            let reply = if !b(args, 1) { Reply::No } else if b(args, 2) { Reply::Always } else { Reply::Yes };
            crate::agent::answer(app, &s(args, 0), reply);
            Value::Null
        }
        "agentStop" => {
            crate::agent::stop(app);
            Value::Null
        }
        "agentMute" => {
            crate::agent::mute(app);
            Value::Null
        }
        "agentDismiss" => {
            crate::agent::dismiss(app);
            Value::Null
        }
        // Where the pill is drawn, as [x, y, w, h] in CSS pixels.
        "agentArea" => {
            let rects: Vec<[f64; 4]> =
                args.first().and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
            crate::panels::cut_agent(app, &rects);
            Value::Null
        }

        // ── the network came and went ─────────────────────────────────────────
        "netOnline" => {
            crate::relay::set_online(app, b(args, 0));
            Value::Null
        }

        // ── misc ──────────────────────────────────────────────────────────────
        "quit" => {
            app.exit(0);
            Value::Null
        }
        "closeWindow" => {
            // The frameless windows draw their own X. An X that does nothing is
            // the one failure a person cannot work around, so a close that is
            // refused falls back to destroying the window, and says so.
            if let Err(e) = window.close() {
                crate::logline(&format!("[window] {} would not close: {e}", window.label()));
                crate::crash::problem(crate::crash::Problem::WindowCloseFailed, window.label(), Some("close"));
                if let Some(w) = app.get_webview_window(window.label()) {
                    let _ = w.destroy();
                }
            }
            Value::Null
        }
        // The drag shim's only call — see the app-region block in bridge.rs.
        // Native dragging is right for these windows: they are ordinary
        // focusable panels, and letting Windows move them gives snapping for
        // free. The bubble never reaches here; it cannot, being non-activating.
        "__startDrag" => {
            let _ = window.start_dragging();
            Value::Null
        }

        _ => {
            crate::logline(&format!("[bridge] NOT PORTED: {method}"));
            return Err(format!("{method} is not available in this build."));
        }
    };
    Ok(out)
}

// ─── The pieces the arms lean on ─────────────────────────────────────────────

fn inject_result(r: &crate::inject::InjectResult) -> Value {
    match &r.error {
        Some(e) => json!({ "ok": r.ok, "error": e }),
        None => json!({ "ok": r.ok, "typed": r.typed }),
    }
}

/// Push the settings `output.rs` needs into it.
///
/// It keeps its own copy on purpose — that is what makes it testable without a
/// config file — but NOTHING WAS EVER PUSHING ONE. It ran on its defaults for
/// the whole life of the port, so "add a space after", "press Enter after" and
/// the desktop notification were three switches that saved, redrew, and did
/// nothing. Found by walking every settings key and asking what acts on it.
pub fn sync_output_settings() {
    let s = crate::config::settings();
    let b = |k: &str, d: bool| s.get(k).and_then(Value::as_bool).unwrap_or(d);
    crate::output::set_settings(crate::output::Settings {
        add_space_after: b("addSpaceAfter", true),
        press_enter_after: b("pressEnterAfter", false),
        desktop_notification: b("desktopNotification", false),
    });
}

fn output_mode() -> String {
    crate::config::settings()
        .get("outputMode")
        .and_then(Value::as_str)
        .unwrap_or("insert")
        .to_string()
}

/// Perform what `output.rs` decided. It deliberately does not do this itself —
/// keeping the decision separate from the effect is what makes it testable.
fn deliver(app: &AppHandle, d: crate::output::Delivery) -> Value {
    use crate::output::Delivery;
    match d {
        Delivery::Inject(text) => {
            let r = crate::inject::inject_text(&text);
            if r.ok {
                crate::output::record_injected(r.typed.unwrap_or(0));
                // The session tail is NOT fed from here. `transcribe` already
                // recorded this utterance when it arrived; adding the typed
                // form as well showed the model every sentence twice.
                // SUCCESS IS LOGGED TOO, and it names the window. "Nothing was
                // written" and "it was written somewhere you were not looking"
                // are the same experience and completely different faults, and
                // without this line there is no way to tell them apart after
                // the fact.
                crate::logline(&format!(
                    "[output] typed {} chars into \"{}\"",
                    r.typed.unwrap_or(0),
                    crate::inject::target_title().unwrap_or_else(|| "?".into())
                ));
            } else {
                crate::logline(&format!(
                    "[output] segment failed: {}",
                    r.error.clone().unwrap_or_default()
                ));
                // The pill can only show a triangle, and this fault has an
                // instruction in it: where the words went.
                if r.error.as_deref().is_some_and(|e| e.contains("clipboard")) {
                    let sr = crate::config::settings().get("uiLanguage").and_then(Value::as_str) == Some("sr");
                    notify(if sr {
                        "Nije moglo da se upiše u polje. Tekst je u clipboardu, pritisnite Ctrl+V."
                    } else {
                        "Couldn't type into your text field. The text is on the clipboard: press Ctrl+V."
                    });
                }
            }
            inject_result(&r)
        }
        Delivery::Popup(text) => {
            crate::logline(&format!("[output] popup, {} chars", text.chars().count()));
            let _ = crate::panels::open_popup(app, &text);
            json!({ "ok": true })
        }
        Delivery::Clipboard(text) => {
            let ok = crate::inject::clipboard_write(&text);
            crate::logline(&format!(
                "[output] clipboard, {} chars, ok={ok}",
                text.chars().count()
            ));
            json!({ "ok": ok })
        }
        Delivery::Nothing => {
            crate::logline("[output] buffered — nothing delivered yet");
            json!({ "ok": true })
        }
    }
}

fn apply_finish(app: &AppHandle, finish: crate::output::FinishAction) {
    crate::logline(&format!(
        "[output] session end — backspace={} enter={} notify={}",
        finish.backspace,
        finish.enter,
        finish.notification.is_some()
    ));
    // Order matters and it is the Electron one: the trailing space goes first,
    // then Enter. Reversed, the space would be typed into the NEXT line.
    if finish.backspace {
        crate::inject::press_key(crate::inject::ControlKey::Backspace, 1);
    }
    if finish.enter {
        crate::inject::press_key(crate::inject::ControlKey::Enter, 1);
    }
    // Clipboard and popup modes hold their whole transcript until the session
    // ends; insert mode already typed it, segment by segment, and its delivery
    // is Nothing.
    let _ = deliver(app, finish.delivery);
    if let Some(body) = finish.notification {
        notify(&body);
    }
}

/// "Your dictation is ready" — silent, because the renderer owns the sounds.
fn notify(body: &str) {
    #[cfg(windows)]
    {
        use tauri_winrt_notification::{Duration, Sound, Toast};
        let _ = Toast::new("com.spalestudio.spalevoice")
            .title(crate::output::NOTIFICATION_TITLE)
            .text1(body)
            .sound(None::<Sound>)
            .duration(Duration::Short)
            .show();
    }
    #[cfg(not(windows))]
    let _ = body;
}

fn transcribe(app: &AppHandle, wav_base64: &str, lang: &str, spoken: std::time::Instant) -> Value {
    let asked = if lang.is_empty() { crate::relay::dictation_lang() } else { lang.to_string() };
    let settings = crate::config::settings();
    let model = settings.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let server_model = settings.get("serverModel").and_then(Value::as_str).unwrap_or("").to_string();
    // Held to what the selected model hears. The language is saved once for
    // every model, so Serbian chosen under Whisper is still the setting after a
    // switch to Parakeet — and Parakeet is then run in English rather than
    // refusing every sentence. The settings window shows the same choice.
    let use_lang = crate::langs::effective(&model, &server_model, &asked);
    if use_lang != asked {
        crate::logline(&format!("[transcribe] {asked} is not a language {model} hears; using {use_lang}"));
    }

    let Ok(wav) = crate::transcribe::decode_wav_base64(wav_base64) else {
        return json!({ "text": "", "error": "the recording could not be read" });
    };

    // The person's word list and, when they asked for it, the tail of what
    // they already said — the same two hints for a local model as for a
    // hosted one.
    let vocabulary = settings
        .get("customVocabulary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let options = crate::transcribe::Options {
        vocabulary: vocabulary.clone(),
        context: if settings.get("contextCarryover").and_then(Value::as_bool) == Some(true) {
            crate::relay::session_tail()
        } else {
            String::new()
        },
        // Until the person has said something this session, a sentence in the
        // script the answer should be written in. Not a setting: it is what
        // keeps "commit" from coming back as "komit".
        seed: crate::transcribe::script_seed(
            &use_lang,
            settings.get("uiLanguage").and_then(Value::as_str).unwrap_or("en"),
        ),
    };

    // A lone "allow" comes back as "hello", or as nothing. After the question
    // it answers, it comes back right, so the question is put in front of it.
    let answer = crate::relay::for_agent()
        && use_lang == "en"
        && crate::transcribe::wav_seconds(&wav) <= 3.5
        && crate::agent::asking(spoken);
    let sent = if answer { crate::agent::after_question(&wav) } else { Vec::new() };
    let heard = recognise(app, &model, if answer { &sent } else { &wav }, &use_lang, &options);
    let (mut raw_text, mut usage) = match heard {
        Ok(heard) => heard,
        Err(e) => return json!({ "text": "", "error": e }),
    };
    if answer {
        raw_text = crate::agent::spoken_answer(&raw_text);
    }

    // Auto-detect, and it came back in a language nobody dictates here. Asking
    // again with Serbian named costs one more request on the rare utterance
    // this happens to; not asking types a sentence in half-converted Russian.
    if use_lang == crate::langs::AUTO
        && crate::langs::supports(&model, &server_model, "sr")
        && crate::transcribe::foreign_cyrillic(&raw_text)
    {
        crate::logline("[transcribe] auto-detect answered in another language — asking again as Serbian");
        // A failure here keeps the first answer: it is wrong, and it is still
        // closer to what was said than nothing.
        if let Ok((again, more)) = recognise(app, &model, &wav, "sr", &options) {
            if !again.trim().is_empty() {
                raw_text = again;
            }
            usage = match (usage, more) {
                (Some(a), Some(b)) => Some(crate::transcribe::Usage {
                    seconds: match (a.seconds, b.seconds) {
                        (Some(x), Some(y)) => Some(x + y),
                        (x, y) => x.or(y),
                    },
                    cost: match (a.cost, b.cost) {
                        (Some(x), Some(y)) => Some(x + y),
                        (x, y) => x.or(y),
                    },
                }),
                (a, b) => a.or(b),
            };
        }
    }

    // whisper.cpp answers Serbian in Cyrillic, which was landing in Latin
    // documents; and it produces the family's stock "Thanks for watching" on
    // room tone exactly like its hosted cousins do. Both guards apply to both
    // paths — as does the third: the script sample handed straight back.
    //
    // Unless the language asked for is written in Cyrillic and is not Serbian:
    // Russian run through the Serbian alphabet comes out half Latin.
    let text = if crate::langs::keeps_cyrillic(&use_lang) {
        raw_text.trim().to_string()
    } else {
        crate::transcribe::cyr_to_lat(&raw_text)
    };
    if text.is_empty()
        || crate::transcribe::is_noise_for(&text, crate::transcribe::wav_seconds(&wav))
        || crate::transcribe::is_seed_echo(&text, options.seed)
    {
        return json!({ "text": "" });
    }
    // The word list, spelled the way the person wrote it: "spale voice" and
    // "Spale Voice" become "SpaleVoice", "github" becomes "GitHub". Every
    // model gets this, including the ones that cannot be shown the list.
    let text = crate::textproc::apply_vocabulary(&text, &vocabulary);

    // The model's own wording is carried forward, not the post-processed text —
    // the prompt should read like what actually preceded this audio. Not when
    // the session was thrown away while this was in flight: discarded words
    // must not prime the next sentence.
    if !crate::relay::cancelled() {
        crate::relay::append_session_tail(&text);
    }

    // The language actually SPOKEN, not the one saved in settings — they differ
    // the moment the tray language menu is used, and filler removal has to know
    // which of the two vocabularies it is reading.
    let stock_fillers = settings.get("fillerStock").and_then(Value::as_bool).unwrap_or(true);
    let own_fillers: Vec<String> = settings
        .get("fillerWords")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let processed = crate::textproc::process_transcript_with(
        &text,
        crate::textproc::ProcessOpts {
            remove_fillers: settings
                .get("removeFillers")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            auto_punctuation: settings
                .get("autoPunctuation")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            // The language actually SPOKEN, not the one saved in settings.
            language: crate::textproc::Lang::from_wire(&use_lang),
        },
        stock_fillers,
        &own_fillers,
    );

    crate::services::record_usage(
        usage.map(|u| crate::services::ProviderUsage {
            seconds: u.seconds,
            cost: u.cost,
        }),
        processed.chars().count() as f64,
    );

    if !processed.is_empty() {
        // THE TRANSCRIPT ITSELF DOES NOT GO IN THE LOG. `logline` does not just
        // print — it appends to boot.log and keeps a megabyte of it, so an
        // excerpt here writes what somebody dictated to disk on every utterance,
        // in plaintext, whether or not they turned "save history" off. Turning
        // that setting off is a person asking for their words not to be kept.
        // The count and the language are what a support question actually needs.
        crate::logline(&format!(
            "[transcribe] ok: {} chars, {use_lang}",
            processed.chars().count()
        ));
        // History is what was dictated; a request to the AI was not.
        if settings.get("saveHistory").and_then(Value::as_bool) != Some(false) && !crate::relay::for_agent() {
            crate::services::add_history(&processed, &use_lang);
        }
    }
    json!({ "text": processed })
}

/// One utterance through whichever model is selected, in the language named.
///
/// A model whose name starts with `local-` never leaves the machine: no
/// request, no key, no cost. Everything the caller does with the answer is
/// identical either way, because from there down a transcript is a transcript.
fn recognise(
    app: &AppHandle,
    model: &str,
    wav: &[u8],
    lang: &str,
    options: &crate::transcribe::Options,
) -> Result<(String, Option<crate::transcribe::Usage>), String> {
    if let Some(local_id) = model.strip_prefix("local-") {
        let hints = crate::localmodel::LocalHints {
            prompt: crate::transcribe::build_prompt(options),
            vocabulary: options.vocabulary.clone(),
        };
        return run_local(local_id, wav, lang, &hints).map(|t| (t, None)).map_err(|e| {
            crate::logline(&format!("[transcribe/local] {e}"));
            e
        });
    }
    let outcome = crate::transcribe::transcribe_with(wav, lang, options);
    crate::relay::broadcast_config(app);
    match outcome.error {
        Some(err) => {
            crate::logline(&format!("[transcribe] error: {err}"));
            Err(err)
        }
        None => Ok((outcome.text, outcome.usage)),
    }
}

/// whisper.cpp wants a file, and the engine hands us bytes.
fn run_local(
    model_id: &str,
    wav: &[u8],
    lang: &str,
    hints: &crate::localmodel::LocalHints,
) -> Result<String, String> {
    let dir = std::env::temp_dir().join("spalevoice");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("segment-{}.wav", crate::core::now_ms() as u64));
    std::fs::write(&path, wav).map_err(|e| e.to_string())?;
    let out = crate::localmodel::transcribe_local(model_id, &path, lang, hints);
    // The segment is somebody's speech. It does not stay in the temp folder a
    // moment longer than the transcription needs it.
    let _ = std::fs::remove_file(&path);
    out
}

fn set_cloud_enabled(app: &AppHandle, enabled: bool) {
    crate::config::patch_settings(&json!({ "cloudEnabled": enabled }));
    if enabled {
        let _ = crate::bubble::open(app);
    } else {
        crate::bubble::close(app);
    }
    crate::relay::broadcast_settings(app);
    crate::tray::refresh(app);
}

/// The bindings of one action, all of them at once. A binding that will not
/// register puts the whole list back rather than leaving it broken.
///
/// Only the actions that are held all the time can be checked this way: the
/// cancel key is claimed only while somebody is dictating, so Settings saves it
/// as a plain setting.
fn set_hotkey(app: &AppHandle, accels: &[String], key: &str) -> Value {
    if !crate::relay::HELD_HOTKEYS.contains(&key) {
        return json!({ "ok": false, "error": format!("\"{key}\" is not a hotkey that can be checked") });
    }
    let previous = crate::config::settings().get(key).cloned().unwrap_or(json!([]));
    // The field that captured these has stopped listening; saving them is the
    // end of the suspension, whichever of the two messages arrives first.
    crate::relay::end_suspension();

    crate::config::patch_settings(&json!({ key: accels }));
    crate::relay::register_all_hotkeys(app);
    let Some(accel) = accels.iter().find(|a| !crate::relay::hotkey_registered(app, a)) else {
        crate::tray::refresh(app);
        crate::relay::broadcast_config(app);
        crate::relay::broadcast_settings(app);
        return json!({ "ok": true });
    };

    // Restore the previous WORKING hotkeys. Leaving the new one in place would
    // mean a person who typed something the OS refuses ends up with a shortcut
    // that does nothing and no way to tell.
    crate::config::patch_settings(&json!({ key: previous }));
    crate::relay::register_all_hotkeys(app);
    let why = if crate::hotkeys::is_mouse_accelerator(accel) && !cfg!(windows) {
        "mouse buttons can only be used as hotkeys on Windows"
    } else {
        "already in use?"
    };
    json!({
        "ok": false,
        "error": format!(
            "Could not register \"{}\" ({why})",
            crate::hotkeys::pretty_accelerator(accel)
        ),
    })
}

/// Everything that has to happen when a setting changes, in the order the
/// Electron build did it.
pub fn apply_settings_patch(app: &AppHandle, patch: &Value) -> Value {
    let before = crate::config::settings();
    let after = crate::config::patch_settings(patch);

    let changed = |key: &str| before.get(key) != after.get(key);

    if changed("hotkeyToggleRecord")
        || changed("hotkeyToggleCloud")
        || changed("hotkeyPauseResume")
        || changed("hotkeyCancel")
        || changed("hotkeyAgent")
        || changed("hotkeyAgentMute")
        || changed("hotkeyAgentStop")
        || changed("agentEnabled")
        || changed("recordingMode")
    {
        crate::relay::end_suspension();
        crate::relay::register_all_hotkeys(app);
    }
    if changed("cloudEnabled") {
        if after.get("cloudEnabled").and_then(Value::as_bool) == Some(true) {
            let _ = crate::bubble::open(app);
        } else {
            crate::bubble::close(app);
        }
    }
    // The point of picking a screen or a corner is that the bubble moves to it
    // NOW, not on the next launch. A SIZE change is different: the bubble stays
    // where it is and grows around its own centre — see bubble::apply_size.
    if changed("cloudPosition") || changed("cloudDisplay") {
        crate::bubble::apply_placement(app);
    } else if changed("cloudSize") {
        crate::bubble::apply_size(app);
    }
    if changed("cloudAlwaysOnTop") {
        crate::bubble::set_always_on_top(
            app,
            after.get("cloudAlwaysOnTop").and_then(Value::as_bool).unwrap_or(true),
        );
    }
    if changed("cloudAutoHide") || changed("recordingMode") || changed("cloudSize") {
        crate::bubble::settings_changed(app);
    }
    if changed("theme") {
        // The chassis colour is native and set at creation, so a theme change
        // cannot repaint an open popup — it is thrown away instead and rebuilt
        // on the next transcript.
        crate::panels::close_popup(app);
        crate::panels::close_agent(app);
    }
    if after.as_object().is_some_and(|m| m.keys().any(|k| k.starts_with("agent") && changed(k))) {
        crate::agent::settings_changed(app);
    }
    if changed("showTray") || changed("startMinimized") {
        crate::tray::apply(app);
    }
    // The three switches output.rs owns. Pushed on every patch rather than only
    // when one of them changed: it is three booleans, and a missed push is a
    // switch that silently does nothing.
    sync_output_settings();
    if changed("startOnStartup") || changed("launchMinimized") {
        crate::startup::apply_from_settings();
    }

    crate::relay::broadcast_settings(app);
    crate::relay::broadcast_config(app);
    crate::tray::refresh(app);
    after
}
