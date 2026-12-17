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

/// The ids of our own questions: whether the AI may go to another app, and
/// whether it may keep a note nobody asked it to keep.
const GOING: &str = "going";
const KEEPING: &str = "keeping";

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

/// May it use the whole screen, with the person's own mouse and keyboard? Only
/// together with what that takes: to see the screen, and to go to other apps.
fn anywhere(s: &Value) -> bool {
    text(s, "agentHands") == "screen"
        && text(s, "agentSight") == "screen"
        && s.get("agentPictures").and_then(Value::as_bool) != Some(false)
        && may_go(s)
}

/// Our own shortcuts. Keys the AI presses reach them like the person's do, and
/// a Ctrl+T meant for a browser would end the conversation it works in. The
/// cancel key, Escape as a rule, is not among them: it is ours only while a
/// dictation is recorded, and the AI needs it to close menus.
fn own_shortcuts(s: &Value) -> Vec<String> {
    use crate::hotkeys::{accelerators, base_of, is_mouse_accelerator};
    let mut all: Vec<String> = crate::relay::HELD_HOTKEYS
        .iter()
        .chain(&["hotkeyAgentMute", "hotkeyAgentStop"])
        .flat_map(|k| accelerators(s.get(*k)))
        .filter(|a| !is_mouse_accelerator(a))
        .map(|a| base_of(&a))
        .collect();
    all.sort();
    all.dedup();
    all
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

/// The AI that is chosen, with what was chosen for it. Each has its own, and
/// keeps it while another one is in use.
#[derive(Debug, Default, PartialEq)]
struct Pick {
    /// Whose key it is: `claude`, `chatgpt`, or the id of an own one.
    who: String,
    /// As `freefall talk` names it; empty while there is none to choose.
    ai: String,
    model: String,
    effort: String,
    /// `cli`: its own program, with whatever that is signed in with. `plan`:
    /// the same on the plan, also where there is a key around. `key`: an API key.
    access: &'static str,
    address: String,
}

/// With a key there is no plan that says which model is meant at first.
const OPENAI_AT_FIRST: &str = "gpt-6-luna";

fn pick_of(s: &Value) -> Pick {
    let access = |k: &str| match text(s, k) {
        "key" => "key",
        "cli" => "cli",
        _ => "plan",
    };
    let of = |k: &str| text(s, k).to_string();
    match text(s, "agentAi") {
        "chatgpt" if access("agentChatgptAccess") == "key" => {
            let model = Some(text(s, "agentOpenaiModel")).filter(|m| !m.is_empty()).unwrap_or(OPENAI_AT_FIRST);
            Pick { who: "chatgpt".into(), ai: format!("openai:{model}"), effort: of("agentOpenaiEffort"), access: "key", ..Pick::default() }
        }
        "chatgpt" => Pick {
            who: "chatgpt".into(),
            ai: "chatgpt".into(),
            model: of("agentChatgptModel"),
            effort: of("agentChatgptEffort"),
            access: access("agentChatgptAccess"),
            ..Pick::default()
        },
        "other" => {
            let id = text(s, "agentAiId");
            let list = s.get("agentAis").and_then(Value::as_array);
            let Some(a) = list.and_then(|l| l.iter().find(|a| text(a, "id") == id)) else { return Pick::default() };
            let model = text(a, "model");
            Pick {
                who: id.into(),
                ai: if model.is_empty() { String::new() } else { format!("{}:{model}", text(a, "maker")) },
                effort: text(a, "effort").into(),
                access: "key",
                address: text(a, "address").into(),
                ..Pick::default()
            }
        }
        _ => Pick {
            who: "claude".into(),
            ai: "claude".into(),
            model: of("agentModel"),
            effort: of("agentEffort"),
            access: if access("agentAccess") == "key" { "key" } else { "cli" },
            ..Pick::default()
        },
    }
}

/// The key an AI is started with. Claude and ChatGPT need one when they are to
/// be used with one; whether an own AI does is for its maker to say.
fn key_for(pick: &Pick) -> Result<String, &'static str> {
    if pick.ai.is_empty() {
        return Err("no-ai");
    }
    let key = if pick.access == "key" { crate::config::agent_key(&pick.who) } else { None };
    match key {
        None if pick.access == "key" && matches!(pick.who.as_str(), "claude" | "chatgpt") => Err("no-key"),
        key => Ok(key.unwrap_or_default()),
    }
}

/// Everything a session is started with. Two of these that differ are two
/// different sessions: see `ensure`.
pub fn setup_of(s: &Value, exe: &str) -> Value {
    let on = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(true);
    let kind = |k: &str| match text(s, k) {
        "ask" => "ask",
        "always" => "always",
        _ => "never",
    };
    let names = |k: &str| s.get(k).filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([]));
    let pick = pick_of(s);
    let speed = match (pick.ai.as_str(), text(s, "agentChatgptSpeed")) {
        ("chatgpt", v @ ("fast" | "standard")) => v,
        _ => "",
    };
    json!({
        "app": exe,
        "effort": pick.effort,
        "speed": speed,
        // The whole screen, without the programs that are kept from it.
        "whole": text(s, "agentSight") == "screen",
        "never": names("agentBlockedApps"),
        // Not one app in the background, but the screen as the person uses it.
        // This window and its pill stay theirs: the limits and the answers.
        "free": anywhere(s),
        "hands_off": [own()],
        "reserved": own_shortcuts(s),
        // Windows' own frame around what is being looked at.
        "frame": s.get("agentFrame").and_then(Value::as_bool) == Some(true),
        // The arrow that goes where it presses, in the person's colour.
        "arrow": if s.get("agentArrow").and_then(Value::as_bool) == Some(true) { json!(text(s, "agentArrowColor")) } else { Value::Null },
        "only": if text(s, "agentAppsMode") == "listed" { names("agentApps") } else { Value::Null },
        "switch": may_go(s),
        "ai": pick.ai,
        "model": pick.model,
        "access": pick.access,
        "address": pick.address,
        // Whether it may keep notes. The notes themselves are not among the
        // rules: they change while it works (`Live::notes`).
        "memory": s.get("agentMemory").and_then(Value::as_bool) == Some(true),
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
            "other": kind("agentOther"),
        },
    })
}

/// The Freefall that comes with SpaleVoice (see nsis/hooks.nsh): a Python of
/// its own with Freefall in it, in a folder beside the program.
fn bundled() -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?;
    Some(here.parent()?.join(r"freefall\brain\python\python.exe")).filter(|p| p.is_file())
}

/// The program to start: the path from Settings, the one that came along, or
/// `freefall` where a terminal would find it. The PATH is walked by hand
/// because `Command` only ever looks for an .exe, and Freefall is often a
/// small .cmd.
fn command_path(set: &str) -> Option<PathBuf> {
    let set = set.trim().trim_matches('"');
    if !set.is_empty() {
        return Some(PathBuf::from(set)).filter(|p| p.is_file());
    }
    if let Some(own) = bundled() {
        return Some(own);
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
    if bundled().as_ref() == Some(program) {
        // -I: nothing of another Python on this computer gets into it.
        c.args(["-I", "-B", "-m", "freefall.cli"]);
    }
    c
}

/// `freefall talk`. A key travels in the environment of that one process:
/// every program here can read another one's command line.
fn talk_command(program: &PathBuf, key: &str) -> Command {
    let mut c = quiet(program);
    c.arg("talk").env_remove("FREEFALL_TALK_KEY");
    if !key.is_empty() {
        c.env("FREEFALL_TALK_KEY", key);
    }
    c
}

// ─── The session ─────────────────────────────────────────────────────────────

struct Live {
    /// Ignore the previous request's remaining events up to the stop acknowledgement.
    stopping: VecDeque<u64>,
    gen: u64,
    setup: Value,
    /// The notes it was last told about.
    notes: Vec<String>,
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
    /// What it is about: the names Freefall has for its limits, or `GOING`.
    /// Those are the settings that "always allow" changes.
    about: Vec<String>,
    seconds: u64,
    asked: Instant,
}

impl Question {
    /// Was it there to be read when this was spoken?
    fn read_by(&self, spoken: Instant) -> bool {
        spoken.checked_duration_since(self.asked).is_some_and(|d| d >= READ_FIRST)
    }
}

/// What the person says to a question.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reply {
    No,
    Yes,
    /// Yes, and no more questions about this kind of step.
    Always,
}

/// The settings that say from now on what "always allow" said once.
fn always_patch(about: &[String]) -> Value {
    let mut patch = serde_json::Map::new();
    for what in about {
        let (key, value) = match what.as_str() {
            "send" => ("agentSend", json!("always")),
            "delete" => ("agentDelete", json!("always")),
            "pay" => ("agentPay", json!("always")),
            "other" => ("agentOther", json!("always")),
            GOING => ("agentSwitchAsk", json!(false)),
            _ => continue,
        };
        patch.insert(key.into(), value);
    }
    Value::Object(patch)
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
const ALLOW_WORDS: [&str; 14] = [
    "allow", "allow it", "i allow", "i allow it", "yes allow", "yes allow it", "allow allow",
    "dozvoli", "dozvoljavam", "da dozvoli", "дозволи", "дозвољавам", "允许", "允許",
];
const ALWAYS_WORDS: [&str; 21] = [
    "always allow", "always allow it", "always allow this", "always allow that", "i always allow", "yes always allow",
    "allow always", "allow it always", "always", "yes always", "allow all", "allow everything",
    "uvek dozvoli", "dozvoli uvek", "uvijek dozvoli", "uvek dozvoljavam", "увек дозволи", "дозволи увек",
    "始终允许", "总是允许", "一直允许",
];
const NO_WORDS: [&str; 24] = [
    "decline", "i decline", "decline it", "no decline", "declined", "deny", "i deny", "refuse", "dont allow", "do not allow",
    "no", "ne", "nemoj", "ne dozvoli", "ne dozvoljavam", "odbij", "odbijam", "не", "немој", "одбиј", "одбијам",
    "不", "不要", "不允许",
];

// ─── A spoken answer ─────────────────────────────────────────────────────────

/// "Allow, or decline?", spoken by Piper's LJ Speech voice, which was trained on
/// recordings in the public domain. Only the speech model hears it.
const QUESTION: &[u8] = include_bytes!("../assets/allow-or-decline.wav");

/// How "allow" and "decline" come back after the question. Nothing that is a
/// word of its own is an allow: people greet each other while it waits.
const LIKE: [(&str, &str); 14] = [
    ("allowed", "allow"), ("aloud", "allow"), ("a loud", "allow"), ("alow", "allow"),
    ("all ways", "always"),
    ("declines", "decline"), ("declined", "decline"), ("declaim", "decline"), ("the line", "decline"),
    ("recline", "decline"), ("incline", "decline"), ("digline", "decline"), ("de klein", "decline"), ("dekline", "decline"),
];

/// Was this piece of speech, short as it is, most likely the answer to a question?
pub fn asking(spoken: Instant) -> bool {
    let st = state().lock().unwrap();
    st.talk && st.open && st.questions.front().is_some_and(|q| q.read_by(spoken))
}

/// The answer in what was said, when nothing but an answer was said. People say
/// it more than once, and with a word around it: "always allow, allow".
fn reply_in(bare: &str) -> Option<Reply> {
    let is = |list: &[&str]| list.contains(&bare);
    if is(&ALWAYS_WORDS) {
        return Some(Reply::Always);
    } else if is(&ALLOW_WORDS) {
        return Some(Reply::Yes);
    } else if is(&NO_WORDS) {
        return Some(Reply::No);
    }
    let (mut yes, mut always, mut no) = (false, false, false);
    for word in bare.split(' ') {
        match word {
            "allow" | "allowed" | "dozvoli" | "dozvoljavam" | "дозволи" | "дозвољавам" => yes = true,
            "always" | "uvek" | "uvijek" | "увек" => always = true,
            "decline" | "declined" | "deny" | "refuse" | "no" | "not" | "dont" | "never" | "ne" | "nemoj" | "odbij"
            | "odbijam" | "не" | "немој" | "одбиј" | "одбијам" => no = true,
            "i" | "it" | "this" | "that" | "do" | "yes" | "yeah" | "ok" | "okay" | "please" | "just" | "da" | "to" | "ovo"
            | "molim" | "te" | "да" | "ово" | "то" => {}
            _ => return None,
        }
    }
    // Whoever says both is not sure, and what is not done can still be done.
    match (no, yes, always) {
        (true, ..) => Some(Reply::No),
        (_, true, true) => Some(Reply::Always),
        (_, true, false) => Some(Reply::Yes),
        _ => None,
    }
}

pub fn after_question(wav: &[u8]) -> Vec<u8> {
    crate::transcribe::said_after(QUESTION, wav)
}

/// Only the words, in small letters.
fn bare(words: &str) -> String {
    let kept: String = words.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What was said after the question, out of what the model heard of both. When
/// the question is not in it, it is not known where the answer begins, and all
/// of it counts as said.
pub fn spoken_answer(heard: &str) -> String {
    let words: Vec<&str> = heard.split_whitespace().collect();
    let plain: Vec<String> = words.iter().map(|w| bare(w)).collect();
    if plain.len() < 3 || !plain[1].starts_with("or") || !plain[2].starts_with("declin") {
        return heard.to_string();
    }
    let rest = words[3..].join(" ");
    let mut said = format!(" {} ", bare(&rest));
    for (like, word) in LIKE.iter().chain(&LIKE) {
        said = said.replace(&format!(" {like} "), &format!(" {word} "));
    }
    match reply_in(said.trim()) {
        Some(Reply::Yes) => "Allow".into(),
        Some(Reply::Always) => "Always allow".into(),
        Some(Reply::No) => "Decline".into(),
        None => rest,
    }
}

/// What was spoken sooner after the question than this was said before it could
/// be read, so it was meant for something else.
const READ_FIRST: Duration = Duration::from_millis(600);

/// Only the explicit real-time mode keeps detecting speech through long pauses.
const QUIET: Duration = Duration::from_secs(5 * 60);

/// What one recognised piece of speech asks for.
#[derive(Debug, PartialEq)]
enum Heard {
    /// It belongs to the request that is being spoken.
    Words,
    Stop,
    End,
    Answer(String, Reply),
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
    /// Whoever waits for the answers to our own questions. Dropped with the
    /// request, which is a no.
    own: Vec<(String, Sender<bool>)>,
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
    realtime: bool,
    /// A complete command replacing the active one. Kept apart from speech
    /// still being recognised while Freefall releases the desktop.
    replacement: Option<String>,
    request: u64,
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
                "id": q.id, "what": q.what, "seconds": q.seconds, "always": always_patch(&q.about) != json!({}),
            })),
        })
    }

    /// Nothing is being worked on any more, and this is what there is to say.
    /// In a conversation it is said while the next request is listened for.
    fn settle(&mut self, phase: &'static str, reply: &str, why: &str) {
        self.busy = false;
        self.questions.clear();
        self.own.clear();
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
        self.realtime = false;
        self.replacement = None;
        self.ready = false;
        self.said.clear();
    }

    /// One recognised piece of speech.
    fn hear(&mut self, words: &str, spoken: Instant) -> Heard {
        let words = words.trim();
        if words.is_empty() || !self.open {
            return Heard::Nothing;
        }
        self.last = Some(Instant::now());
        if self.talk {
            let bare = bare(words);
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
                if let Some(reply) = reply_in(&bare) {
                    return if q.read_by(spoken) { Heard::Answer(q.id.clone(), reply) } else { Heard::Nothing };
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

    /// Interrupt only after there are actual words. A breath, an answer to a
    /// permission question or a transcription failure leaves the task alone.
    fn replace_if_busy(&mut self) -> bool {
        if !self.realtime || !self.busy || !self.ready || self.said.is_empty() {
            return false;
        }
        self.replacement = Some(std::mem::take(&mut self.said));
        self.ready = false;
        self.questions.clear();
        self.own.clear();
        self.phase = "thinking";
        true
    }

    fn interrupt(&mut self) {
        let Some(l) = self.live.as_mut() else {
            self.settle("stopped", "", "");
            return;
        };
        if l.stopping.back() != Some(&self.request) {
            if l.tell(json!({ "do": "stop" })) {
                l.stopping.push_back(self.request);
            } else {
                self.live.take().unwrap().end();
                self.settle("stopped", "", "");
            }
        }
    }

    fn current(&self, request: u64) -> bool {
        self.busy && self.request == request && self.replacement.is_none()
    }

    /// Never let two requests drive the same desktop together.
    fn next(&mut self) -> Option<String> {
        if self.busy {
            return None;
        }
        if self.replacement.is_some() {
            return self.replacement.take();
        }
        if !self.ready || self.said.is_empty() {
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
                let about = e.get("about").and_then(Value::as_array).into_iter().flatten();
                let about = about.filter_map(|k| k.as_str().map(str::to_string)).collect();
                self.questions.push_back(Question { id: part("id"), what: part("what"), about, seconds, asked: Instant::now() });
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
    let key = key_for(&pick_of(&s))?;
    let program = command_path(text(&s, "agentCommand")).ok_or("missing")?;
    let mut child = talk_command(&program, &key)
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
    let notes = notes_in(s.get("agentNotes"));
    let mut live = Live { gen, setup: setup.clone(), notes, stdin, job, used: Instant::now(), stopping: VecDeque::new() };
    let mut start = setup;
    if start["memory"] == json!(true) {
        start["notes"] = json!(live.notes);
    }
    live.tell(start);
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

fn for_request(stops: &mut VecDeque<u64>, request: u64, event: Option<&str>) -> bool {
    if stops.is_empty() { return true; }
    match event {
        Some("stopped") => stops.pop_front() == Some(request),
        Some("closed" | "gone") => true,
        _ => false,
    }
}

fn hear_back(app: &AppHandle, gen: u64, e: &Value) {
    let word = |k: &str| e.get(k).and_then(Value::as_str);
    let mut esc = word("event") == Some("closed") && word("why") == Some("esc");
    let show = {
        let mut st = state().lock().unwrap();
        if st.live.as_ref().map(|l| l.gen) != Some(gen) {
            return; // a session that has been replaced has nothing more to say
        }
        let request = st.request;
        if !for_request(&mut st.live.as_mut().unwrap().stopping, request, word("event")) {
            return;
        }
        if matches!(word("event"), Some("closed" | "gone")) {
            st.replacement = None;
        }
        if e.get("event").and_then(Value::as_str) == Some("app") && st.busy {
            let part = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (a, id, name, heard) = (app.clone(), part("id"), part("name"), st.heard.clone());
            // Finding, asking and opening all take their time.
            std::thread::spawn(move || go(&a, request, &id, &name, &heard));
        }
        if word("event") == Some("memory") && st.busy {
            let part = |k: &str| word(k).unwrap_or("").to_string();
            let (a, id, add, drop, heard) = (app.clone(), part("id"), part("add"), part("drop"), st.heard.clone());
            std::thread::spawn(move || keep(&a, request, &id, &add, &drop, &heard));
        }
        // Esc is pressed for a hundred other reasons while nothing is done here.
        esc &= st.busy;
        st.take(e)
    };
    crate::logline(&format!(
        "[agent] session {gen}: {}{}",
        e.get("event").and_then(Value::as_str).unwrap_or("?"),
        // A code such as "time" or "reserved_keys", without what is said after
        // it. Anything else is a program's own words.
        e.get("why").and_then(Value::as_str).and_then(|w| w.split(':').next())
            .filter(|w| w.len() <= 24 && w.bytes().all(|b| b.is_ascii_lowercase() || b"_-".contains(&b)))
            .map(|w| format!(" ({w})")).unwrap_or_default(),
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
/// it is the AI's idea, or that of something it read on the screen. Not when
/// they gave it the whole screen: it can click its way there as it is.
fn go(app: &AppHandle, request: u64, id: &str, wanted: &str, heard: &str) {
    let s = crate::config::settings();
    let mut reply = json!({ "do": "app", "id": id, "ok": false });
    let open = || json!(crate::agent_apps::open_names(|f| enterable(&s, f).is_ok()));
    let from = state().lock().unwrap().target.clone();
    match may_go(&s).then(|| crate::agent_apps::find(wanted)).flatten() {
        None => {
            reply["why"] = json!("none");
            reply["open"] = open();
        }
        Some(found) => match enter(app, request, &s, &found, heard, &from) {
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
    if !st.current(request) {
        return; // stopped in the meantime
    }
    if reply["ok"] == json!(true) {
        st.target = reply["app"].as_str().unwrap_or("").to_string();
        if reply["front"] == json!(true) {
            st.front = st.target.clone();
        }
    }
    crate::logline(&match reply["why"].as_str() {
        Some(why) => format!("[agent] request {request} did not change apps ({why})"),
        None => format!("[agent] request {request} goes to {}", st.target),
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
    request: u64,
    s: &Value,
    found: &crate::agent_apps::Found,
    heard: &str,
    from: &str,
) -> Result<(String, bool), &'static str> {
    enterable(s, found)?;
    let here = found.hwnd.is_some() && found.exe.as_deref().is_some_and(|e| same_app(e, from));
    let asks = s.get("agentSwitchAsk").and_then(Value::as_bool) != Some(false);
    if !here && asks && !anywhere(s) && !crate::agent_apps::named(heard, &found.names) {
        ask(app, request, GOING, format!("go to \"{}\"", found.names[0]))?;
    }
    if !state().lock().unwrap().current(request) { return Err("stopped"); }
    let here = match found.hwnd {
        Some(_) => found.clone(),
        None => crate::agent_apps::launch(found).ok_or("none")?,
    };
    // What opened can be another program than the Start menu let on.
    enterable(s, &here)?;
    let (Some(hwnd), Some(exe)) = (here.hwnd, here.exe) else { return Err("none") };
    if !state().lock().unwrap().current(request) { return Err("stopped"); }
    Ok((exe, crate::agent_apps::bring_to_front(hwnd)))
}

/// A question of our own, in the pill. Ok when the person said yes to it.
fn ask(app: &AppHandle, request: u64, id: &str, what: String) -> Result<(), &'static str> {
    let (tell, answer) = channel();
    {
        let mut st = state().lock().unwrap();
        if !st.current(request) {
            return Err("stopped");
        }
        // Asked twice at once, the first one is no longer waited for.
        st.own.retain(|(i, _)| i != id);
        st.questions.retain(|q| q.id != id);
        st.own.push((id.into(), tell));
        // Notes it was not asked to keep are asked about each time: what is in
        // them is believed later.
        let about = if id == GOING { vec![GOING.into()] } else { vec![] };
        st.questions.push_back(Question { id: id.into(), what, about, seconds: 60, asked: Instant::now() });
        st.phase = "working";
    }
    plate(app);
    match answer.recv_timeout(Duration::from_secs(60)) {
        Ok(true) => Ok(()),
        Ok(false) => Err("no"),
        Err(gone) => {
            if gone == std::sync::mpsc::RecvTimeoutError::Timeout {
                let mut st = state().lock().unwrap();
                if st.current(request) { st.questions.retain(|q| q.id != id); }
                drop(st);
                plate(app);
            }
            Err("no")
        }
    }
}

// ─── What it remembers ───────────────────────────────────────────────────────

const NOTES: usize = 100;
const NOTE_CHARS: usize = 1000;

/// The notes in a setting: text, each one once, not endlessly many.
pub fn notes_in(v: Option<&Value>) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    for n in v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        let n: String = n.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NOTE_CHARS).collect();
        if !n.is_empty() && !notes.contains(&n) && notes.len() < NOTES {
            notes.push(n);
        }
    }
    notes
}

/// The notes with one added, one taken away, or one put in another's place.
fn with_note(notes: &[String], add: &str, drop: &str) -> Result<Vec<String>, &'static str> {
    let mut next = notes.to_vec();
    let place = next.iter().position(|n| !drop.is_empty() && n.to_lowercase() == drop.to_lowercase());
    if let Some(i) = place {
        next.remove(i);
    } else if add.is_empty() {
        return Err("none");
    }
    if !add.is_empty() && !next.iter().any(|n| n == add) {
        if next.len() >= NOTES {
            return Err("full");
        }
        next.insert(place.unwrap_or(next.len()), add.into());
    }
    Ok(next)
}

/// Did the person themselves speak of remembering or forgetting? Otherwise it
/// is the AI's idea, or that of something it read on the screen, and they are
/// asked: what is in the notes is believed the next time.
fn spoke_of_memory(heard: &str) -> bool {
    const WORDS: [&str; 17] = [
        "remember", "memor", "keep in mind", "dont forget", "forget", "save this", "save that", "note that", "note this",
        "zapamt", "upamt", "pamti", "zaborav", "запамт", "упамт", "заборав", "记",
    ];
    let heard = bare(heard);
    WORDS.iter().any(|w| heard.contains(w)) || heard.contains('忘')
}

fn keep(app: &AppHandle, request: u64, id: &str, add: &str, drop: &str, heard: &str) {
    let one = |x: &str| notes_in(Some(&json!([x]))).pop().unwrap_or_default();
    let (add, drop) = (one(add), one(drop));
    let on = || crate::config::settings()["agentMemory"] == json!(true);
    let kept = || -> Result<Vec<String>, &'static str> {
        if !on() {
            return Err("no");
        }
        if !spoke_of_memory(heard) {
            let what = if add.is_empty() { format!("forget \"{drop}\"") } else { format!("remember \"{add}\"") };
            ask(app, request, KEEPING, what)?;
        }
        // As they are now: they can be changed in Settings while it is asked.
        let next = with_note(&notes_in(crate::config::settings().get("agentNotes")), &add, &drop)?;
        {
            let mut st = state().lock().unwrap();
            if !st.current(request) { return Err("stopped"); }
            if let Some(l) = st.live.as_mut() { l.notes = next.clone(); }
        }
        crate::dispatch::apply_settings_patch(app, &json!({ "agentNotes": next }));
        Ok(next)
    }();
    crate::logline(&match &kept {
        Ok(notes) => format!("[agent] request {request} has {} notes now", notes.len()),
        Err(why) => format!("[agent] request {request} did not change its notes ({why})"),
    });
    let reply = match kept {
        Ok(notes) => json!({ "do": "memory", "id": id, "ok": true, "notes": notes }),
        Err(why) => json!({ "do": "memory", "id": id, "ok": false, "why": why }),
    };
    let mut st = state().lock().unwrap();
    if st.current(request) {
        if let Some(l) = st.live.as_mut() { l.tell(reply); }
    }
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
            st.interrupt();
        }
        st.hang_up();
        st.settle("starting", "", "");
        st.heard.clear();
        st.open = true;
        st.talk = talk;
        st.talks += 1;
        let s = crate::config::settings();
        st.realtime = talk && s["agentRealtime"] == true;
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
    conversation_pause(&s)
}

fn conversation_pause(s: &Value) -> Option<u64> {
    if s["agentTalk"] != true { return None; }
    if s["agentRealtime"] == true { return Some(320); }
    Some(s.get("agentPause").and_then(Value::as_u64).unwrap_or(2) * 1000)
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
            if !st.talk || st.talks != mine || st.realtime {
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
pub fn hear(app: &AppHandle, words: &str, spoken: Instant) {
    let heard = state().lock().unwrap().hear(words, spoken);
    match heard {
        Heard::Nothing => {}
        Heard::Words => {
            if talking() {
                plate(app); // what was understood shows while it is still being said
            }
        }
        Heard::Stop => stop(app),
        Heard::End => hang_up(app, "said so"),
        Heard::Answer(id, reply) => answer(app, &id, reply),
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

/// In real time, wait only for cancellation of the previous action, never its answer.
fn go_on(app: &AppHandle) -> bool {
    let mut st = state().lock().unwrap();
    if st.replace_if_busy() {
        st.interrupt();
    }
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
        let replacement = st.replacement.take();
        let realtime = st.realtime;
        st.hang_up();
        if st.busy {
            // The conversation ended while the AI is at work. What was said
            // meanwhile is the last request of it.
            st.said = said;
            st.ready = true;
            st.replacement = replacement;
            st.realtime = realtime;
            drop(st);
            go_on(app);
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

/// Only a literal, complete request from the microphone can take this path.
/// Neither a model response nor a page can supply a URL or extra arguments.
fn site_request(s: &Value, said: &str) -> Option<(&'static str, &'static str)> {
    if !enabled_in(s) || !anywhere(s)
        || text(s, "agentOther") != "always"
        || ["agentPress", "agentType", "agentKeys"].iter().any(|k| s[*k] != true)
    {
        return None;
    }
    let words = said.trim().trim_end_matches(['.', '!']).to_lowercase();
    let name = ["open ", "go to ", "otvori ", "idi na ", "отвори ", "иди на "]
        .iter().find_map(|start| words.strip_prefix(start))?.trim();
    match name {
        "youtube" | "you tube" | "youtube.com" | "jutjub" | "јутјуб" => Some(("YouTube", "https://www.youtube.com/")),
        "google" | "google.com" | "gugl" | "гугл" => Some(("Google", "https://www.google.com/")),
        "gmail" | "gmail.com" => Some(("Gmail", "https://mail.google.com/")),
        _ => None,
    }
}

fn submit(app: &AppHandle, st: &mut State, said: String) {
    st.request += 1;
    crate::logline(&format!("[agent] a request of {} chars", said.chars().count()));
    let s = crate::config::settings();
    if let Some((name, url)) = site_request(&s, &said) {
        if let Some(browser) = crate::agent_apps::default_browser() {
            st.heard = said;
            if let Err(why) = enterable(&s, &browser) {
                st.settle("failed", "", why);
            } else if crate::agent_apps::open_site(url) {
                st.settle("done", name, "");
            } else {
                st.settle("failed", "", "error");
            }
            return;
        }
    }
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
        st.interrupt();
        st.replacement = None;
        st.said.clear();
        st.settle("stopped", "", "");
    }
    plate(app);
}

/// Yes or no to the question in front. Anything that is not a clear yes to the
/// question that is really being asked is a no, or nothing at all.
pub fn answer(app: &AppHandle, id: &str, reply: Reply) {
    let yes = reply != Reply::No;
    let patch = {
        let mut st = state().lock().unwrap();
        if st.questions.front().map(|q| q.id.as_str()) != Some(id) {
            return;
        }
        let about = st.questions.pop_front().map(|q| q.about).unwrap_or_default();
        let patch = if reply == Reply::Always { always_patch(&about) } else { json!({}) };
        // The one behind it comes up only now, and has to be read first too.
        if let Some(q) = st.questions.front_mut() {
            q.asked = Instant::now();
        }
        if let Some(i) = st.own.iter().position(|(i, _)| i == id) {
            let _ = st.own.remove(i).1.send(yes);
        } else if let Some(l) = st.live.as_mut() {
            // It goes on under the new rule; another session is not needed for it.
            if reply == Reply::Always {
                for what in &about {
                    l.setup["limits"][what] = json!("always");
                }
            }
            l.tell(json!({ "do": "answer", "id": id, "yes": yes, "always": reply == Reply::Always }));
        }
        patch
    };
    crate::logline(match reply {
        Reply::No => "[agent] the person said no",
        Reply::Yes => "[agent] the person said yes",
        Reply::Always => "[agent] the person said always",
    });
    if patch != json!({}) {
        crate::dispatch::apply_settings_patch(app, &patch);
    }
    plate(app);
}

/// A setting changed. A session that was started under other rules ends now,
/// also in the middle of a request: switching something off has to mean it.
pub fn settings_changed(app: &AppHandle) {
    let settings = crate::config::settings();
    let lost_listening = {
        let st = state().lock().unwrap();
        st.talk && (settings["agentTalk"] != true || (st.realtime && settings["agentRealtime"] != true))
    };
    if !enabled_in(&settings) || lost_listening {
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
            st.replacement = None;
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
    let notes = notes_in(crate::config::settings().get("agentNotes"));
    if let Some(l) = state().lock().unwrap().live.as_mut().filter(|l| l.notes != notes && l.setup["memory"] == json!(true)) {
        l.tell(json!({ "do": "notes", "notes": notes }));
        l.notes = notes;
    }
}

/// A key was saved or taken away. The session that is open was started with
/// what there was before; the next request starts one with what there is now.
pub fn key_changed(app: &AppHandle) {
    {
        let mut st = state().lock().unwrap();
        let Some(l) = st.live.take() else { return };
        l.end();
        if st.busy {
            st.settle("stopped", "", "");
        }
    }
    plate(app);
}

// ─── The pill ────────────────────────────────────────────────────────

pub fn plate_state() -> Value {
    let mut plate = state().lock().unwrap().plate();
    if !plate["question"].is_null() && plate["talk"] == json!(true) && plate["mic"] == json!(true) {
        plate["question"]["say"] = answers();
    }
    plate
}

/// The words to answer with, in the language the speech model listens for.
fn answers() -> Value {
    let s = crate::config::settings();
    let lang = crate::langs::effective(text(&s, "model"), text(&s, "serverModel"), &crate::relay::dictation_lang());
    match lang.as_str() {
        "sr" | "hr" | "bs" => json!(["dozvoli", "odbij", "uvek dozvoli"]),
        "zh" => json!(["允许", "不允许", "始终允许"]),
        _ => json!(["allow", "decline", "always allow"]),
    }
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

/// One question to Freefall, which starts, answers with one line and is gone.
/// `why` is a code; Settings has the words.
fn ask_freefall(args: &[&str], key: &str, wait: u64, mine: impl FnOnce(sys::Job) -> Option<sys::Job>) -> Value {
    let no = |why: &str| json!({ "ok": false, "why": why });
    let s = crate::config::settings();
    let Some(program) = command_path(text(&s, "agentCommand")) else { return no("missing") };
    let child = talk_command(&program, key)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = child else { return no("missing") };
    let job = mine(sys::Job::around(&child));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = rx.recv_timeout(Duration::from_secs(wait));
    drop(job);
    let Ok(Ok(out)) = out else { return no("slow") };
    let last = String::from_utf8_lossy(&out.stdout);
    last.lines()
        .rev()
        .find_map(|l| serde_json::from_str::<Value>(l).ok().filter(Value::is_object))
        // A Freefall from before this prints its usage instead.
        .unwrap_or_else(|| no("old"))
}

/// Is Freefall here, and can the chosen AI be used? With a plan its own program
/// is asked whether it is signed in, with a key its maker is asked whether the
/// key is good. Nothing else is sent anywhere.
pub fn check() -> Value {
    let pick = pick_of(&crate::config::settings());
    let key = match key_for(&pick) {
        Ok(key) => key,
        Err(why) => return json!({ "ok": false, "why": why }),
    };
    let mut args = vec!["--check", pick.ai.as_str()];
    // Without a word about it, the AI's own program is taken as it is.
    if pick.access != "cli" {
        args.extend(["--access", pick.access]);
    }
    if !pick.address.is_empty() {
        args.extend(["--address", pick.address.as_str()]);
    }
    ask_freefall(&args, &key, 40, Some)
}

/// The models there are to choose from: for `chatgpt`, those of the plan or of
/// the key, whichever is in use; for an own AI, those of its maker or server.
/// `typed` is a key that is not saved yet.
pub fn models(of: &Value, typed: &str) -> Value {
    let who = text(of, "who");
    let plan = who == "chatgpt" && text(of, "access") != "key";
    let ai = if plan { "chatgpt" } else if who == "chatgpt" { "openai" } else { text(of, "maker") };
    if !plan && !crate::config::AI_MAKERS.contains(&ai) {
        return json!({ "ok": false, "why": "bad-ai" });
    }
    let typed = typed.trim().to_string();
    let key = if plan { String::new() } else if typed.is_empty() { crate::config::agent_key(who).unwrap_or_default() } else { typed };
    let mut args = vec!["--models", ai, "--access", if plan { "plan" } else { "key" }];
    let address = text(of, "address");
    if !address.is_empty() {
        args.extend(["--address", address]);
    }
    ask_freefall(&args, &key, 40, Some)
}

/// Sign in to Claude or ChatGPT: the AI's own program opens its page in the
/// browser, and this waits until that is done. Asked for again, the page before
/// is no longer waited for: it may have been closed.
pub fn sign_in(who: &str) -> Value {
    static WAITING: Mutex<(u64, Option<sys::Job>)> = Mutex::new((0, None));
    if who != "chatgpt" {
        return json!({ "ok": false, "why": "bad-ai" });
    }
    let mut turn = 0;
    let out = ask_freefall(&["--sign-in", who], "", 320, |job| {
        let mut w = WAITING.lock().unwrap();
        *w = (w.0 + 1, Some(job));
        turn = w.0;
        None
    });
    let mut w = WAITING.lock().unwrap();
    if w.0 == turn {
        w.1 = None;
    }
    out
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
        assert_eq!(setup_of(&s, "Mail")["limits"]["send"], "always");
        s["agentSend"] = json!("sometimes");
        assert_eq!(setup_of(&s, "Mail")["limits"]["send"], "never", "a word nobody knows is a no");
    }

    #[test]
    fn sites_need_a_complete_request_and_screen_permissions() {
        let s = json!({
            "agentEnabled":true, "agentAi":"chatgpt", "agentSwitch":true, "agentHands":"screen",
            "agentSight":"screen", "agentOther":"always", "agentPress":true, "agentKeys":true, "agentType":true
        });
        for said in ["Open YouTube.", "otvori jutjub", "Иди на YouTube!"] {
            assert_eq!(site_request(&s, said), Some(("YouTube", "https://www.youtube.com/")));
        }
        for ai in ["claude", "chatgpt", "other"] {
            let mut other = s.clone();
            other["agentAi"] = json!(ai);
            assert!(site_request(&other, "Otvori YouTube").is_some());
        }
        for said in ["open YouTube and play", "don't open YouTube", "open youtube.com/abc", "open example.org", "otvori gmail pa pošalji"] {
            assert_eq!(site_request(&s, said), None);
        }
        for key in ["agentEnabled", "agentPictures", "agentSwitch", "agentPress", "agentType", "agentKeys"] {
            let mut limited = s.clone();
            limited[key] = json!(false);
            assert_eq!(site_request(&limited, "Open YouTube"), None);
        }
        let mut confirm = s;
        confirm["agentOther"] = json!("ask");
        assert_eq!(site_request(&confirm, "Open YouTube"), None);
    }

    #[test]
    fn every_ai_keeps_what_was_chosen_for_it() {
        let mut s = json!({
            "agentAi": "claude", "agentModel": "opus", "agentEffort": "max",
            "agentChatgptModel": "gpt-x", "agentChatgptEffort": "low", "agentOpenaiModel": "", "agentOpenaiEffort": "high",
            "agentAiId": "b2", "agentAis": [
                { "id": "a1", "maker": "gemini", "model": "g" },
                { "id": "b2", "maker": "openai-compatible", "model": "m", "effort": "medium", "address": "https://x/v1" },
            ],
        });
        let said = |s: &Value| {
            let v = setup_of(s, "Mail");
            ["ai", "model", "effort", "access", "address"].map(|k| v[k].as_str().unwrap().to_string()).join("|")
        };
        assert_eq!(said(&s), "claude|opus|max|cli|", "there is no plan to sign in to for Claude");
        s["agentAccess"] = json!("key");
        assert_eq!(said(&s), "claude|opus|max|key|");
        s["agentAccess"] = json!("cli");
        assert_eq!(key_for(&pick_of(&s)), Ok(String::new()), "its own program needs no key from here");
        s["agentAi"] = json!("chatgpt");
        assert_eq!(said(&s), "chatgpt|gpt-x|low|plan|");
        assert_eq!(setup_of(&s, "Mail")["speed"], "");
        s["agentChatgptSpeed"] = json!("fast");
        assert_eq!(setup_of(&s, "Mail")["speed"], "fast");
        s["agentChatgptAccess"] = json!("cli");
        assert_eq!(setup_of(&s, "Mail")["speed"], "fast");
        assert_eq!(said(&s), "chatgpt|gpt-x|low|cli|");
        s["agentChatgptAccess"] = json!("key");
        assert_eq!(setup_of(&s, "Mail")["speed"], "");
        assert_eq!(said(&s), format!("openai:{OPENAI_AT_FIRST}||high|key|"));
        s["agentAi"] = json!("other");
        assert_eq!(said(&s), "openai-compatible:m||medium|key|https://x/v1");
        assert_eq!(pick_of(&s).who, "b2");
        s["agentAiId"] = json!("");
        assert_eq!(key_for(&pick_of(&s)), Err("no-ai"));
    }

    #[test]
    fn a_key_is_never_on_the_command_line() {
        let c = talk_command(&PathBuf::from("freefall.exe"), "sk-secret");
        assert!(c.get_args().all(|a| !a.to_string_lossy().contains("secret")));
        assert!(c.get_envs().any(|(k, v)| k == "FREEFALL_TALK_KEY" && v.is_some_and(|v| v == "sk-secret")));
        let c = talk_command(&PathBuf::from("freefall.exe"), "");
        assert!(c.get_envs().any(|(k, v)| k == "FREEFALL_TALK_KEY" && v.is_none()), "nor one left from elsewhere");
    }

    #[test]
    fn the_question_put_in_front_is_taken_out_again() {
        for (heard, said) in [
            ("Allow or decline. Allow.", "Allow"),
            ("Allow or decline? Aloud.", "Allow"),
            ("Allow or decline. Always allow.", "Always allow"),
            ("Allow or decline. Always allow. Always aloud, aloud.", "Always allow"),
            ("Allow or decline. I decline the line.", "Decline"),
            ("Allow or decline? Always aloud.", "Always allow"),
            ("Allow or decline. The line.", "Decline"),
            ("Allow, or decline? Open the calculator.", "Open the calculator."),
            ("Allow or decline.", ""),
            // A greeting is not an allow, nor is what "halo" and "alo" become.
            ("Allow or decline. Hello.", "Hello."),
            ("Allow or decline. Hollow.", "Hollow."),
            // Without the question all of it was said.
            ("I decline.", "I decline."),
            ("Allow", "Allow"),
        ] {
            assert_eq!(spoken_answer(heard), said, "{heard}");
        }
        let wav = after_question(&crate::transcribe::said_after(&[], &[0; 44 + 320]));
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize, wav.len() - 44);
        assert!(crate::transcribe::wav_seconds(&wav) > 1.5);
        assert_eq!((&QUESTION[..4], &QUESTION[36..40]), (&b"RIFF"[..], &b"data"[..]));
    }

    #[test]
    fn an_answer_can_be_said_twice_and_with_a_word_around_it() {
        for (said, reply) in [
            ("allow", Some(Reply::Yes)),
            ("yes please allow it", Some(Reply::Yes)),
            ("allow allow allow", Some(Reply::Yes)),
            ("always allow allow", Some(Reply::Always)),
            ("allow always allow", Some(Reply::Always)),
            ("uvek dozvoli to", Some(Reply::Always)),
            ("no no decline", Some(Reply::No)),
            ("i do not allow that", Some(Reply::No)),
            ("dont always allow it", Some(Reply::No)),
            ("allow no decline", Some(Reply::No)),
            ("yes", None),
            ("do that", None),
            ("allow me to explain", None),
            ("always open it in the browser", None),
            ("", None),
        ] {
            assert_eq!(reply_in(said), reply, "{said}");
        }
    }

    #[test]
    fn a_note_is_added_replaced_and_taken_away() {
        let notes = notes_in(Some(&json!(["Ana is  ana_k", "", 5, "Ana is ana_k", "Reports go to Mark"])));
        assert_eq!(notes, ["Ana is ana_k", "Reports go to Mark"]);
        assert_eq!(with_note(&notes, "x", "").unwrap(), ["Ana is ana_k", "Reports go to Mark", "x"]);
        assert_eq!(with_note(&notes, "Ana is ana_m", "ana is ana_k").unwrap(), ["Ana is ana_m", "Reports go to Mark"]);
        assert_eq!(with_note(&notes, "", "Reports go to Mark").unwrap(), ["Ana is ana_k"]);
        assert_eq!(with_note(&notes, "", "nothing like it"), Err("none"));
        assert_eq!(with_note(&notes, "Ana is ana_k", "").unwrap(), notes);
        let full: Vec<String> = (0..NOTES).map(|i| i.to_string()).collect();
        assert_eq!(with_note(&full, "one more", ""), Err("full"));
        assert!(with_note(&full, "instead", "7").is_ok());
    }

    #[test]
    fn only_the_persons_own_word_saves_a_note_without_asking() {
        for yes in ["Remember that Ana is ana_k", "Memorize this", "don't forget", "Zapamti ovo", "zaboravi to", "记住这个"] {
            assert!(spoke_of_memory(yes), "{yes}");
        }
        for no in ["Read me this message", "Open the calculator", "Pošalji poruku Ani"] {
            assert!(!spoke_of_memory(no), "{no}");
        }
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
    fn realtime_replaces_work_only_after_a_complete_spoken_command() {
        assert_eq!(conversation_pause(&json!({"agentRealtime":true})), None);
        assert_eq!(conversation_pause(&json!({"agentTalk":true,"agentRealtime":true,"agentPause":2})), Some(320));
        assert_eq!(conversation_pause(&json!({"agentTalk":true,"agentRealtime":false,"agentPause":2})), Some(2000));
        let mut st = conversation();
        st.realtime = true;
        st.busy = true;
        st.request = 4;
        st.take(&json!({"event":"question","id":"k4","what":"permit"}));
        assert!(!st.replace_if_busy());
        st.questions[0].asked = Instant::now() - 2 * READ_FIRST;
        assert_eq!(st.hear("Allow", Instant::now()), Heard::Answer("k4".into(), Reply::Yes));
        assert!(!st.replace_if_busy());
        st.hear("Otvori Brave", Instant::now());
        assert!(!st.replace_if_busy());
        st.ready = true;
        assert!(st.replace_if_busy());
        assert!(st.questions.is_empty());
        assert!(!st.current(4));
        assert_eq!(st.next(), None);
        st.hear("Skroluj", Instant::now());
        st.take(&json!({"event":"stopped"}));
        assert_eq!(st.next().as_deref(), Some("Otvori Brave"));
        assert_eq!(st.said, "Skroluj");
        assert_eq!(st.next(), None);
    }

    #[test]
    fn late_events_cannot_operate_on_a_replacement_request() {
        let mut stops = VecDeque::from([7, 8]);
        for event in ["done", "app", "memory", "question", "failed", "doing"] {
            assert!(!for_request(&mut stops, 8, Some(event)));
        }
        assert!(!for_request(&mut stops, 8, Some("stopped")));
        assert!(!for_request(&mut stops, 8, Some("done")));
        assert!(for_request(&mut stops, 8, Some("stopped")));
        assert!(for_request(&mut stops, 9, Some("working")));
        assert!(for_request(&mut VecDeque::from([9]), 9, Some("gone")));
    }

    #[test]
    fn a_conversation_goes_from_one_request_to_the_next() {
        let mut st = conversation();
        assert_eq!(st.hear("Open the calculator", Instant::now()), Heard::Words);
        assert_eq!(st.next(), None, "the person has not paused yet");
        st.ready = true;
        assert_eq!(st.hear("and add two and two. ", Instant::now()), Heard::Words);
        assert_eq!(st.next(), None, "they went on speaking");
        st.ready = true;
        assert_eq!(st.next().as_deref(), Some("Open the calculator and add two and two."));
        (st.busy, st.phase) = (true, "thinking");
        // What is said meanwhile waits for its turn.
        assert_eq!(st.hear("Now times three", Instant::now()), Heard::Words);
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
        st.hear("delete the", Instant::now());
        assert_eq!(st.hear("Stop.", Instant::now()), Heard::Nothing);
        assert!(st.said.is_empty(), "taken back");
        st.busy = true;
        assert_eq!(st.hear("Stani!", Instant::now()), Heard::Stop);
        assert_eq!(st.hear("stop the music", Instant::now()), Heard::Words);
        assert_eq!(st.hear("Stop listening.", Instant::now()), Heard::End);
        st.take(&json!({ "event": "question", "id": "k1", "what": "press button" }));
        assert_eq!(st.hear("Allow", Instant::now()), Heard::Nothing, "nobody can have read it yet");
        st.questions[0].asked = Instant::now() - 2 * READ_FIRST;
        let before = Instant::now() - 3 * READ_FIRST;
        assert_eq!(st.hear("Allow.", before), Heard::Nothing, "said to the question before this one");
        assert_eq!(st.hear("Yes.", Instant::now()), Heard::Words);
        assert_eq!(st.hear("Allow.", Instant::now()), Heard::Answer("k1".into(), Reply::Yes));
        assert_eq!(st.hear("Always allow.", Instant::now()), Heard::Answer("k1".into(), Reply::Always));
        assert_eq!(st.hear("Uvek dozvoli!", Instant::now()), Heard::Answer("k1".into(), Reply::Always));
        assert_eq!(st.hear("Ne", Instant::now()), Heard::Answer("k1".into(), Reply::No));
        assert!(!st.said.is_empty(), "words said before it do not matter");
        assert_eq!(st.plate()["question"]["always"], json!(false), "it did not say what it is about");
        assert_eq!(always_patch(&["send".into(), "pay".into(), "fly".into()]), json!({ "agentSend": "always", "agentPay": "always" }));
        assert_eq!(always_patch(&[GOING.into()]), json!({ "agentSwitchAsk": false }));
        st.questions.clear();
        st.take(&json!({ "event": "question", "id": "k2", "what": "press button", "about": ["send"] }));
        assert_eq!(st.plate()["question"]["always"], json!(true));
        let mut once = State { phase: "listening", open: true, ..State::default() };
        assert_eq!(once.hear("stop", Instant::now()), Heard::Words);
        once.hang_up();
        assert_eq!(once.hear("the rest of what was thrown away", Instant::now()), Heard::Nothing);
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
        let arrow = |on: bool| setup_of(&json!({ "agentArrow": on, "agentArrowColor": "#4C8DFF" }), "Excel")["arrow"].clone();
        assert_eq!((arrow(true), arrow(false)), (json!("#4C8DFF"), Value::Null));
        assert_eq!(setup["effort"], json!("high"));
        assert_eq!(setup["never"], json!(["KeePass"]));
        assert_eq!(setup["free"], json!(false), "seeing the screen is not using it");
        let mut hands = s.clone();
        hands["agentHands"] = json!("screen");
        hands["hotkeyAgent"] = json!(["ctrl+T", "Mouse4"]);
        hands["hotkeyToggleRecord"] = json!(["2x+Control+K"]);
        hands["hotkeyCancel"] = json!(["Escape"]);
        let setup = setup_of(&hands, "Excel");
        assert_eq!(setup["free"], json!(true));
        assert_eq!(setup["hands_off"], json!([own()]));
        assert_eq!(setup["reserved"], json!(["Control+K", "Control+T"]));
        for (key, value) in [("agentSight", json!("app")), ("agentPictures", json!(false)), ("agentSwitch", json!(false))] {
            let mut less = hands.clone();
            less[key] = value;
            assert_eq!(setup_of(&less, "Excel")["free"], json!(false), "{key}");
        }
        let setup = setup_of(&s, "Excel");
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
