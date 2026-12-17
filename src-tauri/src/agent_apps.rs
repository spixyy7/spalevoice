//! Finding the app a person means, for AI control (agent.rs).
//!
//! The name comes from speech, so it is compared loosely: "spa studio" finds
//! SpaleStudio and "chrome" finds Google Chrome. What is open is looked at
//! first, then what the Start menu can open. Whether the AI may go there is not
//! decided here.

use std::cmp::Ordering;

/// An app that can be brought to the front, or opened.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// What people call it, the best name first. Never empty.
    pub names: Vec<String>,
    /// The program, when it is known before the app is open.
    pub exe: Option<String>,
    /// Its window, when it is open.
    pub hwnd: Option<isize>,
    /// What the Start menu opens it by.
    pub id: Option<String>,
}

// ─── Comparing names ─────────────────────────────────────────────────────────

fn words(s: &str) -> Vec<String> {
    split(s, false)
}

/// The words of a name, small. With `humps`, "SpaleStudio" is two of them.
fn split(s: &str, humps: bool) -> Vec<String> {
    let mut list = vec![String::new()];
    let mut before = ' ';
    for c in s.chars() {
        if !c.is_alphanumeric() || (humps && c.is_uppercase() && before.is_lowercase()) {
            list.push(String::new());
        }
        if c.is_alphanumeric() {
            list.last_mut().unwrap().extend(c.to_lowercase());
        }
        before = c;
    }
    list.retain(|w| !w.is_empty());
    list
}

/// How many letters have to change to turn one into the other.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let here = if x == y { before } else { 1 + before.min(row[j]).min(row[j + 1]) };
            before = row[j + 1];
            row[j + 1] = here;
        }
    }
    row[b.len()]
}

/// From 0 to 1, how much `said` sounds like this name.
fn alike(said: &[String], whole: &str) -> f64 {
    let name = words(whole);
    let (a, b) = (said.concat(), name.concat());
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let part = x.len().min(y.len()) as f64 / x.len().max(y.len()) as f64;
    // "chrome" for Google Chrome: whole words of the name.
    if x.len() >= 3 && name.windows(said.len()).any(|w| w == said) {
        return 0.9 + 0.05 * part;
    }
    // The beginning of a word in it, "calc" for Calculator. Not the middle of
    // one: "order" is no name for Steps Recorder.
    let parts = split(whole, true);
    if x.len() >= 4 && (0..parts.len()).any(|i| parts[i..].concat().starts_with(&a)) {
        return 0.75 + 0.1 * part;
    }
    if x.len() < 4 || y.len() < 4 {
        return 0.0; // two short words are always nearly the same
    }
    1.0 - distance(&x, &y) as f64 / x.len().max(y.len()) as f64
}

/// How well a name is heard anywhere in a sentence.
fn heard(sentence: &[String], name: &str) -> f64 {
    (1..=4.min(sentence.len()))
        .flat_map(|n| sentence.windows(n))
        .map(|w| alike(w, name))
        .fold(0.0, f64::max)
}

/// Did the person name this app in what they said?
pub fn named(sentence: &str, names: &[String]) -> bool {
    let said = words(sentence);
    names.iter().any(|n| heard(&said, n) >= 0.8)
}

/// Said with a name and not part of it.
const AROUND_A_NAME: [&str; 12] =
    ["the", "my", "app", "application", "program", "window", "browser", "aplikacija", "aplikaciju", "prozor", "u", "na"];

/// The app that fits best. A whole sentence has to fit better than a name, or
/// any word in it could open something.
fn best(wanted: &str, open: Vec<Found>, installed: Vec<Found>) -> Option<Found> {
    let mut said = words(wanted);
    let name = said.len() <= 5;
    if name && said.len() > 1 {
        said.retain(|w| !AROUND_A_NAME.contains(&w.as_str()));
    }
    let enough = if name { 0.72 } else { 0.86 };
    let rate = |f: &Found, head_start: f64| {
        let (score, long) = f
            .names
            .iter()
            .map(|n| (if name { alike(&said, n) } else { heard(&said, n) }, n.len()))
            .fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a });
        (score >= enough).then_some((score + head_start, long))
    };
    let mut fits: Vec<((f64, usize), Found)> = Vec::new();
    for (list, head_start) in [(open, 0.05), (installed, 0.0)] {
        fits.extend(list.into_iter().filter_map(|f| rate(&f, head_start).map(|r| (r, f))));
    }
    // Stable: of two windows that fit the same, the one further in front.
    fits.sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(Ordering::Equal));
    fits.into_iter().next().map(|(_, f)| f)
}

// ─── This computer ───────────────────────────────────────────────────────────

/// The app this name or sentence means, open or installed.
pub fn find(wanted: &str) -> Option<Found> {
    let open = sys::open();
    let mut found = best(wanted, open.clone(), sys::installed())?;
    if let Some(id) = &found.id {
        found.exe = sys::program_of(id);
        // Open already, under a longer name than it has in the Start menu.
        // Opening it there would give a second window.
        if let Some(here) = open.into_iter().find(|w| same(w, &found)) {
            return Some(here);
        }
    }
    Some(found)
}

/// Is this window the app the Start menu lists? By its program when that is
/// known, and by its name when it is not (Store apps).
fn same(window: &Found, listed: &Found) -> bool {
    match (&window.exe, &listed.exe) {
        (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => true,
        (_, Some(_)) => false,
        _ => window.names.iter().any(|n| listed.names.iter().any(|m| alike(&words(m), n) >= 0.8)),
    }
}

/// The names of what is open and may be used, for an AI that asked for
/// something that is not here.
pub fn open_names(may: impl Fn(&Found) -> bool) -> Vec<String> {
    let mut names: Vec<String> = sys::open().into_iter().filter(|f| may(f)).map(|f| f.names[0].clone()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Open an installed app and wait for its window.
pub fn launch(app: &Found) -> Option<Found> {
    sys::launch(app.id.as_deref()?);
    for _ in 0..60 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        // By name as well: what the Start menu starts is often only a launcher.
        let by_name = Found { exe: None, ..app.clone() };
        let here = sys::open().into_iter().find(|w| same(w, app) || same(w, &by_name));
        if here.is_some() {
            return here;
        }
    }
    None
}

pub use sys::bring_to_front;
pub use sys::{default_browser, open_site};

#[cfg(windows)]
mod sys {
    use super::{alike, words, Found};
    use windows::core::{BOOL, GUID, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName,
        SHGetKnownFolderItem, ShellExecuteW, KF_FLAG_DEFAULT, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, SW_SHOWNORMAL,
    };

    /// System.Link.TargetParsingPath: the program behind a Start menu entry.
    const TARGET: PROPERTYKEY =
        PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

    /// The desktop and the taskbar are windows of Explorer, and not what
    /// anybody means by File Explorer.
    const SHELL: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

    fn stem(path: &str) -> Option<String> {
        let path = std::path::Path::new(path);
        let exe = path.extension()?.eq_ignore_ascii_case("exe");
        exe.then(|| path.file_stem().map(|s| s.to_string_lossy().into_owned())).flatten()
    }

    /// The name a program gives itself, such as "Google Chrome" for chrome.exe.
    fn described(path: &str) -> Option<String> {
        let path = HSTRING::from(path);
        unsafe {
            let size = GetFileVersionInfoSizeW(&path, None);
            if size == 0 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            GetFileVersionInfoW(&path, None, size, data.as_mut_ptr() as *mut _).ok()?;
            let ask = |what: &str| {
                let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
                let found = VerQueryValueW(data.as_ptr() as *const _, &HSTRING::from(what), &mut at, &mut len);
                (found.as_bool() && !at.is_null() && len > 0).then_some((at as *const u16, len as usize))
            };
            // The language the strings are in: two words, then the text.
            let (lang, len) = ask(r"\VarFileInfo\Translation")?;
            if len < 4 {
                return None;
            }
            let (text, len) =
                ask(&format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", *lang, *lang.add(1)))?;
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            // Some programs state a length that runs on into the next entry.
            let text = text.split('\0').next().unwrap_or("").trim().to_string();
            (!text.is_empty()).then_some(text)
        }
    }

    fn title(h: HWND) -> String {
        unsafe {
            let mut buf = vec![0u16; GetWindowTextLengthW(h).max(0) as usize + 1];
            let n = GetWindowTextW(h, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..n])
        }
    }

    /// Every app with a window, the one in front first.
    pub fn open() -> Vec<Found> {
        unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
            let list = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
            unsafe {
                let mut cloaked = 0u32;
                let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let mut class = [0u16; 64];
                let n = GetClassNameW(h, &mut class).max(0) as usize;
                if IsWindowVisible(h).as_bool()
                    && cloaked == 0
                    && GetWindowTextLengthW(h) > 0
                    && pid != std::process::id()
                    && !SHELL.contains(&String::from_utf16_lossy(&class[..n]).as_str())
                {
                    list.push(h);
                }
            }
            BOOL(1)
        }
        let mut windows: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut windows as *mut _ as isize));
        }
        let mut apps: Vec<Found> = Vec::new();
        for h in windows {
            let hwnd = h.0 as isize;
            let Some(path) = crate::agent::path_of(hwnd) else { continue };
            let Some(exe) = stem(&path) else { continue };
            let mut names: Vec<String> = described(&path).into_iter().collect();
            names.push(exe.clone());
            // "Report - Word": the app signs its titles at the end. Only when
            // it looks like the program: the rest of a title is anybody's text.
            let title = title(h);
            let last = title.rsplit(['-', '—', '–', '|']).next().unwrap_or("").trim().to_string();
            if names.iter().any(|n| alike(&words(&last), n) >= 0.6) {
                names.push(last);
            }
            names.retain(|n| !n.is_empty());
            apps.push(Found { names, exe: Some(exe), hwnd: Some(hwnd), id: None });
        }
        apps
    }

    /// On a thread of its own: the shell wants COM set up its way.
    fn with_shell<T: Send + Default + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::spawn(move || unsafe {
            let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let out = work();
            if ready {
                CoUninitialize();
            }
            out
        })
        .join()
        .unwrap_or_default()
    }

    /// What the Start menu lists, Store apps included. Their programs are
    /// asked for one at a time (`program_of`): for all of them it takes a
    /// second and a half.
    pub fn installed() -> Vec<Found> {
        with_shell(|| unsafe { entries() }.unwrap_or_default())
    }

    /// The program behind a Start menu entry; none for a Store app.
    pub fn program_of(id: &str) -> Option<String> {
        let name = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
        with_shell(move || unsafe {
            let item: IShellItem2 = SHCreateItemFromParsingName(&name, None).ok()?;
            let raw = item.GetString(&TARGET).ok()?;
            let path = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0 as *const _));
            stem(&path?)
        })
    }

    unsafe fn entries() -> windows::core::Result<Vec<Found>> {
        unsafe fn text(item: &IShellItem, what: SIGDN) -> Option<String> {
            unsafe {
                let raw = item.GetDisplayName(what).ok()?;
                let text = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0 as *const _));
                text
            }
        }
        unsafe {
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut list = Vec::new();
            loop {
                let mut one = [None];
                if items.Next(&mut one, None).is_err() {
                    break;
                }
                let Some(item) = one[0].take() else { break };
                let (Some(name), Some(id)) =
                    (text(&item, SIGDN_NORMALDISPLAY), text(&item, SIGDN_PARENTRELATIVEPARSING))
                else {
                    continue;
                };
                let low = name.to_lowercase();
                if low.starts_with("uninstall") || id.starts_with("http") {
                    continue;
                }
                list.push(Found { names: vec![name], exe: None, hwnd: None, id: Some(id) });
            }
            Ok(list)
        }
    }

    pub fn launch(id: &str) {
        let what = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
        unsafe {
            ShellExecuteW(None, windows::core::w!("open"), &what, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }

    /// Ask Windows which browser handles HTTPS. Keep both the executable
    /// and the product name so the host can apply the same lists as for apps.
    pub fn default_browser() -> Option<Found> {
        use windows::core::{w, PWSTR};
        use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE};
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"),
                Some(PWSTR(buf.as_mut_ptr())), &mut len,
            )
        };
        if result.0 != 0 || len <= 1 || len as usize > buf.len() {
            return None;
        }
        let path = String::from_utf16(&buf[..len as usize - 1]).ok()?;
        let exe = stem(&path)?;
        if !matches!(exe.to_lowercase().as_str(), "brave" | "chrome" | "msedge" | "firefox" | "vivaldi" | "opera") {
            return None;
        }
        let names = vec![described(&path)?, exe.clone()];
        Some(Found { names, exe: Some(exe), hwnd: None, id: None })
    }

    pub fn open_site(url: &'static str) -> bool {
        let result = unsafe {
            ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
        };
        result.0 as isize > 32
    }

    /// In front, and restored when it was minimised. `false`: Windows kept
    /// another window there.
    pub fn bring_to_front(hwnd: isize) -> bool {
        let h = HWND(hwnd as *mut _);
        let there = || unsafe { GetForegroundWindow() } == h;
        crate::inject::focus_window(hwnd);
        if !there() {
            // Windows listens to whoever the person is using now.
            unsafe {
                let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let joined = front != 0 && front != me && AttachThreadInput(me, front, true).as_bool();
                let _ = BringWindowToTop(h);
                let _ = SetForegroundWindow(h);
                if joined {
                    let _ = AttachThreadInput(me, front, false);
                }
            }
        }
        for _ in 0..10 {
            if there() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        false
    }
}

#[cfg(not(windows))]
mod sys {
    use super::Found;
    pub fn open() -> Vec<Found> {
        Vec::new()
    }
    pub fn installed() -> Vec<Found> {
        Vec::new()
    }
    pub fn program_of(_: &str) -> Option<String> {
        None
    }
    pub fn launch(_: &str) {}
    pub fn default_browser() -> Option<Found> {
        None
    }
    pub fn open_site(_: &'static str) -> bool {
        false
    }
    pub fn bring_to_front(_: isize) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(names: &[&str], open: bool) -> Found {
        Found {
            names: names.iter().map(|n| n.to_string()).collect(),
            exe: Some(names[0].into()),
            hwnd: open.then_some(1),
            id: (!open).then(|| "id".into()),
        }
    }

    fn pick(wanted: &str) -> Option<String> {
        let open = vec![
            app(&["SpaleStudio"], true),
            app(&["Google Chrome", "chrome"], true),
            app(&["Windows Terminal Host", "WindowsTerminal", "Terminal"], true),
        ];
        let installed = vec![
            app(&["Calculator"], false),
            app(&["Microsoft Word"], false),
            app(&["WordPad"], false),
            app(&["Visual Studio Code"], false),
            app(&["Visual Studio"], false),
            app(&["Paint"], false),
            app(&["Google Chrome"], false),
            app(&["Steps Recorder"], false),
        ];
        best(wanted, open, installed).map(|f| format!("{}{}", f.names[0], if f.hwnd.is_some() { " (open)" } else { "" }))
    }

    #[test]
    fn a_name_is_found_as_it_was_heard() {
        for (said, found) in [
            ("Spa Studio", "SpaleStudio (open)"),
            ("spale studio", "SpaleStudio (open)"),
            ("chrome", "Google Chrome (open)"),
            ("the terminal", "Windows Terminal Host (open)"),
            ("Chrome browser", "Google Chrome (open)"),
            ("Kalkulator", "Calculator"),
            ("word", "Microsoft Word"),
            ("visual studio", "Visual Studio"),
            ("Visual Studio Code", "Visual Studio Code"),
            ("paint", "Paint"),
            ("calc", "Calculator"),
            ("steps recorder", "Steps Recorder"),
        ] {
            assert_eq!(pick(said).as_deref(), Some(found), "{said}");
        }
        for nothing in ["", "it", "Photoshop", "pa", "my documents", "Order", "the order window"] {
            assert_eq!(pick(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn a_whole_sentence_finds_only_what_it_clearly_names() {
        assert_eq!(pick("please open the calculator and add two and two").as_deref(), Some("Calculator"));
        assert_eq!(pick("go to spale studio and stop the first one").as_deref(), Some("SpaleStudio (open)"));
        assert_eq!(pick("write what I said into the second field please"), None);
    }

    #[test]
    fn an_app_the_person_did_not_name_is_told_apart() {
        let names = vec!["Microsoft Outlook".to_string(), "OUTLOOK".to_string()];
        assert!(named("write that to Ana in outlook", &names));
        assert!(!named("write that to Ana", &names));
        assert!(named("Focus on Spa Studio.", &["SpaleStudio".to_string()]));
    }

    /// What this PC answers; run by hand with `-- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn look_at_this_computer() {
        let t = std::time::Instant::now();
        for f in sys::open() {
            println!("open      {:?} {:?}", f.names.first(), f.exe);
        }
        let installed = sys::installed();
        println!("installed {} in {:?}", installed.len(), t.elapsed());
        for wanted in ["spa studio", "calculator", "brave", "file explorer", "terminal", "word", "discord", "settings"] {
            let t = std::time::Instant::now();
            let found = find(wanted).map(|f| (f.names[0].clone(), f.exe, f.hwnd.is_some()));
            println!("{wanted:14} {found:?} in {:?}", t.elapsed());
        }
    }
}
