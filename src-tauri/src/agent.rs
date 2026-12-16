//! AI CONTROL — a spoken request, carried out in one app by an AI.
//!
//! Off until somebody switches it on under Settings → AI control. Its key
//! records exactly like dictation does; what is said then goes to an AI instead
//! of into a text field, and the AI uses the app that was in front when the key
//! was pressed. The work is done by Freefall, a separate open source program
//! (`freefall talk`), which this module starts, talks to in lines of JSON, and
//! takes down again. Nothing of it runs while the feature is off.
//!
//! WHAT THE AI MAY DO IS DECIDED IN TWO PLACES, neither of them the AI's word.
//! Which app: here, before the microphone even opens (`allowed`). What in that
//! app: in Freefall, where every step is checked against the limits handed to
//! it at the start (`setup_of`). Changing any of those settings ends what is
//! running, so there is never a session left on the old rules.
//!
//! THE WORDS ARE NEVER LOGGED — not what was said, not the question, not the
//! reply. The log gets the app's program name, the kind of event and lengths.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

/// A conversation is kept open this long after the last request, so that
/// "and now divide it by nine" still knows what "it" is.
const IDLE: Duration = Duration::from_secs(120);

/// The id of our own question, whether the AI may go to another app.
const GOING: &str = "going";

/// Where a wrong step is hardest to take back, or where the window is full of
/// secrets. The list is the person's to change; this is what it starts as.
pub const BLOCKED_AT_FIRST: [&str; 16] = [
    "1Password", "Bitwarden", "KeePass", "KeePassXC", "LastPass", "Dashlane", "ProtonPass", "NordPass",
    "WindowsTerminal", "cmd", "powershell", "pwsh", "mintty", "wezterm-gui", "alacritty", "regedit",
];

// ─── What the settings say ───────────────────────────────────────────────────

pub fn enabled_in(s: &Value) -> bool {
    s.get("agentEnabled").and_then(Value::as_bool) == Some(true)
}

fn text<'a>(s: &'a Value, key: &str) -> &'a str {
    s.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// `Excel.exe`, `excel` and ` EXCEL ` are one program.
pub fn same_app(a: &str, b: &str) -> bool {
    let bare = |x: &str| {
        let x = x.trim().to_lowercase();
        x.strip_suffix(".exe").map(str::to_string).unwrap_or(x)
    };
    bare(a) == bare(b)
}

fn lists(s: &Value, key: &str, exe: &str) -> bool {
    s.get(key)
        .and_then(Value::as_array)
        .is_some_and(|l| l.iter().filter_map(Value::as_str).any(|a| same_app(a, exe)))
}

/// May the AI leave the app it was started in?
fn may_go(s: &Value) -> bool {
    s.get("agentSwitch").and_then(Value::as_bool) == Some(true)
}

/// The name of this program. Its own windows, with the limits in them, are
/// nothing the AI is ever sent to.
fn own() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// May the AI see this program at all? The never-list wins over the other one.
pub fn allowed(s: &Value, exe: &str) -> Result<(), &'static str> {
    if exe.is_empty() {
        return Err("no-app");
    }
    if lists(s, "agentBlockedApps", exe) {
        return Err("blocked");
    }
    if text(s, "agentAppsMode") == "listed" && !lists(s, "agentApps", exe) {
        return Err("unlisted");
    }
    Ok(())
}

/// The AI as `freefall talk` names it.
fn ai_of(s: &Value) -> String {
    match text(s, "agentAi") {
        "chatgpt" => "chatgpt".into(),
        "other" => text(s, "agentProvider").into(),
        _ => "claude".into(),
    }
}

/// Everything a session is started with. Two of these that differ are two
/// different sessions: see `ensure`.
pub fn setup_of(s: &Value, exe: &str) -> Value {
    let on = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(true);
    let kind = |k: &str| if text(s, k) == "ask" { "ask" } else { "never" };
    let names = |k: &str| s.get(k).filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([]));
    json!({
        "app": exe,
        "effort": text(s, "agentEffort"),
        // The whole screen, without the programs that are kept from it.
        "whole": text(s, "agentSight") == "screen",
        "never": names("agentBlockedApps"),
        // Windows' own frame around what is being looked at.
        "frame": s.get("agentFrame").and_then(Value::as_bool) == Some(true),
        "only": if text(s, "agentAppsMode") == "listed" { names("agentApps") } else { Value::Null },
        "switch": may_go(s),
        "ai": ai_of(s),
        "model": if text(s, "agentAi") == "claude" { text(s, "agentModel") } else { "" },
        "language": match text(s, "uiLanguage") {
            "sr" => "Serbian (Latin script)",
            "zh" => "Simplified Chinese",
            _ => "English",
        },
        "seconds": s.get("agentMaxMinutes").and_then(Value::as_i64).unwrap_or(2) * 60,
        "limits": {
            "pictures": on("agentPictures"),
            "press": on("agentPress"),
            "type": on("agentType"),
            "keys": on("agentKeys"),
            "scroll": on("agentScroll"),
            "send": kind("agentSend"),
            "delete": kind("agentDelete"),
            "pay": kind("agentPay"),
        },
    })
}

/// The program to start: the path from Settings, or `freefall` where a
/// terminal would find it. The PATH is walked by hand because `Command` only
/// ever looks for an .exe, and Freefall is often a small .cmd.
fn command_path(set: &str) -> Option<PathBuf> {
    let set = set.trim().trim_matches('"');
    if !set.is_empty() {
        return Some(PathBuf::from(set)).filter(|p| p.is_file());
    }
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".local").join("bin"));
    }
    dirs.iter()
        .filter(|d| d.is_absolute())
        .flat_map(|d| ["freefall.exe", "freefall.cmd"].map(|n| d.join(n)))
        .find(|p| p.is_file())
}

fn quiet(program: &PathBuf) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

// ─── The session ─────────────────────────────────────────────────────────────

struct Live {
    gen: u64,
    setup: Value,
    stdin: ChildStdin,
    /// Closing it ends the helper and everything the helper started.
    job: sys::Job,
    used: Instant,
}

impl Live {
    fn tell(&mut self, order: Value) -> bool {
        self.used = Instant::now();
        writeln!(self.stdin, "{order}").and_then(|_| self.stdin.flush()).is_ok()
    }

    /// Its input ends, which is its sign to close the app's sharing and go.
    /// Whatever is still there three seconds later goes with the job.
    fn end(self) {
        let Live { stdin, job, .. } = self;
        drop(stdin);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(job);
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Question {
    id: String,
    what: String,
    seconds: u64,
    asked: Instant,
}

// ─── What a conversation listens for besides requests ────────────────────────
// Only when it is all that was said. "Allow" is the word on the button and not
// a plain yes, which people say to each other all day.

const STOP_WORDS: [&str; 12] = [
    "stop", "stop it", "stop that", "stani", "zaustavi", "zaustavi se", "prekini", "dosta", "стани", "прекини", "停", "停止",
];
const END_WORDS: [&str; 8] = [
    "stop listening", "end conversation", "prestani da slušaš", "prestani da slusas", "kraj razgovora",
    "престани да слушаш", "停止聆听", "结束对话",
];
const ALLOW_WORDS: [&str; 6] = ["allow", "allow it", "dozvoli", "dozvoljavam", "дозволи", "允许"];
const NO_WORDS: [&str; 9] = ["no", "ne", "nemoj", "ne dozvoli", "не", "немој", "不", "不要", "不允许"];

/// An answer that comes sooner than this was said before the question could be
/// read, so it was meant for something else.
const READ_FIRST: Duration = Duration::from_secs(2);

/// A conversation nobody says anything in ends by itself: a microphone must
/// not stay open because it was forgotten.
const QUIET: Duration = Duration::from_secs(5 * 60);

/// What one recognised piece of speech asks for.
#[derive(Debug, PartialEq)]
enum Heard {
    /// It belongs to the request that is being spoken.
    Words,
    Stop,
    End,
    Answer(String, bool),
    Nothing,
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    gens: u64,
    /// The program in front when the key was pressed.
    target: String,
    /// The program that was in front when that was last decided.
    front: String,
    /// What was said in the recording that is running.
    said: String,
    /// The AI is working on a request.
    busy: bool,
    questions: VecDeque<Question>,
    /// Whoever waits for the answer to our own question, whether the AI may go
    /// to another app. Dropped with the request, which is a no.
    going: Option<Sender<bool>>,
    /// What the pill shows; "" while there is none. "starting" is a pill that
    /// is being opened and shows nothing yet: the microphone is not live, and
    /// it must not look as if it were.
    phase: &'static str,
    heard: String,
    reply: String,
    why: String,
    /// Words are for us: from the key until the last of them is sent or the
    /// recording is thrown away. One can still be on its way then.
    open: bool,
    /// The microphone is open for us.
    mic: bool,
    /// Open, but the person has closed it to what is said.
    muted: bool,
    /// A request is being spoken in a conversation: from its first word until
    /// the pause that ends it.
    speaking: bool,
    /// A conversation: the microphone stays open from one request to the next,
    /// and a pause sends what was said.
    talk: bool,
    talks: u64,
    /// The pause has come: what is in `said` is a whole request.
    ready: bool,
    /// How the request before ended, while the next one is listened for.
    after: &'static str,
    /// How many requests have ended, so that the pill can tell a new reply from
    /// the one it is already showing.
    ends: u64,
    /// When something was last said or done.
    last: Option<Instant>,
}

impl State {
    fn plate(&self) -> Value {
        json!({
            "phase": if self.questions.is_empty() { self.phase } else { "question" },
            "app": self.target,
            "heard": if self.phase == "listening" { &self.said } else { &self.heard },
            "text": self.reply,
            "why": self.why,
            "after": self.after,
            "ends": self.ends,
            // Said while the AI is at work on what was said before.
            "next": if self.busy { self.said.as_str() } else { "" },
            "mic": self.mic,
            "muted": self.muted,
            "speaking": self.speaking,
            "talk": self.talk,
            "question": self.questions.front().map(|q| json!({
                "id": q.id, "what": q.what, "seconds": q.seconds,
            })),
        })
    }

    /// Nothing is being worked on any more, and this is what there is to say.
    /// In a conversation it is said while the next request is listened for.
    fn settle(&mut self, phase: &'static str, reply: &str, why: &str) {
        self.busy = false;
        self.questions.clear();
        self.going = None;
        let over = matches!(phase, "done" | "failed" | "stopped" | "note");
        let listens = over && self.talk && self.mic;
        self.ends += over as u64;
        self.phase = if listens { "listening" } else { phase };
        self.after = if listens { phase } else { "" };
        self.reply = reply.into();
        self.why = why.into();
        self.last = Some(Instant::now());
    }

    /// The microphone is closed for good, whatever it was open for.
    fn hang_up(&mut self) {
        self.open = false;
        self.mic = false;
        self.muted = false;
        self.speaking = false;
        self.talk = false;
        self.ready = false;
        self.said.clear();
    }

    /// One recognised piece of speech.
    fn hear(&mut self, words: &str) -> Heard {
        let words = words.trim();
        if words.is_empty() || !self.open {
            return Heard::Nothing;
        }
        self.last = Some(Instant::now());
        if self.talk {
            let bare: String = words.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
            let bare = bare.split_whitespace().collect::<Vec<_>>().join(" ");
            let is = |list: &[&str]| list.contains(&bare.as_str());
            if bare.is_empty() {
                return Heard::Nothing;
            }
            if is(&END_WORDS) {
                return Heard::End;
            }
            if is(&STOP_WORDS) {
                // With nothing to stop it takes back what was being said.
                self.said.clear();
                return if self.busy { Heard::Stop } else { Heard::Nothing };
            }
            if let Some(q) = self.questions.front() {
                if is(&ALLOW_WORDS) || is(&NO_WORDS) {
                    let read = q.asked.elapsed() >= READ_FIRST;
                    return if read { Heard::Answer(q.id.clone(), is(&ALLOW_WORDS)) } else { Heard::Nothing };
                }
            }
        }
        if !self.said.is_empty() {
            self.said.push(' ');
        }
        self.said.push_str(words);
        self.ready = false;
        Heard::Words
    }

    /// The next request, when one was said to the end and nothing is being
    /// worked on.
    fn next(&mut self) -> Option<String> {
        if self.busy || !self.ready || self.said.is_empty() {
            return None;
        }
        self.ready = false;
        Some(std::mem::take(&mut self.said))
    }

    /// The microphone went on or off for a request. Answers whether there is
    /// something new to show. On a busy computer "on" can arrive seconds late,
    /// when the request is spoken, sent and being worked on: it counts only
    /// while the recording is still about to start.
    fn microphone(&mut self, on: bool) -> bool {
        match (on, self.phase) {
            (true, "starting") => {
                self.mic = true;
                self.settle("listening", "", "");
            }
            // The last words are still being recognised.
            (false, "listening") if !self.talk || self.speaking || !self.said.is_empty() => self.phase = "thinking",
            // A conversation that ended between two requests.
            (false, "listening") => self.settle("", "", ""),
            (false, _) if self.mic => {}
            _ => return false,
        }
        if !on {
            (self.mic, self.muted, self.speaking) = (false, false, false);
        }
        true
    }

    /// One line from the helper. Answers whether there is something new to show.
    fn take(&mut self, e: &Value) -> bool {
        let part = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let event = part("event");
        // What was already on its way when the request was stopped. The pill may
        // be listening to the next one by now, and must keep saying so.
        if !self.busy && !matches!(event.as_str(), "closed" | "gone") {
            return false;
        }
        match event.as_str() {
            "working" => {
                self.questions.clear();
                self.phase = "thinking";
                true
            }
            "doing" => {
                let first = self.phase == "thinking";
                if first {
                    self.phase = "working";
                }
                first
            }
            "question" => {
                let seconds = e.get("seconds").and_then(Value::as_u64).unwrap_or(60);
                self.questions.push_back(Question { id: part("id"), what: part("what"), seconds, asked: Instant::now() });
                // It is past thinking; not every AI says so by itself.
                self.phase = "working";
                true
            }
            "done" => {
                self.settle("done", &part("text"), "");
                true
            }
            "failed" => {
                self.settle("failed", "", &part("why"));
                true
            }
            "stopped" => {
                self.settle("stopped", "", "");
                true
            }
            "closed" | "gone" => {
                if let Some(l) = self.live.take() {
                    l.end();
                }
                let was_busy = self.busy;
                let why = part("why");
                if was_busy {
                    let phase = if why == "esc" { "stopped" } else { "failed" };
                    self.settle(phase, "", if why.is_empty() { "error" } else { &why });
                }
                was_busy
            }
            _ => false,
        }
    }
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default()))
}

/// May a session start here? Without an app it can, when the AI may go to one.
fn fits(s: &Value, exe: &str) -> Result<(), &'static str> {
    if exe.is_empty() && may_go(s) {
        return Ok(());
    }
    allowed(s, exe)
}

/// A session for this app under the settings as they are now: the one that is
/// open when it fits, a new one otherwise.
fn ensure(app: &AppHandle, st: &mut State) -> Result<(), &'static str> {
    let s = crate::config::settings();
    fits(&s, &st.target)?;
    let setup = setup_of(&s, &st.target);
    // Where the AI may go to other apps, it can also be taken to one, and
    // keeps what was said before (`submit`).
    let fits = |l: &Live| l.setup == setup || may_go(&s) && elsewhere(&l.setup, &setup);
    if st.live.as_ref().is_some_and(fits) {
        return Ok(());
    }
    if let Some(old) = st.live.take() {
        old.end();
    }
    let program = command_path(text(&s, "agentCommand")).ok_or("missing")?;
    let mut child = quiet(&program)
        .arg("talk")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            crate::logline(&format!("[agent] freefall did not start: {e}"));
            "missing"
        })?;
    let job = sys::Job::around(&child);
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("error");
    };
    st.gens += 1;
    let gen = st.gens;
    let mut live = Live { gen, setup: setup.clone(), stdin, job, used: Instant::now() };
    live.tell(setup);
    st.live = Some(live);
    crate::logline(&format!("[agent] session {gen} for {}", st.target));

    let a = app.clone();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout);
        let mut raw = Vec::new();
        while lines.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) {
            if let Ok(e) = serde_json::from_slice::<Value>(&raw) {
                hear_back(&a, gen, &e);
            }
            raw.clear();
        }
        let _ = child.wait();
        hear_back(&a, gen, &json!({ "event": "gone" }));
    });
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(20));
        let mut st = state().lock().unwrap();
        let Some(l) = st.live.as_ref().filter(|l| l.gen == gen) else { return };
        if !st.busy && !st.talk && l.used.elapsed() >= IDLE {
            crate::logline(&format!("[agent] session {gen} closed after a quiet while"));
            if let Some(l) = st.live.take() {
                l.end();
            }
            return;
        }
    });
    Ok(())
}

/// The same rules, for another app.
fn elsewhere(a: &Value, b: &Value) -> bool {
    let rules = |v: &Value| {
        let mut v = v.clone();
        v["app"] = Value::Null;
        v
    };
    rules(a) == rules(b)
}

fn hear_back(app: &AppHandle, gen: u64, e: &Value) {
    let word = |k: &str| e.get(k).and_then(Value::as_str);
    let mut esc = word("event") == Some("closed") && word("why") == Some("esc");
    let show = {
        let mut st = state().lock().unwrap();
        if st.live.as_ref().map(|l| l.gen) != Some(gen) {
            return; // a session that has been replaced has nothing more to say
        }
        if e.get("event").and_then(Value::as_str) == Some("app") && st.busy {
            let part = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (a, id, name, heard) = (app.clone(), part("id"), part("name"), st.heard.clone());
            // Finding, asking and opening all take their time.
            std::thread::spawn(move || go(&a, gen, &id, &name, &heard));
        }
        // Esc is pressed for a hundred other reasons while nothing is done here.
        esc &= st.busy;
        st.take(e)
    };
    crate::logline(&format!(
        "[agent] session {gen}: {}{}",
        e.get("event").and_then(Value::as_str).unwrap_or("?"),
        // A code such as "app" or "time". Longer ones are a program's own words.
        e.get("why").and_then(Value::as_str).filter(|w| w.len() <= 16).map(|w| format!(" ({w})")).unwrap_or_default(),
    ));
    if esc {
        // Twice Esc ends everything, so the conversation too.
        hang_up(app, "esc");
    }
    let next = go_on(app);
    if show || next {
        plate(app);
    }
}

// ─── To another app ──────────────────────────────────────────────────────────

/// The AI asks to go to an app. It may when the lists allow it and the person
/// named the app themselves; when they did not, they are asked, because then
/// it is the AI's idea, or that of something it read on the screen.
fn go(app: &AppHandle, gen: u64, id: &str, wanted: &str, heard: &str) {
    let s = crate::config::settings();
    let mut reply = json!({ "do": "app", "id": id, "ok": false });
    let open = || json!(crate::agent_apps::open_names(|f| enterable(&s, f).is_ok()));
    let from = state().lock().unwrap().target.clone();
    match may_go(&s).then(|| crate::agent_apps::find(wanted)).flatten() {
        None => {
            reply["why"] = json!("none");
            reply["open"] = open();
        }
        Some(found) => match enter(app, gen, &s, &found, heard, &from) {
            Ok((exe, front)) => {
                // Here already, so it may have meant another one.
                if same_app(&exe, &from) {
                    reply["open"] = open();
                }
                reply["ok"] = json!(true);
                reply["app"] = json!(exe);
                reply["front"] = json!(front);
            }
            Err(why) => reply["why"] = json!(why),
        },
    }
    let mut st = state().lock().unwrap();
    if !st.busy || st.live.as_ref().map(|l| l.gen) != Some(gen) {
        return; // stopped in the meantime
    }
    if reply["ok"] == json!(true) {
        st.target = reply["app"].as_str().unwrap_or("").to_string();
        if reply["front"] == json!(true) {
            st.front = st.target.clone();
        }
    }
    crate::logline(&match reply["why"].as_str() {
        Some(why) => format!("[agent] session {gen} did not change apps ({why})"),
        None => format!("[agent] session {gen} goes to {}", st.target),
    });
    let target = st.target.clone();
    if let Some(l) = st.live.as_mut() {
        l.setup["app"] = json!(target);
        l.tell(reply);
    }
}

/// No name the app goes by may be on the never-list. For the other list the
/// program counts, because a window can be called anything.
fn enterable(s: &Value, found: &crate::agent_apps::Found) -> Result<(), &'static str> {
    let names = || found.exe.iter().chain(&found.names);
    if names().any(|n| same_app(n, &own()) || allowed(s, n) == Err("blocked")) {
        return Err("blocked");
    }
    match &found.exe {
        Some(exe) => allowed(s, exe),
        None => allowed(s, &found.names[0]),
    }
}

fn enter(
    app: &AppHandle,
    gen: u64,
    s: &Value,
    found: &crate::agent_apps::Found,
    heard: &str,
    from: &str,
) -> Result<(String, bool), &'static str> {
    enterable(s, found)?;
    let here = found.hwnd.is_some() && found.exe.as_deref().is_some_and(|e| same_app(e, from));
    if !here && !crate::agent_apps::named(heard, &found.names) {
        let (tell, answer) = channel();
        {
            let mut st = state().lock().unwrap();
            if !st.busy || st.live.as_ref().map(|l| l.gen) != Some(gen) {
                return Err("stopped");
            }
            st.going = Some(tell);
            st.questions.push_back(Question {
                id: GOING.into(),
                what: format!("go to \"{}\"", found.names[0]),
                seconds: 60,
                asked: Instant::now(),
            });
            st.phase = "working";
        }
        plate(app);
        if answer.recv_timeout(Duration::from_secs(60)) != Ok(true) {
            let mut st = state().lock().unwrap();
            st.questions.retain(|q| q.id != GOING);
            drop(st);
            plate(app);
            return Err("no");
        }
    }
    let here = match found.hwnd {
        Some(_) => found.clone(),
        None => crate::agent_apps::launch(found).ok_or("none")?,
    };
    // What opened can be another program than the Start menu let on.
    enterable(s, &here)?;
    let (Some(hwnd), Some(exe)) = (here.hwnd, here.exe) else { return Err("none") };
    Ok((exe, crate::agent_apps::bring_to_front(hwnd)))
}

// ─── From the key to the request ─────────────────────────────────────────────

/// The key was pressed and the target window is captured. `false`: not in this
/// app, the window says why, and the microphone stays closed. With `talk` it
/// is a conversation that begins.
pub fn prepare(app: &AppHandle, talk: bool) -> bool {
    let refused = {
        let mut st = state().lock().unwrap();
        // Speaking again replaces whatever is still being done.
        if st.busy {
            if let Some(l) = st.live.as_mut() {
                l.tell(json!({ "do": "stop" }));
            }
        }
        st.hang_up();
        st.settle("starting", "", "");
        st.heard.clear();
        st.open = true;
        st.talk = talk;
        st.talks += 1;
        let s = crate::config::settings();
        aim(&s, &mut st);
        match fits(&s, &st.target) {
            Ok(()) => None,
            Err(why) => {
                st.talk = false;
                st.settle("note", "", why);
                Some(why)
            }
        }
    };
    if talk && refused.is_none() {
        watch_quiet(app);
    }
    crate::panels::place_agent(crate::inject::target_hwnd().and_then(sys::middle_of));
    let a = app.clone();
    // On its own thread either way: this runs where the hotkeys are served,
    // and neither building a window nor starting a program belongs there.
    std::thread::spawn(move || {
        if let Some(why) = refused {
            crate::logline(&format!("[agent] not here ({why})"));
            plate(&a);
            return;
        }
        {
            let a = a.clone();
            std::thread::spawn(move || plate(&a));
        }
        // Started while the person is still talking, so it is ready by the
        // time they are done. What goes wrong here is reported by `finish`.
        let _ = ensure(&a, &mut state().lock().unwrap());
    });
    refused.is_none()
}

/// The app the request is for: the one in front. An app that is kept from the
/// AI is not shared with it, but a request to go to another one can still be
/// spoken there.
fn aim(s: &Value, st: &mut State) {
    let exe = crate::inject::target_hwnd().and_then(sys::exe_of).unwrap_or_default();
    st.front = exe.clone();
    st.target = if may_go(s) && allowed(s, &exe).is_err() { String::new() } else { exe };
}

/// How long a pause sends what was said, when the key starts a conversation.
pub fn pause_ms() -> Option<u64> {
    let s = crate::config::settings();
    let talk = s.get("agentTalk").and_then(Value::as_bool) == Some(true);
    talk.then(|| s.get("agentPause").and_then(Value::as_u64).unwrap_or(2) * 1000)
}

/// Is a conversation going on?
pub fn talking() -> bool {
    state().lock().unwrap().talk
}

/// Is there something its own shortcuts are for, to mute and to stop?
pub fn active() -> bool {
    let st = state().lock().unwrap();
    st.mic || st.busy
}

fn watch_quiet(app: &AppHandle) {
    let a = app.clone();
    let mine = state().lock().unwrap().talks;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        let over = {
            let st = state().lock().unwrap();
            if !st.talk || st.talks != mine {
                return;
            }
            !st.busy && st.said.is_empty() && st.last.is_none_or(|t| t.elapsed() >= QUIET)
        };
        if over {
            hang_up(&a, "quiet");
            return;
        }
    });
}

/// End a conversation; nothing when there is none.
fn hang_up(app: &AppHandle, why: &str) {
    if talking() {
        crate::relay::cancel(app, why);
    }
}

/// Somebody began to speak.
pub fn speaking(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        if !st.mic || st.speaking {
            return;
        }
        st.speaking = true;
        st.last = Some(Instant::now());
    }
    plate(app);
}

/// One recognised piece of speech.
pub fn hear(app: &AppHandle, words: &str) {
    let heard = state().lock().unwrap().hear(words);
    match heard {
        Heard::Nothing => {}
        Heard::Words => {
            if talking() {
                plate(app); // what was understood shows while it is still being said
            }
        }
        Heard::Stop => stop(app),
        Heard::End => hang_up(app, "said so"),
        Heard::Answer(id, yes) => answer(app, &id, yes),
    }
}

/// The person has paused long enough for what they said to be a whole request.
/// It can also have been a noise, or a word that is already dealt with.
pub fn turn(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        if !st.talk {
            return;
        }
        st.speaking = false;
        st.ready = !st.said.is_empty();
    }
    go_on(app);
    plate(app);
}

/// Send the next request of a conversation if there is one. What was said
/// while the AI was working has waited for it to be done.
fn go_on(app: &AppHandle) -> bool {
    let mut st = state().lock().unwrap();
    let Some(said) = st.next() else { return false };
    // The person may have gone to another app since. Where they have not, the AI
    // stays where it is: that can be an app Windows kept in the background.
    crate::inject::capture_foreground_target();
    let front = crate::inject::target_hwnd().and_then(sys::exe_of).unwrap_or_default();
    if !same_app(&front, &st.front) && !same_app(&front, &own()) {
        aim(&crate::config::settings(), &mut st);
    }
    submit(app, &mut st, said);
    true
}

/// The microphone's own switch, on the pill and as a shortcut. Muted, nothing
/// that is said is recorded; what was said before is still a request.
pub fn mute(app: &AppHandle) {
    let muted = {
        let mut st = state().lock().unwrap();
        if !st.mic {
            return;
        }
        st.muted = !st.muted;
        st.last = Some(Instant::now());
        st.muted
    };
    crate::logline(&format!("[agent] microphone {}", if muted { "muted" } else { "open" }));
    crate::relay::mute(app, muted);
    plate(app);
}

/// The recording was thrown away.
pub fn forget(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        let was_ours = st.mic || st.talk;
        st.hang_up();
        if !st.busy && matches!(st.phase, "starting" | "listening" | "thinking") {
            st.settle("", "", "");
        } else if !was_ours {
            return;
        }
    }
    plate(app);
}

/// The microphone is live for a request, or is not any more.
pub fn listening(app: &AppHandle, on: bool) {
    {
        if !state().lock().unwrap().microphone(on) {
            return;
        }
    }
    plate(app);
}

/// The recorder or the speech model reported a fault while a request was being
/// spoken. Once the AI is at work a fault is not about the request any more.
/// With `live` the microphone is still open, and only this piece is lost.
pub fn not_heard(app: &AppHandle, live: bool) {
    {
        let mut st = state().lock().unwrap();
        if !live {
            st.hang_up();
        }
        if st.busy || !matches!(st.phase, "starting" | "listening" | "thinking") {
            return;
        }
        st.settle("failed", "", "hearing");
    }
    plate(app);
}

/// How loud the voice is, for the pill's halo.
pub fn level(app: &AppHandle, v: f64) {
    if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
        events.emit_to(crate::panels::AGENT, "agent:level", json!(v));
    }
}

/// The recording is over: what was said is the request.
pub fn finish(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        let (said, talk) = (std::mem::take(&mut st.said), st.talk);
        st.hang_up();
        if st.busy {
            // The conversation ended while the AI is at work. What was said
            // meanwhile is the last request of it.
            st.said = said;
            st.ready = true;
            drop(st);
            plate(app);
            return;
        }
        if talk && said.is_empty() {
            st.settle("", "", "");
            drop(st);
            plate(app);
            return;
        }
        if said.is_empty() {
            // A fault is already shown, or the recording was thrown away.
            if !matches!(st.phase, "starting" | "listening" | "thinking") {
                return;
            }
            st.settle("note", "", "nothing");
            drop(st);
            plate(app);
            return;
        }
        submit(app, &mut st, said);
    }
    plate(app);
}

fn submit(app: &AppHandle, st: &mut State, said: String) {
    crate::logline(&format!("[agent] a request of {} chars", said.chars().count()));
    let sent = ensure(app, st).and_then(|()| {
        let target = st.target.clone();
        let Some(l) = st.live.as_mut() else { return Err("error") };
        let mut order = json!({ "do": "ask", "text": said });
        if l.setup["switch"] == json!(true) {
            order["app"] = json!(target);
        }
        l.setup["app"] = json!(target);
        if l.tell(order) { Ok(()) } else { Err("error") }
    });
    st.heard = said;
    match sent {
        Ok(()) => {
            st.busy = true;
            st.phase = "thinking";
            st.after = "";
            st.last = Some(Instant::now());
        }
        Err(why) => st.settle("failed", "", why),
    }
}

pub fn stop(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        if !st.busy {
            drop(st);
            // Still talking: the button throws the recording away.
            crate::relay::cancel(app, "pill");
            return;
        }
        if let Some(l) = st.live.as_mut() {
            l.tell(json!({ "do": "stop" }));
        }
        st.said.clear();
        st.settle("stopped", "", "");
    }
    plate(app);
}

/// Yes or no to the question in front. Anything that is not a clear yes to the
/// question that is really being asked is a no, or nothing at all.
pub fn answer(app: &AppHandle, id: &str, yes: bool) {
    {
        let mut st = state().lock().unwrap();
        if st.questions.front().map(|q| q.id.as_str()) != Some(id) {
            return;
        }
        st.questions.pop_front();
        if id == GOING {
            if let Some(waiting) = st.going.take() {
                let _ = waiting.send(yes);
            }
        } else if let Some(l) = st.live.as_mut() {
            l.tell(json!({ "do": "answer", "id": id, "yes": yes }));
        }
    }
    crate::logline(&format!("[agent] the person said {}", if yes { "yes" } else { "no" }));
    plate(app);
}

/// A setting changed. A session that was started under other rules ends now,
/// also in the middle of a request: switching something off has to mean it.
pub fn settings_changed(app: &AppHandle) {
    if !enabled_in(&crate::config::settings()) {
        hang_up(app, "switched off");
    }
    let closed = {
        let mut st = state().lock().unwrap();
        let s = crate::config::settings();
        let fits = enabled_in(&s)
            && fits(&s, &st.target).is_ok()
            && st.live.as_ref().is_some_and(|l| l.setup == setup_of(&s, &st.target));
        if fits || st.live.is_none() {
            false
        } else {
            if let Some(l) = st.live.take() {
                l.end();
            }
            // The next request starts a session under the new rules.
            if st.talk && st.mic {
                st.settle("stopped", "", "");
            } else {
                st.settle("", "", "");
            }
            true
        }
    };
    if closed {
        crate::logline("[agent] settings changed, session closed");
        plate(app);
    }
}

// ─── The pill ────────────────────────────────────────────────────────

pub fn plate_state() -> Value {
    state().lock().unwrap().plate()
}

/// The pill's window gets what to show: at every change, and once when it
/// starts to listen. On a busy computer that is seconds after it was opened,
/// and a change in between would never reach it.
pub fn tell_plate(events: &crate::events::Events) {
    // One at a time, so that the newest state is also the last one sent.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap();
    events.emit_to(crate::panels::AGENT, "agent:state", plate_state());
}

fn plate(app: &AppHandle) {
    let now = plate_state();
    if now["phase"] == "" {
        // Told first, so it can leave the way it came; then its window goes,
        // unless it has been given something new to show in the meantime.
        let a = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(260));
            if plate_state()["phase"] == "" {
                crate::panels::close_agent(&a);
            }
        });
    } else if let Err(e) = crate::panels::open_agent(app) {
        crate::logline(&format!("[agent] its window did not open: {e}"));
    }
    if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
        tell_plate(&events);
    }
    crate::relay::agent_keys(app);
}

/// The pill's own X, or its time is up. Only a state that is over can be put
/// away; one that is running has Stop, and a question has its No.
pub fn dismiss(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        if !matches!(st.phase, "done" | "failed" | "note" | "stopped") || !st.questions.is_empty() {
            return;
        }
        st.settle("", "", "");
    }
    plate(app);
}

// ─── For Settings ────────────────────────────────────────────────────────────

/// Is Freefall here, and is the chosen AI signed in? `why` is a code; Settings
/// has the words. Takes a few seconds, and sends nothing anywhere but the one
/// sign-in question the AI's own program asks.
pub fn check() -> Value {
    let s = crate::config::settings();
    let no = |why: &str| json!({ "ok": false, "why": why });
    let ai = ai_of(&s);
    if ai.is_empty() {
        return no("bad-ai");
    }
    let Some(program) = command_path(text(&s, "agentCommand")) else { return no("missing") };
    let child = quiet(&program)
        .args(["talk", "--check", &ai])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = child else { return no("missing") };
    let job = sys::Job::around(&child);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = rx.recv_timeout(Duration::from_secs(40));
    drop(job);
    let Ok(Ok(out)) = out else { return no("slow") };
    let last = String::from_utf8_lossy(&out.stdout);
    last.lines()
        .rev()
        .find_map(|l| serde_json::from_str::<Value>(l).ok().filter(Value::is_object))
        // A Freefall from before `talk` prints its usage instead.
        .unwrap_or_else(|| no("old"))
}

/// The program file behind a window.
pub fn path_of(hwnd: isize) -> Option<String> {
    sys::path_of(hwnd)
}

/// The programs with a window open now, to pick from.
pub fn open_apps() -> Vec<String> {
    let mut apps = sys::open_apps();
    apps.sort_by_key(|a| a.to_lowercase());
    apps.dedup_by(|a, b| same_app(a, b));
    apps
}

#[cfg(windows)]
mod sys {
    use std::os::windows::io::AsRawHandle;
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
    };

    /// The middle of a window, in physical pixels: which screen it is on.
    pub fn middle_of(hwnd: isize) -> Option<(f64, f64)> {
        let mut r = windows::Win32::Foundation::RECT::default();
        unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut r) }.ok()?;
        Some(((r.left + r.right) as f64 / 2.0, (r.top + r.bottom) as f64 / 2.0))
    }

    /// A process and everything it starts, ended together when this is dropped
    /// — also when SpaleVoice itself is ended from Task Manager.
    pub struct Job(isize);

    impl Job {
        pub fn around(child: &std::process::Child) -> Job {
            unsafe {
                let Ok(job) = CreateJobObjectW(None, None) else { return Job(0) };
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    size_of_val(&info) as u32,
                );
                let put = AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()));
                if set.is_err() || put.is_err() {
                    crate::logline("[agent] the helper is outside its job; it ends with its input instead");
                }
                Job(job.0 as isize)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    let _ = CloseHandle(HANDLE(self.0 as *mut _));
                }
            }
        }
    }

    fn pid_of(hwnd: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }

    fn path_of_pid(pid: u32) -> Option<String> {
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let named = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
            let _ = CloseHandle(p);
            named.ok()?;
            Some(String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    pub fn exe_of(hwnd: isize) -> Option<String> {
        Some(std::path::Path::new(&path_of(hwnd)?).file_stem()?.to_string_lossy().into_owned())
    }

    /// The program a window belongs to. A Store app's frame belongs to
    /// ApplicationFrameHost, and the app itself is a child of it.
    pub fn path_of(hwnd: isize) -> Option<String> {
        let hwnd = HWND(hwnd as *mut _);
        let pid = pid_of(hwnd);
        let path = path_of_pid(pid)?;
        if !path.to_lowercase().ends_with("\\applicationframehost.exe") {
            return Some(path);
        }
        unsafe extern "system" fn look(h: HWND, out: LPARAM) -> BOOL {
            let found = unsafe { &mut *(out.0 as *mut (u32, u32)) };
            let pid = pid_of(h);
            if pid != 0 && pid != found.0 {
                found.1 = pid;
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut found = (pid, 0u32);
        unsafe {
            let _ = EnumChildWindows(Some(hwnd), Some(look), LPARAM(&mut found as *mut _ as isize));
        }
        // A frame with no app in it yet is not a program anybody means.
        if found.1 == 0 { None } else { path_of_pid(found.1) }
    }

    pub fn open_apps() -> Vec<String> {
        unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
            let list = unsafe { &mut *(out.0 as *mut Vec<isize>) };
            unsafe {
                let mut cloaked = 0u32;
                let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
                if IsWindowVisible(h).as_bool()
                    && cloaked == 0
                    && GetWindowTextLengthW(h) > 0
                    && pid_of(h) != std::process::id()
                {
                    list.push(h.0 as isize);
                }
            }
            BOOL(1)
        }
        let mut windows: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut windows as *mut _ as isize));
        }
        windows.into_iter().filter_map(exe_of).collect()
    }
}

#[cfg(not(windows))]
mod sys {
    pub struct Job;
    impl Job {
        pub fn around(_: &std::process::Child) -> Job {
            Job
        }
    }
    pub fn exe_of(_: isize) -> Option<String> {
        None
    }
    pub fn path_of(_: isize) -> Option<String> {
        None
    }
    pub fn middle_of(_: isize) -> Option<(f64, f64)> {
        None
    }
    pub fn open_apps() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_never_list_wins_and_only_listed_apps_means_only_those() {
        let s = json!({ "agentBlockedApps": ["KeePass"], "agentApps": ["Excel.exe", "keepass"], "agentAppsMode": "any" });
        assert_eq!(allowed(&s, "notepad"), Ok(()));
        assert_eq!(allowed(&s, "KEEPASS"), Err("blocked"));
        assert_eq!(allowed(&s, ""), Err("no-app"));
        let mut s = s;
        s["agentAppsMode"] = json!("listed");
        assert_eq!(allowed(&s, "EXCEL"), Ok(()));
        assert_eq!(allowed(&s, "notepad"), Err("unlisted"));
        assert_eq!(allowed(&s, "keepass"), Err("blocked"));
    }

    #[test]
    fn what_the_person_switched_off_reaches_the_helper() {
        let mut s = crate::config::default_settings();
        let first = setup_of(&s, "Mail");
        assert_eq!(first["ai"], "claude");
        assert_eq!(first["limits"]["pay"], "never");
        assert_eq!(first["limits"]["send"], "ask");
        assert_eq!(first["limits"]["type"], true);
        s["agentType"] = json!(false);
        s["agentDelete"] = json!("never");
        s["agentMaxMinutes"] = json!(5);
        let next = setup_of(&s, "Mail");
        assert_eq!(next["limits"]["type"], false);
        assert_eq!(next["limits"]["delete"], "never");
        assert_eq!(next["seconds"], 300);
        assert_ne!(first, next, "another set of rules is another session");
        s["agentSend"] = json!("always");
        assert_eq!(setup_of(&s, "Mail")["limits"]["send"], "never", "a word nobody knows is a no");
    }

    #[test]
    fn it_is_off_until_it_is_switched_on() {
        assert!(!enabled_in(&crate::config::default_settings()));
        assert!(!enabled_in(&json!({ "agentEnabled": "true" })));
        assert!(enabled_in(&json!({ "agentEnabled": true })));
    }

    #[test]
    fn a_question_comes_up_and_goes_with_the_request_it_belongs_to() {
        let mut st = State { busy: true, ..State::default() };
        st.take(&json!({ "event": "working" }));
        assert!(st.take(&json!({ "event": "question", "id": "a", "what": "press button \"Send\"", "seconds": 60 })));
        st.take(&json!({ "event": "question", "id": "b", "what": "press button \"Delete\"" }));
        assert_eq!(st.plate()["phase"], "question");
        assert_eq!(st.plate()["question"]["id"], "a");
        assert!(st.take(&json!({ "event": "done", "text": "Sent." })));
        assert!(!st.busy && st.questions.is_empty());
        assert_eq!(st.plate()["phase"], "done");
        assert_eq!(st.plate()["text"], "Sent.");
    }

    #[test]
    fn a_stop_nobody_is_looking_at_and_a_quiet_goodbye_show_nothing() {
        let mut st = State::default();
        assert!(!st.take(&json!({ "event": "stopped", "busy": true })));
        assert!(!st.take(&json!({ "event": "closed", "why": "esc" })));
        assert_eq!(st.plate()["phase"], "");
        // Nor does anything of the request before disturb the one being spoken.
        st.phase = "listening";
        assert!(!st.take(&json!({ "event": "stopped", "busy": true })));
        for late in ["working", "doing", "question", "done", "failed"] {
            assert!(!st.take(&json!({ "event": late, "id": "a", "text": "Sent." })), "{late}");
        }
        assert_eq!(st.plate()["phase"], "listening");
        assert!(!st.busy);
        st.busy = true;
        st.take(&json!({ "event": "working" }));
        assert!(st.take(&json!({ "event": "closed", "why": "app" })));
        assert_eq!((st.phase, st.why.as_str()), ("failed", "app"));
    }

    #[test]
    fn a_late_word_from_the_microphone_does_not_undo_the_request() {
        let mut st = State { phase: "starting", ..State::default() };
        assert!(st.microphone(true) && st.phase == "listening");
        assert!(st.microphone(false) && st.phase == "thinking");
        // "On" comes after the request was sent.
        let mut st = State { phase: "thinking", busy: true, ..State::default() };
        assert!(!st.microphone(true));
        assert!(st.busy && st.phase == "thinking");
        assert!(st.take(&json!({ "event": "done", "text": "Sent." })));
        assert!(!st.microphone(true) && !st.microphone(false));
        assert_eq!(st.plate()["phase"], "done");
    }

    /// A conversation whose microphone is open.
    fn conversation() -> State {
        let mut st = State { phase: "starting", open: true, talk: true, ..State::default() };
        assert!(st.microphone(true));
        st
    }

    #[test]
    fn a_conversation_goes_from_one_request_to_the_next() {
        let mut st = conversation();
        assert_eq!(st.hear("Open the calculator"), Heard::Words);
        assert_eq!(st.next(), None, "the person has not paused yet");
        st.ready = true;
        assert_eq!(st.hear("and add two and two. "), Heard::Words);
        assert_eq!(st.next(), None, "they went on speaking");
        st.ready = true;
        assert_eq!(st.next().as_deref(), Some("Open the calculator and add two and two."));
        (st.busy, st.phase) = (true, "thinking");
        // What is said meanwhile waits for its turn.
        assert_eq!(st.hear("Now times three"), Heard::Words);
        st.ready = true;
        assert_eq!(st.next(), None);
        st.take(&json!({ "event": "done", "text": "Four." }));
        assert_eq!((st.phase, st.after, st.reply.as_str()), ("listening", "done", "Four."));
        assert_eq!(st.plate()["heard"], "Now times three");
        assert_eq!(st.next().as_deref(), Some("Now times three"));
        // The microphone closes: what comes back then is an ordinary reply.
        (st.busy, st.phase) = (true, "thinking");
        st.hang_up();
        st.take(&json!({ "event": "done", "text": "Twelve." }));
        assert_eq!((st.phase, st.after), ("done", ""));
    }

    #[test]
    fn stop_allow_and_no_are_words_of_their_own_only_in_a_conversation() {
        let mut st = conversation();
        st.hear("delete the");
        assert_eq!(st.hear("Stop."), Heard::Nothing);
        assert!(st.said.is_empty(), "taken back");
        st.busy = true;
        assert_eq!(st.hear("Stani!"), Heard::Stop);
        assert_eq!(st.hear("stop the music"), Heard::Words);
        assert_eq!(st.hear("Stop listening."), Heard::End);
        st.take(&json!({ "event": "question", "id": "k1", "what": "press button" }));
        assert_eq!(st.hear("Allow"), Heard::Nothing, "nobody can have read it yet");
        st.questions[0].asked = Instant::now() - READ_FIRST;
        assert_eq!(st.hear("Yes."), Heard::Words);
        assert_eq!(st.hear("Allow."), Heard::Answer("k1".into(), true));
        assert_eq!(st.hear("Ne"), Heard::Answer("k1".into(), false));
        let mut once = State { phase: "listening", open: true, ..State::default() };
        assert_eq!(once.hear("stop"), Heard::Words);
        once.hang_up();
        assert_eq!(once.hear("the rest of what was thrown away"), Heard::Nothing);
        assert!(once.said.is_empty());
    }

    #[test]
    fn another_app_is_no_reason_for_a_new_session_but_another_rule_is() {
        let a = json!({ "app": "Excel", "limits": { "send": "ask" } });
        assert!(elsewhere(&a, &json!({ "app": "Word", "limits": { "send": "ask" } })));
        assert!(!elsewhere(&a, &json!({ "app": "Excel", "limits": { "send": "never" } })));
    }

    #[test]
    fn the_whole_screen_and_other_apps_are_what_the_settings_say() {
        let s = json!({ "agentSight": "screen", "agentSwitch": true, "agentEffort": "high",
            "agentBlockedApps": ["KeePass"], "agentAppsMode": "any", "agentApps": ["Excel"] });
        let setup = setup_of(&s, "Excel");
        assert_eq!(setup["whole"], json!(true));
        assert_eq!(setup["frame"], json!(false));
        assert_eq!(setup_of(&json!({ "agentFrame": true }), "Excel")["frame"], json!(true));
        assert_eq!(setup["effort"], json!("high"));
        assert_eq!(setup["never"], json!(["KeePass"]));
        assert_eq!(setup["only"], Value::Null);
        // Nowhere yet is a place to start from only when it may go somewhere.
        assert_eq!(fits(&s, ""), Ok(()));
        let s = json!({ "agentAppsMode": "listed", "agentApps": ["Excel"] });
        assert_eq!(fits(&s, ""), Err("no-app"));
        assert_eq!(setup_of(&s, "Excel")["only"], json!(["Excel"]));
        assert_eq!(setup_of(&s, "Excel")["whole"], json!(false));
        assert_eq!(setup_of(&s, "Excel")["switch"], json!(false));
    }

    #[test]
    fn no_name_of_an_app_gets_it_past_the_lists() {
        let app = |exe: Option<&str>, names: &[&str]| crate::agent_apps::Found {
            names: names.iter().map(|n| n.to_string()).collect(),
            exe: exe.map(str::to_string),
            hwnd: None,
            id: Some("x".into()),
        };
        let s = json!({ "agentBlockedApps": ["KeePass", "1Password"], "agentAppsMode": "any" });
        assert_eq!(enterable(&s, &app(Some("Excel"), &["Microsoft Excel"])), Ok(()));
        assert_eq!(enterable(&s, &app(Some("keepass"), &["My safe"])), Err("blocked"));
        assert_eq!(enterable(&s, &app(None, &["1Password"])), Err("blocked"));
        assert_eq!(enterable(&s, &app(Some(&own()), &["SpaleVoice"])), Err("blocked"));
        let s = json!({ "agentBlockedApps": [], "agentAppsMode": "listed", "agentApps": ["EXCEL.exe"] });
        assert_eq!(enterable(&s, &app(Some("excel"), &["Microsoft Excel"])), Ok(()));
        assert_eq!(enterable(&s, &app(Some("chrome"), &["Google Chrome"])), Err("unlisted"));
    }

    #[cfg(windows)]
    #[test]
    fn a_job_takes_the_whole_family_with_it() {
        // cmd starts ping: ending only cmd would leave ping running.
        let mut child = quiet(&PathBuf::from("cmd.exe"))
            .args(["/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let job = sys::Job::around(&child);
        std::thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.try_wait().unwrap().is_some());
    }
}
