//! Start with Windows — `applyStartup()` in `src/main/index.ts`.
//!
//! Electron did this with `app.setLoginItemSettings({ openAtLogin, args })`,
//! which on Windows is one value under the user's Run key. There is no Tauri
//! equivalent, and this was simply MISSING from the port until a sweep of every
//! settings key found that `startOnStartup` was read by nothing at all: the
//! switch moved, the setting saved, and the app did not start with Windows.
//!
//! `launchMinimized` rides along as `--minimized`, because it is only ever true
//! about a launch Windows performed. `boot.rs` reads that flag and stays in the
//! tray; the splash suppresses itself on it too. A person who asked to start
//! quietly should not get a window over their desktop every morning.
//!
//! The path is written fresh on every launch, not once when the switch is
//! flipped — an update that moves the executable would otherwise leave the Run
//! key pointing at a file that is no longer there.

/// The value name under the Run key.
///
/// One name, used for both writing and deleting. Changing it would strand the
/// old value: the app would start twice, and turning the switch off would clear
/// only the new one.
#[cfg(windows)]
const VALUE_NAME: &str = "SpaleVoice";

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Put the app in the Run key, or take it out.
#[cfg(windows)]
pub fn apply(on: bool, minimized: bool) {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else {
                crate::logline("[startup] could not find our own path — leaving the Run key alone");
                return;
            };
            // Quoted, because %LOCALAPPDATA% contains the person's user name and
            // plenty of those have a space in them. An unquoted path there is a
            // command Windows splits in the wrong place.
            let mut command = format!("\"{}\"", exe.to_string_lossy());
            if minimized {
                command.push_str(" --minimized");
            }

            let mut key = HKEY::default();
            let created = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(RUN_KEY),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            );
            if created.is_err() {
                crate::logline("[startup] could not open the Run key");
                return;
            }
            // A REG_SZ is UTF-16 INCLUDING its terminator, and the length is in
            // BYTES. Getting either wrong writes a value Windows reads as
            // truncated or as trailing rubbish.
            let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            let wrote = RegSetValueExW(key, &HSTRING::from(VALUE_NAME), None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
            // RegSetValueExW answers a WIN32_ERROR, not a Result.
            if wrote.is_ok() {
                crate::logline(&format!("[startup] starts with Windows: {command}"));
            } else {
                crate::logline(&format!("[startup] could not write the Run key: {wrote:?}"));
            }
        } else {
            let mut key = HKEY::default();
            let opened = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(RUN_KEY),
                None,
                KEY_SET_VALUE,
                &mut key,
            );
            if opened.is_err() {
                // No Run key at all is the same as not being in it.
                return;
            }
            // A value that was never there deletes with an error, and that is
            // not a failure — it is the state we were asking for.
            let _ = RegDeleteValueW(key, &HSTRING::from(VALUE_NAME));
            let _ = RegCloseKey(key);
            crate::logline("[startup] does not start with Windows");
        }
    }
}

#[cfg(not(windows))]
pub fn apply(_on: bool, _minimized: bool) {}

/// Read the two settings and apply them. Called at boot and whenever either
/// changes — the same two triggers `index.ts` used.
pub fn apply_from_settings() {
    let s = crate::config::settings();
    let on = s
        .get("startOnStartup")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let minimized = s
        .get("launchMinimized")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    apply(on, minimized);
}

/// Read the Run value back, so a test can prove the write landed.
#[cfg(all(windows, test))]
fn current_value() -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), None, KEY_READ, &mut key)
            .is_err()
        {
            return None;
        }
        let name = HSTRING::from(VALUE_NAME);
        let mut size = 0u32;
        let probed = RegQueryValueExW(key, &name, None, None, None, Some(&mut size));
        if probed.is_err() || size == 0 {
            let _ = RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let read = RegQueryValueExW(key, &name, None, None, Some(buf.as_mut_ptr()), Some(&mut size));
        let _ = RegCloseKey(key);
        if read.is_err() {
            return None;
        }
        let wide: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|c| *c != 0)
            .collect();
        Some(String::from_utf16_lossy(&wide))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::*;

    /// The real thing, against the real Run key, leaving it exactly as found.
    ///
    /// `--ignored` because it touches the machine: run it deliberately with
    /// `cargo test --release startup -- --ignored --nocapture`. Without a test
    /// like this the only proof the switch works is reading the code, and the
    /// reason this module exists at all is that reading the code was how the
    /// setting went unimplemented in the first place.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn the_switch_really_writes_and_removes_the_run_value() {
        let before = current_value();

        apply(true, false);
        let on = current_value().expect("the value must exist after turning it on");
        assert!(on.starts_with('"'), "the path must be quoted: {on}");
        assert!(on.to_lowercase().contains("spalevoice"), "{on}");
        assert!(!on.contains("--minimized"), "not asked for: {on}");

        apply(true, true);
        let min = current_value().expect("still there");
        assert!(min.ends_with(" --minimized"), "{min}");

        apply(false, false);
        assert!(current_value().is_none(), "turning it off must remove the value");

        // Put the machine back exactly as it was.
        match before.as_deref() {
            Some(v) if v.ends_with(" --minimized") => apply(true, true),
            Some(_) => apply(true, false),
            None => apply(false, false),
        }
        assert_eq!(current_value(), before, "the registry must be left as found");
        println!("Run key round-trip verified; restored to {before:?}");
    }

    #[cfg(windows)]
    #[test]
    fn the_command_is_quoted_and_carries_minimized_only_when_asked() {
        // Not a registry test — the shape of the string, which is the part that
        // breaks. A user folder with a space in it is the common case, not the
        // exotic one.
        let exe = std::path::Path::new(r"C:\Users\Ana Marija\AppData\Local\Programs\SpaleVoice\SpaleVoice.exe");
        let quoted = format!("\"{}\"", exe.to_string_lossy());
        assert!(quoted.starts_with('"') && quoted.ends_with('"'));
        assert!(quoted.contains("Ana Marija"));
        let with = format!("{quoted} --minimized");
        assert!(with.ends_with(" --minimized"));
        // The flag goes OUTSIDE the quotes, or Windows hands it to us as part
        // of the path and we never see it as an argument.
        assert!(!with.contains("--minimized\""));
    }
}
