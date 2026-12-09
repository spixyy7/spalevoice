//! Local models — whisper living on this machine. This is `src/main/local-model.ts`.
//!
//! Transcription has always gone to somebody else's server. That is fast, it is
//! accurate, and it bills by the minute — and for anyone who dictates something
//! they would rather not send anywhere, it is the wrong answer at any price.
//!
//! This module owns the other option: whisper models living on the machine. It
//! does three things and deliberately not a fourth:
//!
//!   1. asks the computer what it can actually run, honestly, before offering
//!      anything — a 1.5 GB model on a laptop with 8 GB of RAM is a promise the
//!      machine cannot keep;
//!   2. downloads a model with real progress, verifies it, and puts it where the
//!      engine will look;
//!   3. deletes one when the disk is wanted back.
//!
//! It also owns the ENGINE — whisper.cpp's command-line build — which is fetched
//! the same way and for the same reason: eight megabytes that most people will
//! never want should not be in everybody's installer.
//!
//! NOTHING IS BUNDLED. The installer stays 96 MB and the models arrive only if
//! someone asks for one, because most people will never want this and should not
//! pay for it in download size.
//!
//! NOTHING HERE KNOWS ABOUT TAURI. The panel is told the list changed through
//! one callback the host installs with [`on_change`], exactly as the Electron
//! main process installed `setModelHandler`. The bridge re-broadcasts it as
//! `models:changed`; this file has never heard of a window.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Parakeet and Cohere Transcribe, on sherpa-onnx. A second engine beside
/// whisper.cpp, with its own catalogue, downloads and command line.
mod sherpa;

/// Where models live. Beside the config rather than in Program Files: no
/// elevation, and an uninstall that leaves them is a reinstall that is instant.
fn models_dir() -> PathBuf {
    crate::core::user_data_path().join("models")
}

/// `app.getPath('home')` — `os.homedir()`, which on Windows is `%USERPROFILE%`.
fn home_dir() -> PathBuf {
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(p) = std::env::var(var) {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
    }
    PathBuf::from(".")
}

/// The `User-Agent` both HuggingFace and GitHub are asked with. GitHub's API
/// refuses a request without one.
fn user_agent() -> String {
    format!("SpaleVoice/{}", env!("CARGO_PKG_VERSION"))
}

// ─── The catalogue ───────────────────────────────────────────────────────────
// Sizes are the real byte counts, used to verify a finished download and to
// tell someone what they are about to spend. `min_ram_gb` is the machine
// requirement, not the file size: whisper loads the whole model and then wants
// working room on top of it.
//
// Only models that are worth running for Serbian are listed. `tiny` is fast and
// produces something that reads like a bad phone line; offering it would be
// offering a disappointment.

#[derive(Clone, Copy)]
struct Catalogue {
    id: &'static str,
    name: &'static str,
    file: &'static str,
    url: &'static str,
    bytes: u64,
    min_ram_gb: u32,
    note: &'static str,
    /// The language this model is always run in when the person dictates in
    /// the mixed Serbian/English mode. Set only for the models trained on one
    /// language: asking a Serbian-only model to guess the language is asking
    /// it a question it was trained never to answer otherwise.
    mixed_as: Option<&'static str>,
}

/// The repositories models are pinned to: whisper.cpp's own conversions, and
/// one Serbian fine-tune of Large v3 already converted for whisper.cpp.
///
/// The URLs below are written out in full because Rust cannot build a `const`
/// string from a template the way the TypeScript did. These constants therefore
/// exist only for the test `every_model_comes_from_a_pinned_hugging_face_repo`,
/// which is what keeps them honest.
#[cfg(test)]
const HF: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
#[cfg(test)]
const HF_SERBIAN: &str = "https://huggingface.co/Sagicc/Whisper.cpp/resolve/main";

const CATALOGUE: &[Catalogue] = &[
    Catalogue {
        id: "base",
        name: "Whisper Base",
        file: "ggml-base.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        bytes: 147_951_465,
        min_ram_gb: 4,
        note: "The smallest one worth having. Understands Serbian, but loses names and endings. Fine for notes to yourself.",
        mixed_as: None,
    },
    Catalogue {
        id: "small",
        name: "Whisper Small",
        file: "ggml-small.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
        bytes: 487_601_967,
        min_ram_gb: 8,
        note: "The first size that is genuinely usable for Serbian. This is the one to take if you are unsure.",
        mixed_as: None,
    },
    Catalogue {
        id: "medium",
        name: "Whisper Medium",
        file: "ggml-medium.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin",
        bytes: 1_533_763_059,
        min_ram_gb: 16,
        note: "Clearly better on accents and long sentences, and clearly slower without a graphics card.",
        mixed_as: None,
    },
    Catalogue {
        id: "large-v3-turbo",
        name: "Whisper Large v3 Turbo",
        file: "ggml-large-v3-turbo.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin",
        bytes: 1_624_555_275,
        min_ram_gb: 16,
        note: "The most accurate that still runs at a sensible speed. Wants a recent processor or a graphics card.",
        mixed_as: None,
    },
    // Serbian fine-tunes of Whisper (Sagicc, trained on Common Voice, FLEURS
    // and Južne vesti), already converted for whisper.cpp and quantised to
    // q5_0. They hear Serbian better than the general models of the same size,
    // and they are always run as Serbian — English words inside a Serbian
    // sentence come through, a whole English sentence is not what they are for.
    Catalogue {
        id: "small-sr",
        name: "Whisper Small · Serbian",
        file: "ggml-whisper-small-sr-q5_0.bin",
        url: "https://huggingface.co/Sagicc/Whisper.cpp/resolve/main/ggml-whisper-small-sr-q5_0.bin",
        bytes: 175_209_680,
        min_ram_gb: 4,
        note: "Trained on Serbian. Small and quick, and better at Serbian than the general Small. Serbian only.",
        mixed_as: Some("sr"),
    },
    Catalogue {
        id: "large-v3-sr",
        name: "Whisper Large v3 · Serbian",
        file: "ggml-large-v3-sr-q5_0.bin",
        url: "https://huggingface.co/Sagicc/Whisper.cpp/resolve/main/ggml-large-v3-sr-q5_0.bin",
        bytes: 1_081_140_203,
        min_ram_gb: 8,
        note: "The most accurate for Serbian. Trained on Serbian speech; slower than Turbo without a graphics card. Serbian only.",
        mixed_as: Some("sr"),
    },
];

fn catalogue_entry(id: &str) -> Option<&'static Catalogue> {
    CATALOGUE.iter().find(|c| c.id == id)
}

// ─── The wire shapes ─────────────────────────────────────────────────────────
// These are `SystemCheck`, `ModelDownloadState` and `LocalModelInfo` from
// `src/shared/types.ts`, and the renderer reads them by name. `camelCase` and
// the dropped `Option` keys are not cosmetic: `foreignPath` absent is what the
// panel tests for when it decides whether a copy is ours to delete.

/// What this computer can do, as the panel shows it.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemCheck {
    pub platform: String,
    pub arch: String,
    pub cpu_name: String,
    pub cpu_cores: u32,
    pub total_ram_gb: f64,
    pub free_ram_gb: f64,
    /// Absent when the filesystem would not say — `undefined`, exactly as
    /// `JSON.stringify` dropped it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_disk_gb: Option<f64>,
    pub models_dir: String,
}

/// How far a download has got. `percent` is capped at 99 until the file has
/// been verified and renamed into place.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadState {
    pub percent: u32,
    pub received_bytes: u64,
    pub total_bytes: u64,
    /// The bytes are all here and an archive is being unpacked — the long
    /// quiet minute at 99% that a large model spends after its download,
    /// which cannot be cancelled. Absent from the wire when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unpacking: bool,
}

/// A model in the catalogue, with everything the panel needs to decide what to
/// offer: whether it is here, whether it is whole, and whether this machine
/// could run it if it were.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelInfo {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub min_ram_gb: u32,
    pub note: String,
    pub installed: bool,
    /// Set when the copy we found is not ours — already on the computer from a
    /// whisper checkout, the Python package, or a folder of weights. Shown, and
    /// never offered for deletion: it is not ours to remove.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreign_path: Option<String>,
    /// Present but the wrong size — offered as a repair, not a download.
    pub damaged: bool,
    pub enough_ram: bool,
    pub enough_disk: bool,
    pub state: Option<ModelDownloadState>,
    /// The download under way is a newer version replacing our own copy,
    /// started by the program rather than by a button.
    pub updating: bool,
    /// Which program runs it: `whisper` (whisper.cpp, the engine row above the
    /// list, which a whisper model cannot run without) or `sherpa` (sherpa-onnx,
    /// fetched together with the model itself, so the row needs nothing else).
    pub engine: &'static str,
}

/// `{ ok, error? }`, the shape every one of these calls answered with.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Outcome {
    fn ok() -> Self {
        Outcome { ok: true, error: None }
    }
    fn failed(error: impl Into<String>) -> Self {
        Outcome { ok: false, error: Some(error.into()) }
    }
}

// ─── What this computer can do ───────────────────────────────────────────────

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// `Math.round(x * 10) / 10` over gibibytes. Math.round rounds half up and so
/// does Rust's `f64::round` for the positive numbers this only ever sees.
fn gb(bytes: u64) -> f64 {
    ((bytes as f64 / GIB) * 10.0).round() / 10.0
}

/// `process.arch`. Node's spelling, not Rust's — the renderer prints it.
fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// Free bytes on the volume the models would land on — not on C:, which may not
/// be the same disk.
///
/// The Electron version used `fsp.statfs` and multiplied `bavail * bsize`, which
/// on Windows is libuv asking for the free space available to THIS caller. That
/// is the number that matters: a volume with a per-user quota has plenty of free
/// space that this account may not have. Guarded, because a failure here must
/// not stop the panel from rendering — `None` means "the filesystem would not
/// say", and the panel then stops claiming anything about disk at all.
fn free_bytes(dir: &Path) -> Option<u64> {
    sys::free_bytes(dir)
}

/// What the machine is, honestly, before anything is offered.
///
/// Creates the models directory as a side effect, the way the Electron one did —
/// the free-space question cannot be asked about a folder that does not exist.
pub fn system_check() -> SystemCheck {
    let dir = models_dir();
    // A failure is reported below as no free space rather than thrown here.
    let _ = std::fs::create_dir_all(&dir);

    SystemCheck {
        platform: format!("{} {}", sys::os_type(), sys::os_release()),
        arch: node_arch().to_string(),
        cpu_name: sys::cpu_name(),
        cpu_cores: sys::cpu_cores(),
        total_ram_gb: gb(sys::total_memory()),
        free_ram_gb: gb(sys::free_memory()),
        free_disk_gb: free_bytes(&dir).map(gb),
        models_dir: dir.display().to_string(),
    }
}

// ─── What is on disk ─────────────────────────────────────────────────────────

/// Installed means: the file is there AND it is the right size. A download that
/// died at 90% leaves a plausible-looking file, and a truncated model fails at
/// load time with something unreadable rather than at check time with a
/// sentence.
fn installed_bytes(file: &str) -> Option<u64> {
    std::fs::metadata(models_dir().join(file)).ok().map(|m| m.len())
}

// ─── What is already on this computer ────────────────────────────────────────
// Plenty of people who would want this already have the models: from a
// whisper.cpp checkout, from the Python whisper package, from a llama.cpp
// folder they keep their weights in. Offering them a 1.5 GB download for a file
// that is sitting on the same disk is the panel being wrong out loud.
//
// So the likely places are looked in. Named directories only, two levels deep,
// with a time budget — walking a whole drive to be thorough would freeze the
// window, and being slightly incomplete here costs a download while being slow
// costs the whole panel.

const SCAN_DEPTH: u32 = 2;
const SCAN_BUDGET_MS: f64 = 1200.0;

/// The folders a whisper model or engine is most likely to be in — for EVERY
/// profile on the machine, not just the one running this program. A model
/// downloaded under another account is on the same disk, and the walk simply
/// skips a profile Windows will not let it read.
fn profile_roots(profile: &Path) -> Vec<PathBuf> {
    let mut roots = vec![
        profile.join(".cache").join("whisper"), // the Python whisper package
        profile.join(".cache").join("huggingface").join("hub"),
        profile.join("models"),
        profile.join("Downloads"),
        profile.join("AppData").join("Local").join("whisper.cpp"),
    ];
    for base in [
        profile.join("AppData").join("Local"),
        profile.join("AppData").join("Roaming"),
    ] {
        if let Ok(rd) = std::fs::read_dir(&base) {
            for e in rd.flatten().take(400) {
                let m = e.path().join("models");
                if m.is_dir() {
                    roots.push(m);
                }
            }
        }
    }
    roots
}

fn scan_roots() -> Vec<PathBuf> {
    let home = home_dir();
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let mut roots = vec![models_dir(), PathBuf::from(&local).join("whisper.cpp")];
    // This profile first, then every other one beside it.
    roots.extend(profile_roots(&home));
    if let Some(users) = home.parent() {
        if let Ok(rd) = std::fs::read_dir(users) {
            for e in rd.flatten().take(64) {
                let p = e.path();
                if p != home && p.is_dir() {
                    roots.extend(profile_roots(&p));
                }
            }
        }
    }
    // Where weights tend to be kept, on any fixed drive.
    for drive in sys::fixed_drives() {
        for name in ["llm", "models", "whisper", "whisper.cpp", "ai"] {
            roots.push(drive.join(name));
        }
    }
    roots.push(PathBuf::from(std::env::var("PROGRAMDATA").unwrap_or_default()));
    roots
        .into_iter()
        // The `r &&` of the TypeScript: an empty %LOCALAPPDATA% made a bare
        // "whisper.cpp" relative path, which exists() would answer about the
        // working directory.
        .filter(|r| {
            !r.as_os_str().is_empty() && r.as_path() != Path::new("whisper.cpp") && r.exists()
        })
        .collect()
}

/// `^ggml-.+\.bin$`, case-insensitively. The `.+` is load-bearing: a file called
/// exactly `ggml-.bin` is not a model, it is somebody's placeholder.
fn is_model_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("ggml-") && lower.ends_with(".bin") && lower.len() > "ggml-".len() + ".bin".len()
}

/// `^(whisper-cli|main)\.exe$`, case-insensitively. The name changed from
/// `main.exe` to `whisper-cli.exe` in whisper.cpp v1.7, so both are looked for
/// rather than assumed.
fn is_engine_exe(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "whisper-cli.exe" || lower == "main.exe"
}

/// Is this engine-named file actually whisper? `whisper-cli.exe` is its own
/// proof. `main.exe` is what whisper.cpp called the program before v1.7 — and
/// also what every C tutorial calls its first program, so across a whole disk
/// it is believed only beside whisper's own libraries, or under a folder with
/// whisper in its name. Anything else named main.exe is somebody's homework.
fn engine_here(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name == "whisper-cli.exe" {
        return true;
    }
    if name != "main.exe" {
        return false;
    }
    let beside_whisper = path
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .map(|rd| {
            rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                n == "whisper.dll" || (n.starts_with("ggml") && n.ends_with(".dll"))
            })
        })
        .unwrap_or(false);
    beside_whisper
        || path.ancestors().skip(1).any(|a| {
            a.file_name()
                .map_or(false, |n| n.to_string_lossy().to_ascii_lowercase().contains("whisper"))
        })
}

// ─── What a ggml file says about itself ──────────────────────────────────────
// A whisper model starts with the magic `lmgg` and eleven little-endian i32
// hyper-parameters. Those numbers, not the file name, say what the model IS:
// the encoder's layer count is the size, the vocabulary says English-only, 128
// mel bins is v3, four decoder layers on a large encoder is Turbo, and ftype is
// the quantisation. A file somebody renamed still tells the truth here, a
// llama.cpp `ggml-model-q4_0.bin` is refused at the magic, and a download that
// died at 2% carries a perfect header on far too few bytes — which is why the
// size is judged against the class the header claims.

/// The four bytes that open every whisper.cpp model: `ggml` as a little-endian
/// u32, which reads as `lmgg` in the file.
const WHISPER_MAGIC: &[u8; 4] = b"lmgg";

/// The hyper-parameters that decide what a model is called and what it needs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WhisperHeader {
    n_vocab: i32,
    n_audio_layer: i32,
    n_text_layer: i32,
    n_mels: i32,
    /// `ftype % 1000` — whisper.cpp keeps a quantisation-format version in the
    /// thousands and the ggml ftype below it.
    ftype: i32,
}

impl WhisperHeader {
    /// Read from the first 48 bytes of a file. `None` for anything that is not
    /// a whisper model, including a whisper model too short to have a header.
    fn parse(head: &[u8]) -> Option<WhisperHeader> {
        if head.len() < 48 || &head[..4] != WHISPER_MAGIC {
            return None;
        }
        let int = |n: usize| i32::from_le_bytes([head[4 + n * 4], head[5 + n * 4], head[6 + n * 4], head[7 + n * 4]]);
        // n_vocab, n_audio_ctx, n_audio_state, n_audio_head, n_audio_layer,
        // n_text_ctx, n_text_state, n_text_head, n_text_layer, n_mels, ftype
        let h = WhisperHeader {
            n_vocab: int(0),
            n_audio_layer: int(4),
            n_text_layer: int(8),
            n_mels: int(9),
            ftype: int(10).rem_euclid(1000),
        };
        let sane = h.n_vocab > 1000 && (1..=64).contains(&h.n_audio_layer) && (1..=64).contains(&h.n_text_layer) && (1..=256).contains(&h.n_mels);
        sane.then_some(h)
    }

    fn read(path: &Path) -> Option<WhisperHeader> {
        let mut fh = std::fs::File::open(path).ok()?;
        let mut head = [0u8; 48];
        fh.read_exact(&mut head).ok()?;
        WhisperHeader::parse(&head)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Size {
    Tiny,
    Base,
    Small,
    Medium,
    Large,
}

/// What a found model is, decided from its header alone.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kind {
    size: Size,
    turbo: bool,
    english_only: bool,
    v3: bool,
    quant: Option<&'static str>,
}

impl Kind {
    fn of(h: &WhisperHeader) -> Option<Kind> {
        let size = match h.n_audio_layer {
            4 => Size::Tiny,
            6 => Size::Base,
            12 => Size::Small,
            24 => Size::Medium,
            32 => Size::Large,
            _ => return None,
        };
        // ggml_ftype: 0 f32, 1 f16, 2 q4_0, 3/4 q4_1, 7 q8_0, 8 q5_0, 9 q5_1.
        let quant = match h.ftype {
            0 | 1 => None,
            2 => Some("q4_0"),
            3 | 4 => Some("q4_1"),
            7 => Some("q8_0"),
            8 => Some("q5_0"),
            9 => Some("q5_1"),
            _ => Some("quantised"),
        };
        Some(Kind {
            size,
            turbo: size == Size::Large && h.n_text_layer == 4,
            english_only: h.n_vocab == 51864,
            v3: h.n_mels == 128,
            quant,
        })
    }

    /// The name the row wears: "Whisper Large v3 Turbo · q5_0",
    /// "Whisper Medium (English only)".
    fn name(&self) -> String {
        let mut s = String::from("Whisper ");
        s.push_str(match self.size {
            Size::Tiny => "Tiny",
            Size::Base => "Base",
            Size::Small => "Small",
            Size::Medium => "Medium",
            Size::Large => "Large",
        });
        if self.size == Size::Large && self.v3 {
            s.push_str(" v3");
        }
        if self.turbo {
            s.push_str(" Turbo");
        }
        if self.english_only {
            s.push_str(" (English only)");
        }
        if let Some(q) = self.quant {
            s.push_str(" · ");
            s.push_str(q);
        }
        s
    }

    /// The same scale the catalogue uses; a quantised medium or large fits in
    /// half the room.
    fn min_ram_gb(&self) -> u32 {
        let full = match self.size {
            Size::Tiny => 2,
            Size::Base => 4,
            Size::Small => 8,
            Size::Medium | Size::Large => 16,
        };
        if self.quant.is_some() && full >= 16 {
            8
        } else {
            full
        }
    }

    /// Below this the file is a download that died, whatever its header says.
    /// Each floor sits under the smallest quantisation whisper.cpp publishes
    /// for the class (tiny-q5_1 is 32 MB, medium-q5_0 539 MB, turbo-q5_0
    /// 574 MB, large-v3-q5_0 1.08 GB).
    fn least_bytes(&self) -> u64 {
        const MB: u64 = 1024 * 1024;
        match (self.size, self.turbo) {
            (Size::Tiny, _) => 25 * MB,
            (Size::Base, _) => 50 * MB,
            (Size::Small, _) => 150 * MB,
            (Size::Medium, _) => 400 * MB,
            (Size::Large, true) => 350 * MB,
            (Size::Large, false) => 800 * MB,
        }
    }

    fn note(&self) -> String {
        let mut n = String::from("Found on this computer, outside our list; used as it is.");
        if self.english_only {
            n.push_str(" English only — it will not transcribe Serbian.");
        } else if self.size == Size::Tiny {
            n.push_str(" Fast, and rough with Serbian.");
        }
        n
    }
}

/// The verdict on one file, read once per (path, size) and remembered — the
/// list is rebuilt ten times a second during a download and must not reopen
/// every model on the disk each time.
#[derive(Clone, Debug, PartialEq)]
enum Judged {
    /// A whole whisper model.
    Whisper { kind: Kind, bytes: u64 },
    /// Whisper by its header, but far too small to be all there.
    Incomplete { kind: Kind, bytes: u64 },
    /// Named like a model and not one — a llama weight, a placeholder.
    NotWhisper,
    /// Deleted, locked, or on a drive that went away.
    Gone,
}

fn judge_bytes(header: Option<WhisperHeader>, bytes: u64) -> Judged {
    match header.and_then(|h| Kind::of(&h)) {
        None => Judged::NotWhisper,
        Some(kind) if bytes < kind.least_bytes() => Judged::Incomplete { kind, bytes },
        Some(kind) => Judged::Whisper { kind, bytes },
    }
}

fn judged() -> &'static Mutex<HashMap<String, (u64, Judged)>> {
    static J: OnceLock<Mutex<HashMap<String, (u64, Judged)>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

fn judge(path: &Path) -> Judged {
    let Ok(meta) = std::fs::metadata(path) else { return Judged::Gone };
    if !meta.is_file() {
        return Judged::Gone;
    }
    let key = path.display().to_string();
    if let Some((len, verdict)) = judged().lock().unwrap().get(&key) {
        if *len == meta.len() {
            return verdict.clone();
        }
    }
    let verdict = judge_bytes(WhisperHeader::read(path), meta.len());
    judged().lock().unwrap().insert(key, (meta.len(), verdict.clone()));
    verdict
}

fn usable(path: &str) -> bool {
    matches!(judge(Path::new(path)), Judged::Whisper { .. })
}

/// Is a found model this catalogue entry in another build — the same model
/// quantised, or converted by somebody else? The class, Turbo and language
/// must match; the quantisation may not. It stands in for the row, so the
/// person who has `ggml-large-v3-turbo-q5_0.bin` sees ONE Large v3 Turbo with
/// USE THIS on it, not their copy under a row offering the same thing as a
/// 1.5 GB download. An English-only file never stands in for a multilingual
/// row: it cannot do what the row promises.
fn stands_in_for(kind: &Kind, m: &Catalogue) -> bool {
    if kind.english_only {
        return false;
    }
    match m.id {
        "base" => kind.size == Size::Base && !kind.turbo,
        "small" => kind.size == Size::Small && !kind.turbo,
        "medium" => kind.size == Size::Medium && !kind.turbo,
        "large-v3-turbo" => kind.size == Size::Large && kind.turbo && kind.v3,
        _ => false,
    }
}

/// The copy on the computer that stands in for this catalogue entry, if any:
/// its path and size. The largest — least quantised — when there are several.
fn variant_for(m: &Catalogue, disk: &Scan) -> Option<(String, u64)> {
    let ours = models_dir();
    disk.models
        .iter()
        // Another catalogue file is never a stand-in: a Serbian fine-tune found
        // in somebody's folder is its own row, not the general Small's.
        .filter(|(file, _)| !CATALOGUE.iter().any(|c| c.file == file.as_str()))
        .filter(|(_, path)| Path::new(path).parent() != Some(ours.as_path()))
        .filter_map(|(_, path)| match judge(Path::new(path)) {
            Judged::Whisper { kind, bytes } if stands_in_for(&kind, m) => Some((path.clone(), bytes)),
            _ => None,
        })
        .max_by_key(|(_, bytes)| *bytes)
}

/// `ggml-large-v3-turbo-q5_0.bin` → `large-v3-turbo-q5_0`: the id a found
/// model is selected by, which `model_path` turns back into the basename.
fn found_model_id(basename: &str) -> String {
    let lower = basename.to_ascii_lowercase();
    lower
        .strip_prefix("ggml-")
        .and_then(|s| s.strip_suffix(".bin"))
        .unwrap_or(&lower)
        .to_string()
}

fn human_size(bytes: u64) -> String {
    let gb = bytes as f64 / GIB;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{} MB", (bytes as f64 / (1024.0 * 1024.0)).round().max(1.0) as u64)
    }
}

/// Every ggml/gguf-looking file and whisper executable under the named roots,
/// keyed by basename. Bounded by depth and by a deadline.
#[derive(Clone, Default, Debug, PartialEq)]
struct Scan {
    /// Keyed by the LOWER-CASED basename, so a `GGML-Base.BIN` found by the
    /// walk matches the catalogue's `ggml-base.bin`. (The JavaScript `Map` was
    /// case-sensitive here and a file with capitals in its name was downloaded
    /// again; harmless, and not worth keeping.)
    models: BTreeMap<String, String>,
    engine: Option<String>,
}

fn scan_disk() -> Scan {
    let mut out = Scan::default();
    let deadline = crate::core::now_ms() + SCAN_BUDGET_MS;
    for root in scan_roots() {
        walk(&root, 0, deadline, &mut out);
    }
    out
}

fn walk(dir: &Path, depth: u32, deadline: f64, out: &mut Scan) {
    if depth > SCAN_DEPTH || crate::core::now_ms() > deadline {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if crate::core::now_ms() > deadline {
            return;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let full = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            walk(&full, depth + 1, deadline, out);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        if is_model_file(&name) {
            out.models
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| full.display().to_string());
        } else if out.engine.is_none() && is_engine_exe(&name) && engine_here(&full) {
            out.engine = Some(full.display().to_string());
        }
    }
}

// The scan NEVER blocks anything. list_models() answers from the last result —
// empty on the very first call — and a stale one is refreshed in the
// background; when it finishes and the answer has changed, the panel is told
// and redraws itself. The alternative, awaiting it, means the window sits blank
// for as long as somebody's disk takes to answer, on a panel most people open
// out of curiosity.
//
// One scan at a time, and never during a download: a progress tick fires ten
// times a second and each one asks for this list.

const SCAN_TTL_MS: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Default)]
struct ScanCache {
    at: f64,
    found: Option<Scan>,
    scanning: bool,
}

fn scan_cache() -> &'static Mutex<ScanCache> {
    static S: OnceLock<Mutex<ScanCache>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(ScanCache::default()))
}

fn found() -> Scan {
    let (cached, fresh, scanning) = {
        let s = scan_cache().lock().unwrap();
        let fresh = s.found.is_some() && crate::core::now_ms() - s.at < SCAN_TTL_MS;
        (s.found.clone(), fresh, s.scanning)
    };
    if !fresh && !scanning && downloads().lock().unwrap().is_empty() {
        // Fire and forget, the way `void refreshScan()` was. Nobody waits.
        std::thread::spawn(refresh_scan);
    }
    let mut out = cached.unwrap_or_default();
    // Then everything the slow walk over the whole computer has found. The
    // usual folders win when both know a file, only because they were looked
    // at more recently.
    if let Some(deep) = deep_found() {
        for (k, v) in deep.models {
            out.models.entry(k).or_insert(v);
        }
        if out.engine.is_none() {
            out.engine = deep.engine;
        }
    }
    // A file deleted since either walk drops out now, not at the next one: a
    // row saying "already on this computer" about a path that is gone is the
    // panel lying, and the check is a stat per model.
    out.models.retain(|_, p| Path::new(p).is_file());
    if out.engine.as_deref().map_or(false, |p| !Path::new(p).is_file()) {
        out.engine = None;
    }
    out
}

fn refresh_scan() {
    {
        let mut s = scan_cache().lock().unwrap();
        if s.scanning {
            return;
        }
        s.scanning = true;
    }
    let before = scan_cache().lock().unwrap().found.clone();
    let f = scan_disk();
    {
        let mut s = scan_cache().lock().unwrap();
        s.at = crate::core::now_ms();
        s.found = Some(f.clone());
        s.scanning = false;
    }

    if !f.models.is_empty() || f.engine.is_some() {
        crate::logline(&format!(
            "[model] found on disk: {} model(s){}",
            f.models.len(),
            if f.engine.is_some() { ", an engine" } else { "" }
        ));
    } else {
        // SAY WHERE IT LOOKED. "I think I already have it installed" is a
        // reasonable thing to believe and an impossible thing to check when the
        // panel only ever says INSTALL. Naming the folders turns it into a
        // question somebody can answer — and it is how we learned that the
        // llama.cpp sitting in one of them is a different program, which cannot
        // transcribe and is correctly ignored.
        crate::logline(&format!(
            "[model] nothing found. Looked for ggml-*.bin and whisper-cli.exe/main.exe in: {}",
            scan_roots()
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(" · ")
        ));
    }
    // Only redraw when it actually says something new.
    let changed = match &before {
        None => true,
        Some(b) => {
            b.engine != f.engine
                || b.models.len() != f.models.len()
                || f.models.iter().any(|(k, v)| b.models.get(k) != Some(v))
        }
    };
    if changed {
        announce();
    }
}

/// Forget the scan — after a download or a delete, the answer has changed.
fn rescan() {
    let mut s = scan_cache().lock().unwrap();
    s.found = None;
    s.at = 0.0;
}

// ─── The whole computer ──────────────────────────────────────────────────────
// The scan above looks where models USUALLY are and answers inside the panel's
// first paint. It cannot answer "I am sure I have this somewhere" — a
// whisper.cpp built in D:\src\whisper.cpp\build\bin, a model left in Downloads.
// So there is a second walk, over every fixed drive, that does: in the
// background, from the moment the program starts, skipping the places a model
// cannot be (Windows itself, package caches, anything marked CACHEDIR.TAG).
//
// It is breadth-first across every drive at once, so `D:\models\ggml-small.bin`
// is on the panel in the first second rather than after the far end of C: has
// been read, and it is read on several threads, because a disk answers six
// `read_dir`s at once far faster than one after another. Everything it finds is
// put on the panel AS IT IS FOUND and written down when it is over, so the next
// start knows the answer before the panel opens — the walk is then only there
// to notice what changed. It runs by itself once a day and whenever the button
// in the panel asks.

const DEEP_DEPTH: u32 = 24;
const DEEP_BUDGET_MS: f64 = 20.0 * 60.0 * 1000.0;
const DEEP_TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const DEEP_THREADS: usize = 6;

/// Folder names never entered, lower-cased: the operating system, package and
/// build caches, recycle bins. No model or engine lives in any of them, and
/// Windows alone is a quarter of a million folders.
const DEEP_SKIP: &[&str] = &[
    "windows",
    "$recycle.bin",
    "system volume information",
    "winsxs",
    "windowsapps",
    "node_modules",
    ".git",
    ".cargo",
    ".rustup",
    ".npm",
    ".gradle",
    ".m2",
    ".nuget",
    "__pycache__",
    "packages",
    "temp",
    "tmp",
    "microsoft",
];

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
struct DeepFound {
    /// When the walk finished, epoch ms.
    at: f64,
    /// Lower-cased basename → full path: every ggml model on the machine.
    models: BTreeMap<String, String>,
    engine: Option<String>,
    folders: u64,
    /// Ran out of time before the last drive was over.
    partial: bool,
}

#[derive(Default)]
struct Deep {
    loaded: bool,
    running: bool,
    found: Option<DeepFound>,
}

fn deep() -> &'static Mutex<Deep> {
    static D: OnceLock<Mutex<Deep>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// Folders visited by the walk under way — the number the panel counts up.
static DEEP_FOLDERS: AtomicU64 = AtomicU64::new(0);

fn deep_cache_path() -> PathBuf {
    crate::core::data_file("found-on-disk.json")
}

/// What the last walk wrote down, minus anything deleted since. Read from disk
/// once; a walk that finishes replaces it.
fn deep_found() -> Option<DeepFound> {
    let mut d = deep().lock().unwrap();
    if !d.loaded {
        d.loaded = true;
        if let Ok(raw) = std::fs::read_to_string(deep_cache_path()) {
            if let Ok(mut f) = serde_json::from_str::<DeepFound>(&raw) {
                f.models.retain(|_, p| Path::new(p).is_file());
                if f.engine.as_deref().map_or(false, |p| !Path::new(p).is_file()) {
                    f.engine = None;
                }
                d.found = Some(f);
            }
        }
    }
    d.found.clone()
}

fn deep_skip(dir: &Path, name_lower: &str) -> bool {
    DEEP_SKIP.contains(&name_lower) || dir.join("CACHEDIR.TAG").is_file()
}

type DeepQueue = Mutex<VecDeque<(PathBuf, u32)>>;

/// Look at one folder: its subfolders go on the queue, its models and engine
/// go on the panel.
fn deep_visit(dir: &Path, depth: u32, queue: &DeepQueue, fresh: &Mutex<DeepFound>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    DEEP_FOLDERS.fetch_add(1, Ordering::Relaxed);
    let mut below = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        // A junction or a link is a loop waiting to happen; the folder it
        // points at is walked in its own right.
        if kind.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let full = entry.path();
        if kind.is_dir() {
            if depth < DEEP_DEPTH && !deep_skip(&full, &name) {
                below.push((full, depth + 1));
            }
        } else if kind.is_file() {
            if is_model_file(&name) {
                deep_note(fresh, &name, &full.display().to_string(), false);
            } else if is_engine_exe(&name) && engine_here(&full) {
                deep_note(fresh, &name, &full.display().to_string(), true);
            }
        }
    }
    if !below.is_empty() {
        queue.lock().unwrap().extend(below);
    }
}

/// One find: into this walk's own record, and straight onto the panel if the
/// last walk did not already know it. Nobody waits for the end of the walk to
/// see a model that was found in its first second.
fn deep_note(fresh: &Mutex<DeepFound>, name: &str, path: &str, engine: bool) {
    {
        let mut f = fresh.lock().unwrap();
        if engine {
            if f.engine.is_none() {
                f.engine = Some(path.to_string());
            }
        } else {
            f.models.entry(name.to_string()).or_insert_with(|| path.to_string());
        }
    }
    let new = {
        let mut d = deep().lock().unwrap();
        let live = d.found.get_or_insert_with(DeepFound::default);
        if engine {
            if live.engine.is_none() {
                live.engine = Some(path.to_string());
                true
            } else {
                false
            }
        } else if live.models.contains_key(name) {
            false
        } else {
            live.models.insert(name.to_string(), path.to_string());
            true
        }
    };
    if new {
        deep_announce();
    }
}

/// At most one redraw a second while the walk runs; the final one, when it
/// finishes, is unconditional.
fn deep_announce() {
    static LAST: Mutex<f64> = Mutex::new(0.0);
    let now = crate::core::now_ms();
    {
        let mut last = LAST.lock().unwrap();
        if now - *last < 1000.0 {
            return;
        }
        *last = now;
    }
    announce();
}

/// Start the walk, unless one is under way. `true` when it started.
pub fn start_deep_scan() -> bool {
    let _ = deep_found();
    {
        let mut d = deep().lock().unwrap();
        if d.running {
            return false;
        }
        d.running = true;
    }
    DEEP_FOLDERS.store(0, Ordering::Relaxed);
    std::thread::spawn(run_deep_scan);
    true
}

fn run_deep_scan() {
    let started = crate::core::now_ms();
    let deadline = started + DEEP_BUDGET_MS;

    // The last walk's answer stays on the panel while this one runs — minus
    // anything deleted since — and is replaced when this one is over.
    {
        let mut d = deep().lock().unwrap();
        if let Some(f) = d.found.as_mut() {
            f.models.retain(|_, p| Path::new(p).is_file());
            if f.engine.as_deref().map_or(false, |p| !Path::new(p).is_file()) {
                f.engine = None;
            }
        }
    }

    let (mut out, out_of_time) = deep_walk_roots(sys::fixed_drives(), deadline);
    out.at = crate::core::now_ms();
    out.folders = DEEP_FOLDERS.load(Ordering::Relaxed);
    out.partial = out_of_time;
    if out.partial {
        // What the last walk knew and this one did not reach stays known, as
        // long as it is still there.
        if let Some(prev) = deep().lock().unwrap().found.clone() {
            for (k, v) in prev.models {
                if Path::new(&v).is_file() {
                    out.models.entry(k).or_insert(v);
                }
            }
            if out.engine.is_none() {
                out.engine = prev.engine.filter(|p| Path::new(p).is_file());
            }
        }
    }
    finish_deep_scan(out, started);
}

/// The walk itself: `roots`, breadth-first, on DEEP_THREADS threads, until
/// the queue is empty or `deadline` passes. What it finds goes on the panel as
/// it goes; the whole answer comes back with whether the clock ran out. Writes
/// nothing down — that is the caller's, so a test can walk a folder of its own.
fn deep_walk_roots(roots: Vec<PathBuf>, deadline: f64) -> (DeepFound, bool) {
    let fresh = Arc::new(Mutex::new(DeepFound::default()));
    let queue: Arc<DeepQueue> = Arc::new(Mutex::new(VecDeque::new()));
    // Shallow first, every drive at once.
    queue.lock().unwrap().extend(roots.into_iter().map(|r| (r, 0)));
    let busy = Arc::new(AtomicUsize::new(0));
    let out_of_time = Arc::new(AtomicBool::new(false));

    let workers: Vec<_> = (0..DEEP_THREADS)
        .map(|_| {
            let (fresh, queue, busy, out_of_time) =
                (fresh.clone(), queue.clone(), busy.clone(), out_of_time.clone());
            std::thread::spawn(move || loop {
                if crate::core::now_ms() > deadline {
                    out_of_time.store(true, Ordering::Relaxed);
                    return;
                }
                let next = {
                    // Taken and counted under the one lock, so a worker that
                    // sees an empty queue and nobody busy is right to leave.
                    let mut q = queue.lock().unwrap();
                    let job = q.pop_front();
                    if job.is_some() {
                        busy.fetch_add(1, Ordering::SeqCst);
                    }
                    job
                };
                match next {
                    Some((dir, depth)) => {
                        deep_visit(&dir, depth, &queue, &fresh);
                        busy.fetch_sub(1, Ordering::SeqCst);
                    }
                    None => {
                        if busy.load(Ordering::SeqCst) == 0 && queue.lock().unwrap().is_empty() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    let out = fresh.lock().unwrap().clone();
    (out, out_of_time.load(Ordering::Relaxed))
}

/// Write the answer down, put it on the panel, and say what was found.
fn finish_deep_scan(out: DeepFound, started: f64) {
    crate::logline(&format!(
        "[model] looked through the whole computer: {} folders in {:.0} s{} — {} model(s){}",
        out.folders,
        (out.at - started) / 1000.0,
        if out.partial { " (stopped at the time limit)" } else { "" },
        out.models.len(),
        if out.engine.is_some() { ", an engine" } else { "" },
    ));
    for path in out.models.values() {
        crate::logline(&format!("[model]   {path}"));
    }
    if let Some(e) = &out.engine {
        crate::logline(&format!("[model]   engine: {e}"));
    }
    if let Ok(text) = serde_json::to_string_pretty(&out) {
        let _ = std::fs::write(deep_cache_path(), text);
    }
    {
        let mut d = deep().lock().unwrap();
        d.found = Some(out);
        d.running = false;
    }
    // The rows change when a model turns up: say so.
    announce();
}

/// Start one on its own when there has never been one, or the last is a day old.
fn deep_scan_if_stale() {
    let stale = match deep_found() {
        None => true,
        Some(f) => crate::core::now_ms() - f.at > DEEP_TTL_MS,
    };
    if stale && downloads().lock().unwrap().is_empty() {
        start_deep_scan();
    }
}

/// The walk, for the panel: whether one is running, how far it is, and what the
/// last one found — split into the catalogue's models and everything else.
pub fn scan_status() -> Value {
    let found = deep_found();
    let running = deep().lock().unwrap().running;
    let ours = models_dir();
    // Every whole whisper model the walk found is a row above; what is left to
    // say here is what it found that is NOT usable, and why.
    let mut models = 0;
    let mut others = Vec::new();
    if let Some(f) = &found {
        for path in f.models.values() {
            if Path::new(path).parent() == Some(ours.as_path()) {
                continue;
            }
            match judge(Path::new(path)) {
                Judged::Whisper { .. } => models += 1,
                Judged::Incomplete { bytes, .. } => {
                    others.push(format!("{path} (incomplete — {} of a model)", human_size(bytes)))
                }
                Judged::NotWhisper => others.push(format!("{path} (not a whisper model)")),
                Judged::Gone => {}
            }
        }
    }
    json!({
        "running": running,
        "folders": if running {
            DEEP_FOLDERS.load(Ordering::Relaxed)
        } else {
            found.as_ref().map_or(0, |f| f.folders)
        },
        "at": found.as_ref().map(|f| f.at).filter(|at| *at > 0.0),
        "partial": found.as_ref().map_or(false, |f| f.partial),
        "engine": found.as_ref().and_then(|f| f.engine.clone()),
        "models": models,
        "others": others,
    })
}

/// Where a model actually is: ours if we downloaded it, otherwise wherever it
/// was found. `None` when it is nowhere.
pub fn model_path(id: &str) -> Option<PathBuf> {
    let disk = found();
    if let Some(m) = catalogue_entry(id) {
        let ours = models_dir().join(m.file);
        if installed_bytes(m.file) == Some(expected_bytes(m)) {
            return Some(ours);
        }
        // The exact file elsewhere, or the same model in another build.
        return disk
            .models
            .get(m.file)
            .filter(|p| usable(p))
            .map(PathBuf::from)
            .or_else(|| variant_for(m, &disk).map(|(p, _)| PathBuf::from(p)));
    }
    // A model that is not in the catalogue is selected by the name it was
    // found under, and is only ever somebody else's copy.
    let file = format!("ggml-{}.bin", id.to_ascii_lowercase());
    disk.models.get(&file).filter(|p| usable(p)).map(PathBuf::from)
}

/// What a model is called, for a sentence: the catalogue's name, a found
/// model's name from its header, or the id when it is neither.
fn model_name(id: &str) -> String {
    if let Some(m) = catalogue_entry(id) {
        return m.name.to_string();
    }
    if let Some(s) = sherpa::entry(id) {
        return s.name.to_string();
    }
    match model_path(id).map(|p| judge(&p)) {
        Some(Judged::Whisper { kind, .. }) => kind.name(),
        _ => id.to_string(),
    }
}

/// One row per whole whisper model on the computer that the catalogue does
/// not list — a large-v3, an English-only medium, a quantised turbo. They are
/// somebody else's copies: usable as they are, never deleted from here, never
/// updated from here. Smallest first, the way the catalogue reads.
fn found_rows(disk: &Scan, sys_check: &SystemCheck, hidden: &[String]) -> Vec<LocalModelInfo> {
    let ours = models_dir();
    let mut rows: Vec<(u64, LocalModelInfo)> = disk
        .models
        .iter()
        .filter(|(file, _)| !CATALOGUE.iter().any(|m| m.file == file.as_str()))
        .filter(|(_, path)| Path::new(path).parent() != Some(ours.as_path()))
        .filter(|(_, path)| !hidden.contains(path))
        .filter_map(|(file, path)| match judge(Path::new(path)) {
            Judged::Whisper { kind, bytes } => Some((
                bytes,
                LocalModelInfo {
                    id: found_model_id(file),
                    name: kind.name(),
                    bytes,
                    min_ram_gb: kind.min_ram_gb(),
                    note: kind.note(),
                    installed: true,
                    foreign_path: Some(path.clone()),
                    damaged: false,
                    enough_ram: sys_check.total_ram_gb >= kind.min_ram_gb() as f64,
                    enough_disk: true,
                    state: None,
                    updating: false,
                    engine: "whisper",
                },
            )),
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// At start: what the last walk wrote down is loaded, the usual folders are
/// looked at, and the whole computer is walked if it has not been in a day —
/// all off the main thread, before anybody opens the panel. That is what makes
/// the panel's first paint the right answer instead of INSTALL everywhere.
pub fn boot() {
    std::thread::spawn(|| {
        let _ = deep_found();
        refresh_scan();
        deep_scan_if_stale();
        check_updates_if_due();
        ensure_vad_model();
        sherpa::boot();
    });
}

/// One row per catalogue entry, decided entirely from numbers the caller
/// already has. Pulled out of `list_models` so the edge cases — a half-written
/// file, somebody else's copy, a machine that is too small — can be tested
/// without a disk.
fn describe(
    m: &Catalogue,
    size: Option<u64>,
    on_disk_elsewhere: Option<&str>,
    total_ram_gb: f64,
    free_disk_gb: Option<f64>,
    state: Option<ModelDownloadState>,
) -> LocalModelInfo {
    // Somebody else's copy counts. It is the same file, and downloading it a
    // second time to a folder with our name on it helps nobody.
    let elsewhere = if size == Some(m.bytes) { None } else { on_disk_elsewhere };
    LocalModelInfo {
        id: m.id.to_string(),
        name: m.name.to_string(),
        bytes: m.bytes,
        min_ram_gb: m.min_ram_gb,
        note: m.note.to_string(),
        installed: size == Some(m.bytes) || elsewhere.is_some(),
        foreign_path: elsewhere.map(|p| p.to_string()),
        // There but wrong — offered as a repair rather than a download. Only
        // ever said about our own copy; a file we did not fetch is not ours to
        // call broken.
        damaged: elsewhere.is_none() && size.is_some() && size != Some(m.bytes),
        enough_ram: total_ram_gb >= m.min_ram_gb as f64,
        enough_disk: match free_disk_gb {
            None => true,
            Some(g) => g * GIB > m.bytes as f64 * 1.1,
        },
        state,
        updating: false,
        engine: "whisper",
    }
}

/// The engine rides in the same list as a pseudo-entry, so one panel, one
/// progress map and one broadcast serve both. It is first because no model is
/// usable without it.
fn engine_row(
    ours: Option<&Path>,
    foreign: Option<&str>,
    state: Option<ModelDownloadState>,
) -> LocalModelInfo {
    LocalModelInfo {
        id: ENGINE_ID.to_string(),
        name: "Speech engine".to_string(),
        bytes: 8 * 1024 * 1024,
        min_ram_gb: 0,
        note: "whisper.cpp, the program that actually runs a model.".to_string(),
        installed: ours.is_some() || foreign.is_some(),
        foreign_path: if ours.is_some() { None } else { foreign.map(|p| p.to_string()) },
        damaged: false,
        enough_ram: true,
        enough_disk: true,
        state,
        updating: false,
        engine: "whisper",
    }
}

/// The whole panel, in the order it is drawn: the engine, then the catalogue.
pub fn list_models() -> Vec<LocalModelInfo> {
    deep_scan_if_stale();
    let sys_check = system_check();
    let disk = found();
    // Asked once. find_engine_exe is a recursive directory walk, and this list
    // is rebuilt ten times a second while a download is running.
    let engine_exe = find_engine_exe(&engine_dir());

    let mut rows = Vec::with_capacity(CATALOGUE.len() + 1);
    let mut engine = engine_row(
        engine_exe.as_deref(),
        disk.engine.as_deref(),
        download_state(ENGINE_ID),
    );
    engine.updating = is_updating(ENGINE_ID);
    rows.push(engine);
    // Found copies that stand in for a catalogue row, so they are not listed
    // a second time below it.
    let mut stand_ins: Vec<String> = Vec::new();
    for m in CATALOGUE {
        // The size a whole copy has NOW — the catalogue's number until an
        // update has replaced the file with a newer, differently sized one.
        let current = Catalogue { bytes: expected_bytes(m), ..*m };
        // Somebody else's copy counts only when it is a whole whisper model:
        // a header on 2.7 MB is a download that died, and offering it as
        // "already on this computer" hands the person a load error later.
        let elsewhere = disk.models.get(m.file);
        let (foreign, rejected) = match elsewhere.map(|p| (p, judge(Path::new(p)))) {
            Some((p, Judged::Whisper { .. })) => (Some(p.as_str()), None),
            Some((p, Judged::Incomplete { bytes, .. })) => (None, Some((p.as_str(), bytes))),
            _ => (None, None),
        };
        // Neither our whole copy nor the exact file elsewhere: the same model
        // in another build stands in, and its row is this one.
        let own_whole = installed_bytes(m.file) == Some(current.bytes);
        let variant = if foreign.is_none() && !own_whole { variant_for(m, &disk) } else { None };
        let foreign = foreign.or(variant.as_ref().map(|(p, _)| p.as_str()));
        let mut row = describe(
            &current,
            installed_bytes(m.file),
            foreign,
            sys_check.total_ram_gb,
            sys_check.free_disk_gb,
            download_state(m.id),
        );
        if let Some((p, bytes)) = &variant {
            // The size on the row is the size of the copy that will run.
            row.bytes = *bytes;
            stand_ins.push(p.clone());
        }
        if let (false, Some((p, bytes))) = (row.installed, rejected) {
            row.note = format!(
                "A copy at {p} is incomplete ({} of {}) and cannot be loaded. {}",
                human_size(bytes),
                human_size(current.bytes),
                m.note
            );
        }
        row.updating = is_updating(m.id);
        rows.push(row);
    }
    rows.extend(sherpa::rows(&sys_check));
    rows.extend(found_rows(&disk, &sys_check, &stand_ins));
    rows
}

// ─── Keeping up ──────────────────────────────────────────────────────────────
// The catalogue pins four files in one repository, and that repository moves:
// a model is re-converted, a build of whisper.cpp fixes something. Nobody
// should have to know that. Once a day, off the main thread, the program asks
// what the repository holds now — ONE request, the tree listing, which names
// every file with its size and sha256 — and compares it with what it wrote
// down when it downloaded ours. A copy that differs is fetched again, through
// the same download the button uses, and the row shows it happening. Only OUR
// copies: a model found elsewhere on the computer belongs to whoever put it
// there. The engine is kept up the same way, by release tag.

const HF_TREE: &str = "https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main";
const UPDATE_TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// What we know about a copy we downloaded: its size, and the sha256 the
/// repository published for it at the time.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct Record {
    bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default)]
    at: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct Manifest {
    #[serde(default)]
    files: BTreeMap<String, Record>,
    /// The whisper.cpp release tag the engine folder was unpacked from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    engine_tag: Option<String>,
    /// When the repository was last asked, epoch ms.
    #[serde(default)]
    checked: f64,
}

fn manifest_path() -> PathBuf {
    models_dir().join("manifest.json")
}

/// Read from disk once, written through. The list asks for it ten times a
/// second during a download.
fn manifest_cell() -> &'static Mutex<Option<Manifest>> {
    static M: OnceLock<Mutex<Option<Manifest>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(None))
}

fn manifest() -> Manifest {
    let mut cell = manifest_cell().lock().unwrap();
    if cell.is_none() {
        *cell = Some(
            std::fs::read_to_string(manifest_path())
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
        );
    }
    cell.clone().unwrap_or_default()
}

fn save_manifest(m: Manifest) {
    let _ = std::fs::create_dir_all(models_dir());
    if let Ok(text) = serde_json::to_string_pretty(&m) {
        let _ = std::fs::write(manifest_path(), text);
    }
    *manifest_cell().lock().unwrap() = Some(m);
}

fn record(file: &str, bytes: u64, sha256: Option<String>) {
    let mut m = manifest();
    m.files.insert(
        file.to_string(),
        Record { bytes, sha256, at: crate::core::now_ms() },
    );
    save_manifest(m);
}

/// The size a whole copy of this model has — the catalogue's number until an
/// update has replaced our file with a differently sized one.
fn expected_bytes(m: &Catalogue) -> u64 {
    manifest().files.get(m.file).map(|r| r.bytes).unwrap_or(m.bytes)
}

/// One file in the repository, as the tree listing describes it.
#[derive(Clone, Debug, PartialEq)]
struct Remote {
    bytes: u64,
    sha256: Option<String>,
}

fn parse_tree(tree: &Value) -> BTreeMap<String, Remote> {
    let mut out = BTreeMap::new();
    for e in tree.as_array().into_iter().flatten() {
        if e.get("type").and_then(|t| t.as_str()) != Some("file") {
            continue;
        }
        let Some(path) = e.get("path").and_then(|p| p.as_str()) else { continue };
        let lfs = e.get("lfs");
        let bytes = lfs
            .and_then(|l| l.get("size"))
            .or_else(|| e.get("size"))
            .and_then(|s| s.as_u64())
            .unwrap_or(0);
        let sha256 = lfs
            .and_then(|l| l.get("oid"))
            .and_then(|o| o.as_str())
            .map(|s| s.to_string());
        out.insert(path.to_string(), Remote { bytes, sha256 });
    }
    out
}

fn remote_files() -> Result<BTreeMap<String, Remote>, String> {
    let mut resp = ureq::get(HF_TREE)
        .header("User-Agent", user_agent())
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("Hugging Face answered {status}."));
    }
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let tree: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let files = parse_tree(&tree);
    *remote_cache().lock().unwrap() = Some(files.clone());
    Ok(files)
}

/// The last listing fetched, for a download to know the size it should
/// expect when the catalogue's number is behind the repository.
fn remote_cache() -> &'static Mutex<Option<BTreeMap<String, Remote>>> {
    static R: OnceLock<Mutex<Option<BTreeMap<String, Remote>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

/// Which of OUR copies the repository has moved past. A copy downloaded before
/// anything was written down is taken to be the repository's file when it has
/// the repository's size, and old otherwise.
fn outdated(remote: &BTreeMap<String, Remote>, manifest: &Manifest) -> Vec<&'static Catalogue> {
    let ours: BTreeMap<String, u64> = CATALOGUE
        .iter()
        .filter_map(|m| installed_bytes(m.file).map(|b| (m.file.to_string(), b)))
        .collect();
    outdated_among(&ours, remote, manifest)
}

/// `ours` is basename → size of every copy in OUR folder; nothing else is
/// ever a candidate.
fn outdated_among(
    ours: &BTreeMap<String, u64>,
    remote: &BTreeMap<String, Remote>,
    manifest: &Manifest,
) -> Vec<&'static Catalogue> {
    CATALOGUE
        .iter()
        .filter(|m| {
            let Some(&size) = ours.get(m.file) else { return false };
            let Some(r) = remote.get(m.file) else { return false };
            if r.bytes == 0 {
                return false;
            }
            match manifest.files.get(m.file) {
                Some(rec) => match (&rec.sha256, &r.sha256) {
                    (Some(a), Some(b)) => a != b,
                    _ => rec.bytes != r.bytes,
                },
                None => size != r.bytes,
            }
        })
        .collect()
}

/// The ids whose download under way is an update the program started.
fn updating() -> &'static Mutex<Vec<String>> {
    static U: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    U.get_or_init(Default::default)
}

fn is_updating(id: &str) -> bool {
    updating().lock().unwrap().iter().any(|u| u == id)
}

/// Once a day, and never over a download somebody started.
pub fn check_updates_if_due() {
    let due = crate::core::now_ms() - manifest().checked > UPDATE_TTL_MS;
    if due && downloads().lock().unwrap().is_empty() {
        check_updates();
    }
}

fn check_updates() {
    let remote = match remote_files() {
        Ok(r) => r,
        Err(e) => {
            crate::logline(&format!("[model] could not ask the repository what is new: {e}"));
            return;
        }
    };
    {
        let mut m = manifest();
        m.checked = crate::core::now_ms();
        // Copies from before anything was written down: the ones that match
        // the repository today are written down today.
        for c in CATALOGUE {
            if m.files.contains_key(c.file) {
                continue;
            }
            if let (Some(size), Some(r)) = (installed_bytes(c.file), remote.get(c.file)) {
                if size == r.bytes {
                    m.files.insert(
                        c.file.to_string(),
                        Record { bytes: size, sha256: r.sha256.clone(), at: crate::core::now_ms() },
                    );
                }
            }
        }
        save_manifest(m);
    }

    for m in outdated(&remote, &manifest()) {
        if !downloads().lock().unwrap().is_empty() {
            break;
        }
        crate::logline(&format!(
            "[model] {} has a newer version in the repository; fetching it",
            m.id
        ));
        updating().lock().unwrap().push(m.id.to_string());
        let out = download_model(m.id);
        updating().lock().unwrap().retain(|u| u != m.id);
        if !out.ok {
            crate::logline(&format!(
                "[model] {} could not be updated: {}",
                m.id,
                out.error.unwrap_or_default()
            ));
        }
    }
    check_engine_update();
}

/// A newer whisper.cpp release replaces our engine folder. One we unpacked
/// before tags were written down is replaced once, so the tag is known.
fn check_engine_update() {
    if find_engine_exe(&engine_dir()).is_none() || !downloads().lock().unwrap().is_empty() {
        return;
    }
    let Ok((_, tag)) = asset() else { return };
    if manifest().engine_tag.as_deref() == Some(tag.as_str()) {
        return;
    }
    crate::logline(&format!("[model] whisper.cpp {tag} is out; replacing the engine"));
    updating().lock().unwrap().push(ENGINE_ID.to_string());
    let out = download_engine();
    updating().lock().unwrap().retain(|u| u != ENGINE_ID);
    if !out.ok {
        crate::logline(&format!(
            "[model] the engine could not be updated: {}",
            out.error.unwrap_or_default()
        ));
    }
}

// ─── Downloading ─────────────────────────────────────────────────────────────

fn downloads() -> &'static Mutex<BTreeMap<String, ModelDownloadState>> {
    static D: OnceLock<Mutex<BTreeMap<String, ModelDownloadState>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// One flag per running download. Setting it stops the read loop, which is what
/// `req.destroy(new Error('cancelled'))` did.
fn aborts() -> &'static Mutex<BTreeMap<String, Arc<AtomicBool>>> {
    static A: OnceLock<Mutex<BTreeMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

fn download_state(id: &str) -> Option<ModelDownloadState> {
    downloads().lock().unwrap().get(id).cloned()
}

type Listener = Arc<dyn Fn(Value) + Send + Sync + 'static>;

fn listener() -> &'static Mutex<Option<Listener>> {
    static L: OnceLock<Mutex<Option<Listener>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(None))
}

/// Install the one thing that is told when the model list changes — a
/// download's progress, a finished install, a delete, or a background scan that
/// turned something up.
///
/// This is `setModelHandler`. The host hands in a closure that re-broadcasts the
/// rows as `models:changed`; this module never learns what a window is.
pub fn on_change(f: impl Fn(Value) + Send + Sync + 'static) {
    *listener().lock().unwrap() = Some(Arc::new(f));
}

fn announce() {
    let Some(f) = listener().lock().unwrap().clone() else { return };
    let Ok(rows) = serde_json::to_value(list_models()) else { return };
    // A listener must not break a download. Under Electron a throwing callback
    // was swallowed by a try/catch; here the equivalent is refusing to let it
    // unwind out through the read loop that called us.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || f(rows)));
}

/// The first four bytes of every ggml/gguf model. Checked before the file is
/// accepted, because a captive-portal login page is also 148 MB of something
/// and would otherwise be renamed into place as a model.
fn magic_is_a_model(head: &[u8; 4]) -> bool {
    head == b"ggml" || head == b"GGUF" || head == b"lmgg"
}

fn looks_like_a_model(file: &Path) -> bool {
    let Ok(mut fh) = std::fs::File::open(file) else { return false };
    let mut head = [0u8; 4];
    // A file too short to hold the magic is not a model either — the JavaScript
    // read into a zero-filled buffer and compared a string that could not match.
    if fh.read_exact(&mut head).is_err() {
        return false;
    }
    magic_is_a_model(&head)
}

/// The id the engine download reports progress under, so one panel and one
/// progress map serve both it and the models.
pub const ENGINE_ID: &str = "__engine__";

/// How long between progress announcements. Ten times a second is plenty for a
/// number a person is reading, and it keeps a gigabyte download from flooding
/// the bridge.
const ANNOUNCE_EVERY_MS: f64 = 100.0;

/// Stream a URL to a file, reporting percent as it goes and following the
/// redirects that both HuggingFace and GitHub releases hand out. `expected` is
/// used for the percentage when the server declines to send a length.
///
/// DIVERGENCE: the Electron version cancelled by destroying the socket, which
/// aborts a download in the middle of a TCP read. `ureq` is blocking and hands
/// out no handle another thread may destroy, so cancellation is a flag checked
/// once per chunk instead. On a live download that is one 64 KB read away —
/// indistinguishable to the person watching — but a download stalled on a dead
/// connection will sit until the read itself gives up rather than stopping the
/// instant the button is pressed.
///
/// Answers with the size the server said it was sending (or `expected` when it
/// said nothing), for a caller that verifies against the server rather than a
/// pinned number.
fn fetch_to(url: &str, dest: &Path, id: &str, expected: u64) -> Result<u64, String> {
    use std::io::Write;

    let cancel = Arc::new(AtomicBool::new(false));
    aborts().lock().unwrap().insert(id.to_string(), cancel.clone());

    let mut out = std::io::BufWriter::new(
        std::fs::File::create(dest).map_err(|e| e.to_string())?,
    );

    let mut resp = ureq::get(url)
        .header("User-Agent", user_agent())
        .config()
        // Answered here rather than raised as an error, so the sentence the
        // person reads is ours and names the status code.
        .http_status_as_error(false)
        // The JavaScript followed at most five hops itself and then said "Too
        // many redirects."; ureq does the following and errors on the sixth.
        .max_redirects(5)
        .build()
        .call()
        .map_err(|e| match e {
            ureq::Error::TooManyRedirects => "Too many redirects.".to_string(),
            other => other.to_string(),
        })?;

    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("The download server answered {status}."));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }

    // The raw header, not the decoded length: `Number(headers['content-length'])
    // || expected` treated 0 and a missing header the same way.
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(expected);

    let mut reader = resp.body_mut().as_reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut received: u64 = 0;
    let mut last_announce = 0.0f64;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_string());
        }
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        received += n as u64;

        let now = crate::core::now_ms();
        if now - last_announce > ANNOUNCE_EVERY_MS {
            last_announce = now;
            downloads().lock().unwrap().insert(
                id.to_string(),
                ModelDownloadState {
                    percent: if total > 0 {
                        (((received as f64 / total as f64) * 100.0).floor() as u32).min(99)
                    } else {
                        0
                    },
                    received_bytes: received,
                    total_bytes: total,
                    unpacking: false,
                },
            );
            announce();
        }
    }

    out.flush().map_err(|e| e.to_string())?;
    Ok(total)
}

/// `fsp.rm(path, { force: true })` — a file that is not there is not a failure.
fn rm_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn rm_dir_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// `cancelled` is the sentinel the read loop throws; everything else is a
/// sentence somebody reads.
fn message_for(err: &str) -> String {
    if err == "cancelled" {
        "Download cancelled.".to_string()
    } else if err.is_empty() {
        "The download failed.".to_string()
    } else {
        err.to_string()
    }
}

/// Fetch one catalogue model, verify it, and put it where the engine looks.
pub fn download_model(id: &str) -> Outcome {
    if let Some(s) = sherpa::entry(id) {
        return sherpa::download(s);
    }
    let Some(m) = catalogue_entry(id) else { return Outcome::failed("No such model.") };
    if downloads().lock().unwrap().contains_key(id) {
        return Outcome::failed("Already downloading.");
    }

    let dir = models_dir();
    // The Electron version let a failing mkdir reject the whole call before any
    // progress state existed; the same ordering is kept so nothing stale is left
    // in the progress map when the disk says no.
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Outcome::failed(e.to_string());
    }
    let final_path = dir.join(m.file);
    // Written under .part and renamed only once verified, so a killed download
    // can never be mistaken for an installed model.
    let part_path = part_of(&final_path);

    // The size to expect is the repository's, not the catalogue's: the file
    // there may have been replaced since this build was made. The listing is
    // asked for once if nobody has yet; without it the catalogue's number
    // stands.
    if remote_cache().lock().unwrap().is_none() {
        let _ = remote_files();
    }
    let remote = remote_cache().lock().unwrap().as_ref().and_then(|r| r.get(m.file).cloned());
    let want = remote.as_ref().map(|r| r.bytes).filter(|b| *b > 0).unwrap_or_else(|| expected_bytes(m));

    downloads().lock().unwrap().insert(
        id.to_string(),
        ModelDownloadState { percent: 0, received_bytes: 0, total_bytes: want, unpacking: false },
    );
    announce();

    let result = (|| -> Result<(), String> {
        fetch_to(m.url, &part_path, id, want)?;

        let size = std::fs::metadata(&part_path).map_err(|e| e.to_string())?.len();
        if size != want {
            let _ = rm_force(&part_path);
            return Err(format!(
                "The file arrived the wrong size ({size} bytes, expected {want}). Try again."
            ));
        }
        if !looks_like_a_model(&part_path) {
            let _ = rm_force(&part_path);
            return Err(
                "What arrived is not a model file. If you are on a public network, sign in to it first."
                    .to_string(),
            );
        }

        std::fs::rename(&part_path, &final_path).map_err(|e| e.to_string())?;
        // Written down with the repository's sha256, which is what the daily
        // check compares against to know whether this copy is still current.
        record(m.file, size, remote.and_then(|r| r.sha256));
        rescan();
        crate::logline(&format!(
            "[model] {} installed ({} MB)",
            m.id,
            (size as f64 / (1024.0 * 1024.0)).round() as u64
        ));
        Ok(())
    })();

    let out = match result {
        Ok(()) => Outcome::ok(),
        Err(e) => {
            let _ = rm_force(&part_path);
            let message = message_for(&e);
            crate::logline(&format!("[model] {} {message}", m.id));
            Outcome::failed(message)
        }
    };

    downloads().lock().unwrap().remove(id);
    aborts().lock().unwrap().remove(id);
    announce();
    out
}

/// The half-written file's name. Never `ggml-small.bin` until it has been
/// verified — a `.part` cannot be mistaken for an installed model by anything
/// that only looks at names.
fn part_of(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

/// Stop a running download. Silent when there is nothing running under that id.
pub fn cancel_model_download(id: &str) {
    // Cloned out from under the lock rather than signalled while holding it:
    // the read loop it stops is itself reaching for this map on the way out.
    let flag = aborts().lock().unwrap().get(id).cloned();
    if let Some(flag) = flag {
        flag.store(true, Ordering::Relaxed);
    }
}

// ─── The engine ──────────────────────────────────────────────────────────────
// whisper.cpp's own Windows build. Fetched from its GitHub release rather than
// pinned to a URL, because asset names have changed across versions and a
// hardcoded link is a feature that breaks on somebody else's release day.
//
// The plain x64 build is taken deliberately over the BLAS and cuBLAS ones: 8 MB
// against 20 and 640, no extra runtimes, and it runs anywhere. Somebody who
// wants their graphics card involved is somebody who will say so.

/// The newest releases, prereleases included. NOT `/releases/latest`: since
/// the 1.9 line whisper.cpp publishes its tagged versions (v1.9.4, v1.9.5) with
/// no files at all, and the Windows builds ride on the numbered build releases
/// (b5454) it marks as prereleases. Asking for "latest" found a release with
/// nothing in it, and the engine could not be installed by anyone.
const ENGINE_REPO: &str = "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=20";
const ENGINE_ASSET: &str = "whisper-bin-x64.zip";

fn engine_dir() -> PathBuf {
    crate::core::user_data_path().join("engine")
}

/// The executable, wherever the zip decided to put it. Its name changed from
/// main.exe to whisper-cli.exe in v1.7, so both are looked for rather than
/// assumed — and it is found by walking, because the zip has nested one level
/// in some releases and not in others.
fn find_engine_exe(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let full = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() && is_engine_exe(&name) {
            return Some(full);
        }
        if kind.is_dir() {
            if let Some(found) = find_engine_exe(&full) {
                return Some(found);
            }
        }
    }
    None
}

/// Is whisper.cpp itself here? No model is usable without it.
pub fn engine_installed() -> bool {
    find_engine_exe(&engine_dir()).is_some()
}

/// The download URL of the Windows build in the latest whisper.cpp release,
/// and the release's tag — the one thing that says which version it is.
fn asset() -> Result<(String, String), String> {
    let mut resp = ureq::get(ENGINE_REPO)
        .header("User-Agent", user_agent())
        .header("Accept", "application/vnd.github+json")
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .map_err(|e| e.to_string())?;

    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("GitHub answered {status}."));
    }
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let releases: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    newest_engine_asset(&releases).ok_or_else(|| {
        format!("No recent whisper.cpp release carries the {ENGINE_ASSET} build.")
    })
}

/// The first release in GitHub's newest-first list that actually carries the
/// Windows build, as (download URL, tag). Drafts are skipped; prereleases are
/// not, because that is where whisper.cpp puts its builds.
fn newest_engine_asset(releases: &Value) -> Option<(String, String)> {
    // `/releases/latest` answers with one object rather than a list; accept
    // that shape too, so a cached or mocked answer of either kind works.
    let list: Vec<&Value> = match releases.as_array() {
        Some(a) => a.iter().collect(),
        None => vec![releases],
    };
    list.into_iter()
        .filter(|r| r.get("draft").and_then(Value::as_bool) != Some(true))
        .find_map(|r| {
            let url = r
                .get("assets")
                .and_then(|a| a.as_array())?
                .iter()
                .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(ENGINE_ASSET))?
                .get("browser_download_url")?
                .as_str()?
                .to_string();
            let tag = r.get("tag_name").and_then(|t| t.as_str()).unwrap_or("").to_string();
            Some((url, tag))
        })
}

/// bsdtar, which has been in System32 since Windows 10 1803 and reads zip. A
/// zip library would be a dependency for one call.
///
/// Deliberately NOT run with `CREATE_NO_WINDOW`: the Electron version did not
/// pass `windowsHide` here either, and the brief console flash while a zip is
/// unpacked is what shipped. The whisper run below DOES hide its window, because
/// that one is on the dictation path and happens on every sentence.
fn unzip(zip: &Path, into: &Path) -> Result<(), String> {
    let root = std::env::var("SystemRoot").unwrap_or_default();
    let root = if root.is_empty() { "C:\\Windows".to_string() } else { root };
    let tar = PathBuf::from(root).join("System32").join("tar.exe");

    let out = std::process::Command::new(&tar)
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(into)
        .output()
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        return Err(stderr);
    }
    Err(format!("{} failed ({})", tar.display(), out.status))
}

/// Fetch whisper.cpp's own Windows build and unpack it beside the models.
pub fn download_engine() -> Outcome {
    if downloads().lock().unwrap().contains_key(ENGINE_ID) {
        return Outcome::failed("Already downloading.");
    }
    let dir = engine_dir();
    let zip = dir.join("engine.zip");

    downloads().lock().unwrap().insert(
        ENGINE_ID.to_string(),
        ModelDownloadState { percent: 0, received_bytes: 0, total_bytes: 0, unpacking: false },
    );
    announce();

    let result = (|| -> Result<(), String> {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let (url, tag) = asset()?;
        fetch_to(&url, &zip, ENGINE_ID, 0)?;
        unzip(&zip, &dir)?;
        rm_force(&zip).map_err(|e| e.to_string())?;

        let Some(exe) = find_engine_exe(&dir) else {
            return Err("The download unpacked, but no whisper executable was inside it."
                .to_string());
        };
        // The voice detector rides along. Not fatal: without it whisper still
        // runs, it only goes back to hearing words in room tone.
        if let Err(e) = fetch_vad_model() {
            crate::logline(&format!("[model] voice detector not fetched: {e}"));
        }
        // The tag is what the daily check compares the latest release against.
        let mut man = manifest();
        man.engine_tag = Some(tag);
        save_manifest(man);
        rescan();
        crate::logline(&format!("[model] engine installed: {}", exe.display()));
        Ok(())
    })();

    let out = match result {
        Ok(()) => Outcome::ok(),
        Err(e) => {
            let _ = rm_force(&zip);
            let message = message_for(&e);
            crate::logline(&format!("[model] engine: {message}"));
            Outcome::failed(message)
        }
    };

    downloads().lock().unwrap().remove(ENGINE_ID);
    aborts().lock().unwrap().remove(ENGINE_ID);
    announce();
    out
}

/// Remove whisper.cpp. Note there is no `rescan()` here, exactly as there was
/// none in the Electron version: the scan cache remembers somebody ELSE's
/// engine, and deleting ours says nothing about theirs.
pub fn delete_engine() -> Outcome {
    match rm_dir_force(&engine_dir()) {
        Ok(()) => {
            announce();
            Outcome::ok()
        }
        Err(e) => Outcome::failed(if e.to_string().is_empty() {
            "Could not delete it.".to_string()
        } else {
            e.to_string()
        }),
    }
}

/// Give the disk back. Only ever our own copy — a model found in somebody's
/// whisper checkout is not ours to remove, and the panel does not offer it.
pub fn delete_model(id: &str) -> Outcome {
    if let Some(s) = sherpa::entry(id) {
        return sherpa::delete(s);
    }
    let Some(m) = catalogue_entry(id) else {
        // A found model is somebody else's file; the panel never offers the
        // button, and the bridge is told the same thing.
        return Outcome::failed(if model_path(id).is_some() {
            "That copy was found on this computer, not downloaded here — it is not ours to delete."
        } else {
            "No such model."
        });
    };
    let dir = models_dir();
    let result = rm_force(&dir.join(m.file)).and_then(|()| {
        let mut part = std::ffi::OsString::from(m.file);
        part.push(".part");
        rm_force(&dir.join(part))
    });
    match result {
        Ok(()) => {
            rescan();
            announce();
            Outcome::ok()
        }
        Err(e) => Outcome::failed(if e.to_string().is_empty() {
            "Could not delete it.".to_string()
        } else {
            e.to_string()
        }),
    }
}

// ─── Running one ─────────────────────────────────────────────────────────────

/// A model that hangs must not hang the dictation with it.
const TRANSCRIBE_TIMEOUT_MS: u64 = 120_000;

/// `-t`: one thread per core, minus one for the rest of the machine, and never
/// more than eight — whisper.cpp stops getting faster and starts fighting the
/// recorder for the CPU it is still capturing on.
fn threads_for(cores: u32) -> u32 {
    cores.saturating_sub(1).clamp(1, 8)
}

/// `auto` is whisper's own word for it. `sr-en` is our name for "he switches
/// between Serbian and English mid-sentence", which is exactly what whisper's
/// language detection is for.
fn whisper_lang(lang: &str) -> &str {
    if lang == crate::langs::AUTO {
        "auto"
    } else {
        // Our codes are ISO's; whisper spells Javanese `jw`.
        crate::langs::whisper_code(lang)
    }
}

/// whisper.cpp still prints its banner on stdout in some builds; the transcript
/// is the part that is not a bracketed log line.
fn clean_transcript(out: &str) -> String {
    out.split('\n')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('[') && !l.starts_with("whisper_"))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// Transcribe a 16 kHz mono WAV with the installed engine and model. The
/// recorder already produces exactly that format, which is the one whisper.cpp
/// wants, so nothing is resampled on the way in.
///
/// Everything here is a child process and a file on disk — no terminal is ever
/// shown, and nothing leaves the machine.
///
/// DIVERGENCE: the Electron function took the WAV as base64 and wrote its own
/// temporary file, removing it in a `finally`. This one is handed a path. The
/// caller therefore owns the file and its removal — the base64 decode moved up
/// to the bridge, which is where the renderer's bytes already arrive.
pub fn transcribe_local(
    model_id: &str,
    wav_path: &Path,
    lang: &str,
    hints: &LocalHints,
) -> Result<String, String> {
    // Parakeet and Cohere run on their own engine, with their own files.
    if let Some(s) = sherpa::entry(model_id) {
        return sherpa::transcribe(s, wav_path, lang, &hints.vocabulary);
    }

    // OURS FIRST, then somebody else's.
    //
    // The fallback runs an executable found by scanning fixed folders under the
    // profile (see `scan`), which the Electron build did too and on purpose —
    // "somebody else's copy counts. It is the same file, and downloading it a
    // second time is a gigabyte nobody needs." It is kept for parity, and it is
    // worth being clear-eyed about: those folders are writable by anything
    // running as this user, so a program that could plant a whisper-cli.exe
    // there could already run code as this user anyway. What it must not be is
    // INVISIBLE — so the path is logged every time it is not our own copy.
    let ours = find_engine_exe(&engine_dir());
    let exe = match ours {
        Some(e) => e,
        None => {
            let borrowed = found()
                .engine
                .map(PathBuf::from)
                .ok_or("The local engine is not installed yet — install it in Settings.")?;
            crate::logline(&format!(
                "[models] using a whisper engine found on this machine: {}",
                borrowed.display()
            ));
            borrowed
        }
    };

    // A catalogue model or one found on the computer under its own name; either
    // way `model_path` says where it is, or that it is nowhere.
    let chosen = model_path(model_id)
        .ok_or_else(|| format!("{} is not on this computer.", model_name(model_id)))?;

    let forced = catalogue_entry(model_id).and_then(|m| m.mixed_as);
    let vad = vad_model_path().filter(|_| !VAD_REFUSED.load(Ordering::Relaxed));
    let args = whisper_args(
        &chosen,
        wav_path,
        whisper_lang_for(lang, forced),
        threads_for(sys::cpu_cores()),
        hints.prompt.as_deref(),
        vad.as_deref(),
    );

    let text = match run_engine(&exe, &args, None, "whisper") {
        Ok(t) => t,
        // An engine too old for the voice detector refuses the flag outright.
        // Run again without it, and stop asking for the rest of this session —
        // paying for every sentence twice is worse than no detector.
        Err(e) if vad.is_some() => {
            crate::logline(&format!(
                "[models] whisper refused the voice detector ({e}); running without it"
            ));
            VAD_REFUSED.store(true, Ordering::Relaxed);
            let plain = whisper_args(
                &chosen,
                wav_path,
                whisper_lang_for(lang, forced),
                threads_for(sys::cpu_cores()),
                hints.prompt.as_deref(),
                None,
            );
            run_engine(&exe, &plain, None, "whisper")?
        }
        Err(e) => return Err(e),
    };
    Ok(clean_transcript(&text))
}

/// What a local model is told besides the audio. The cloud models have had
/// both since the beginning; under whisper.cpp the vocabulary used to stop at
/// the network's edge, so the names a person typed in for the model to get
/// right were simply never shown to the model on their own computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalHints {
    /// The biasing prompt — vocabulary and the tail of the session — exactly
    /// as the hosted models receive it (`transcribe::build_prompt`).
    pub prompt: Option<String>,
    /// The vocabulary on its own, one term per entry, for engines that take a
    /// list of words to listen for rather than a prompt.
    pub vocabulary: String,
}

/// The language whisper is run in. A model trained on one language says so
/// through `forced`, and in the mixed mode that language is used instead of
/// detection; an explicit choice is always respected.
fn whisper_lang_for<'a>(lang: &'a str, forced: Option<&'a str>) -> &'a str {
    match (lang, forced) {
        ("sr-en", Some(f)) => f,
        _ => whisper_lang(lang),
    }
}

/// The whole command line for one sentence. Pulled out so the flags can be
/// tested without an engine.
fn whisper_args(
    model: &Path,
    wav: &Path,
    lang: &str,
    threads: u32,
    prompt: Option<&str>,
    vad_model: Option<&Path>,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "-m".into(),
        model.as_os_str().to_os_string(),
        "-f".into(),
        wav.as_os_str().to_os_string(),
        "-l".into(),
        lang.into(),
        "-nt".into(), // no timestamps: we want a sentence
        "-np".into(), // no progress chatter on stdout
        "-t".into(),
        threads.to_string().into(),
    ];
    if let Some(p) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
        // The same "text that came before this audio" the hosted models get:
        // the person's names and jargon, spelled the way they want them.
        args.push("--prompt".into());
        args.push(p.into());
    }
    if let Some(v) = vad_model {
        // Silero cuts the silence off before whisper sees it. Whisper on room
        // tone is where "Hvala na gledanju" comes from.
        args.push("--vad".into());
        args.push("--vad-model".into());
        args.push(v.as_os_str().to_os_string());
    }
    args
}

// ─── The voice detector ──────────────────────────────────────────────────────
// Silero VAD in whisper.cpp's own format, from whisper.cpp's own repository.
// 885 KB, fetched with the engine and kept in the engine folder, under a name
// that does NOT look like `ggml-*.bin` — the model walk would otherwise list it
// as a whisper model that is not one.

const VAD_URL: &str = "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin";
const VAD_BYTES: u64 = 885_098;
const VAD_FILE: &str = "silero-vad-v5.1.2.bin";

/// Set once an engine has refused `--vad`; cleared only by a restart.
static VAD_REFUSED: AtomicBool = AtomicBool::new(false);

fn vad_model_path() -> Option<PathBuf> {
    let p = engine_dir().join(VAD_FILE);
    match std::fs::metadata(&p) {
        Ok(m) if m.len() == VAD_BYTES => Some(p),
        _ => None,
    }
}

/// Fetch the detector into the engine folder. Its progress is not shown: it is
/// a second of download inside the engine's own.
fn fetch_vad_model() -> Result<(), String> {
    let dir = engine_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(VAD_FILE);
    let part = part_of(&dest);
    let id = "__engine_vad__";
    let res = fetch_to(VAD_URL, &part, id, VAD_BYTES);
    aborts().lock().unwrap().remove(id);
    downloads().lock().unwrap().remove(id);
    if let Err(e) = res {
        let _ = rm_force(&part);
        return Err(e);
    }
    let size = std::fs::metadata(&part).map_err(|e| e.to_string())?.len();
    if size != VAD_BYTES {
        let _ = rm_force(&part);
        return Err(format!("the detector arrived the wrong size ({size} bytes)"));
    }
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())
}

/// Copies of the engine installed before the detector existed get it once,
/// quietly, in the background at start.
fn ensure_vad_model() {
    if find_engine_exe(&engine_dir()).is_some() && vad_model_path().is_none() {
        if let Err(e) = fetch_vad_model() {
            crate::logline(&format!("[model] voice detector not fetched: {e}"));
        }
    }
}

/// Run one engine over one file, with a watchdog. `label` names the engine in
/// the sentence a failure turns into; `cwd` is where it runs, for an engine
/// that is handed relative paths.
fn run_engine(
    exe: &Path,
    args: &[std::ffi::OsString],
    cwd: Option<&Path>,
    label: &str,
) -> Result<String, String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        // `windowsHide: true`. Without it a console window appears behind
        // whatever the person is dictating into, once per sentence.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Both pipes are drained on their own threads. A whisper run that fills the
    // stderr pipe while nobody is reading it blocks forever, and the timeout
    // below would be the only thing that ever ended it.
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || drain(&mut out_pipe));
    let err_reader = std::thread::spawn(move || drain(&mut err_pipe));

    // The Electron version set a 120-second timer and had to clear it on the way
    // out — every ordinary transcription used to leave a live two-minute timer
    // holding a reference to a process that had already finished. Here the
    // watchdog IS the wait, so there is nothing left behind to clear.
    let deadline = Instant::now() + Duration::from_millis(TRANSCRIBE_TIMEOUT_MS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break child.wait().map_err(|e| e.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();

    if !status.success() {
        // The last line of stderr is where whisper.cpp puts the thing that went
        // wrong; everything above it is the banner.
        let last = err.trim().split('\n').next_back().unwrap_or("");
        if !last.is_empty() {
            return Err(last.to_string());
        }
        // A killed process reports the code Windows terminated it with, where
        // Node reported `null` and a signal name. Same sentence, different
        // number.
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "null".into());
        return Err(format!("{label} exited {code}"));
    }
    Ok(out)
}

fn drain(pipe: &mut Option<impl Read>) -> String {
    let Some(p) = pipe.as_mut() else { return String::new() };
    let mut buf = Vec::new();
    if p.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).to_string()
}

// ─── Windows ─────────────────────────────────────────────────────────────────

#[cfg(windows)]
mod sys {
    use std::path::Path;

    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    use windows::Win32::System::SystemInformation::{
        GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
    };

    /// `os.type()`.
    pub fn os_type() -> &'static str {
        "Windows_NT"
    }

    /// `os.freemem()`.
    pub fn free_memory() -> u64 {
        memory().map(|m| m.ullAvailPhys).unwrap_or(0)
    }

    /// `os.totalmem()`. This is the number the whole honesty of the panel rests
    /// on: `min_ram_gb` is compared against it, and a 1.5 GB model on a machine
    /// with 8 GB is offered as something it cannot keep if this lies.
    pub fn total_memory() -> u64 {
        memory().map(|m| m.ullTotalPhys).unwrap_or(0)
    }

    fn memory() -> Option<MEMORYSTATUSEX> {
        // dwLength is not decoration: GlobalMemoryStatusEx fails outright if the
        // caller does not stamp the size of the struct it is handing over.
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut status).ok()? };
        Some(status)
    }

    /// `os.cpus().length` — logical processors, which is what whisper's `-t`
    /// wants.
    pub fn cpu_cores() -> u32 {
        let mut info = SYSTEM_INFO::default();
        unsafe { GetSystemInfo(&mut info) };
        info.dwNumberOfProcessors
    }

    /// `os.cpus()[0].model.trim()`.
    ///
    /// Read from the same registry value libuv reads on Windows, so the string
    /// is byte-for-byte the one Node handed the panel — there is no Win32 call
    /// that returns a CPU brand string, and CPUID would give a differently
    /// spaced one.
    pub fn cpu_name() -> String {
        let name = with_key(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            |k| read_string(k, "ProcessorNameString"),
        )
        .flatten()
        .unwrap_or_default();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            "unknown".to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// `os.release()` — "10.0.26200", major.minor.build.
    ///
    /// NOT `GetVersionExW`, which lies to a process whose manifest does not
    /// claim the running Windows: it answers 6.2 and the panel would tell
    /// somebody on Windows 11 that they are on Windows 8. The registry is what
    /// the version really is, and it needs no extra library.
    pub fn os_release() -> String {
        const CV: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        with_key(CV, |k| {
            let build = read_string(k, "CurrentBuildNumber").unwrap_or_default();
            match (read_dword(k, "CurrentMajorVersionNumber"), read_dword(k, "CurrentMinorVersionNumber")) {
                (Some(major), Some(minor)) => format!("{major}.{minor}.{build}"),
                // Before Windows 10 the two DWORDs do not exist and the version
                // is a single string like "6.3".
                _ => {
                    let v = read_string(k, "CurrentVersion").unwrap_or_default();
                    if v.is_empty() {
                        String::new()
                    } else {
                        format!("{v}.{build}")
                    }
                }
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "0.0.0".to_string())
    }

    /// `bavail * bsize`, which on Windows is the free space available to THIS
    /// caller rather than the raw free space on the volume.
    ///
    /// The `windows` crate is built here WITHOUT the `Win32_Storage_FileSystem`
    /// feature and this port is not allowed to edit Cargo.toml, so the one call
    /// needed is declared by hand. `raw-dylib` means no import library has to be
    /// found on disk for it.
    /// Every fixed drive, `C:\` first. Removable and network drives are left
    /// alone: a walk over a USB stick or a NAS is a walk over somebody's
    /// patience.
    pub fn fixed_drives() -> Vec<std::path::PathBuf> {
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // DRIVE_FIXED, as winbase.h numbers the drive types.
        const DRIVE_FIXED: u32 = 3;
        let mask = unsafe { GetLogicalDrives() };
        (0..26u32)
            .filter(|i| mask & (1 << i) != 0)
            .filter_map(|i| {
                let letter = (b'A' + i as u8) as char;
                let root = format!("{letter}:\\");
                let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
                let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
                (kind == DRIVE_FIXED).then(|| std::path::PathBuf::from(root))
            })
            .collect()
    }

    pub fn free_bytes(dir: &Path) -> Option<u64> {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "kernel32", kind = "raw-dylib")]
        extern "system" {
            fn GetDiskFreeSpaceExW(
                directory: *const u16,
                free_to_caller: *mut u64,
                total: *mut u64,
                total_free: *mut u64,
            ) -> i32;
        }

        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok == 0 {
            return None;
        }
        Some(avail)
    }

    /// Open one HKLM subkey for reading, hand it to `f`, and close it whatever
    /// `f` did.
    fn with_key<T>(sub: &str, f: impl FnOnce(HKEY) -> T) -> Option<T> {
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(sub), Some(0), KEY_READ, &mut key)
                .is_err()
            {
                return None;
            }
            let out = f(key);
            let _ = RegCloseKey(key);
            Some(out)
        }
    }

    fn read_string(key: HKEY, value: &str) -> Option<String> {
        unsafe {
            let name = HSTRING::from(value);
            let mut size = 0u32;
            if RegQueryValueExW(key, &name, None, None, None, Some(&mut size)).is_err() || size == 0
            {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if RegQueryValueExW(key, &name, None, None, Some(buf.as_mut_ptr()), Some(&mut size))
                .is_err()
            {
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

    fn read_dword(key: HKEY, value: &str) -> Option<u32> {
        unsafe {
            let name = HSTRING::from(value);
            let mut buf = [0u8; 4];
            let mut size = 4u32;
            if RegQueryValueExW(key, &name, None, None, Some(buf.as_mut_ptr()), Some(&mut size))
                .is_err()
                || size != 4
            {
                return None;
            }
            Some(u32::from_le_bytes(buf))
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use std::path::Path;

    pub fn os_type() -> &'static str {
        match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "Darwin",
            other => other,
        }
    }
    pub fn os_release() -> String {
        "0.0.0".to_string()
    }
    pub fn cpu_name() -> String {
        "unknown".to_string()
    }
    pub fn cpu_cores() -> u32 {
        std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(0)
    }
    pub fn total_memory() -> u64 {
        0
    }
    pub fn free_memory() -> u64 {
        0
    }
    pub fn fixed_drives() -> Vec<std::path::PathBuf> {
        vec![super::home_dir()]
    }

    pub fn free_bytes(_dir: &Path) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> &'static Catalogue {
        catalogue_entry(id).expect("the catalogue must still carry this id")
    }

    #[test]
    fn the_catalogue_is_the_electron_one_byte_for_byte() {
        // The byte counts are what verifies a finished download. A wrong number
        // here rejects a perfectly good model forever.
        let ids: Vec<&str> = CATALOGUE.iter().map(|c| c.id).collect();
        assert_eq!(ids, vec!["base", "small", "medium", "large-v3-turbo", "small-sr", "large-v3-sr"]);

        // The Serbian fine-tunes, by the byte counts the repository lists.
        assert_eq!(entry("small-sr").file, "ggml-whisper-small-sr-q5_0.bin");
        assert_eq!(entry("small-sr").bytes, 175_209_680);
        assert_eq!(entry("large-v3-sr").file, "ggml-large-v3-sr-q5_0.bin");
        assert_eq!(entry("large-v3-sr").bytes, 1_081_140_203);
        assert_eq!(entry("large-v3-sr").mixed_as, Some("sr"));
        assert_eq!(entry("large-v3-turbo").mixed_as, None);

        assert_eq!(entry("base").file, "ggml-base.bin");
        assert_eq!(entry("base").bytes, 147_951_465);
        assert_eq!(entry("base").min_ram_gb, 4);

        assert_eq!(entry("small").file, "ggml-small.bin");
        assert_eq!(entry("small").bytes, 487_601_967);
        assert_eq!(entry("small").min_ram_gb, 8);

        assert_eq!(entry("medium").file, "ggml-medium.bin");
        assert_eq!(entry("medium").bytes, 1_533_763_059);
        assert_eq!(entry("medium").min_ram_gb, 16);

        assert_eq!(entry("large-v3-turbo").file, "ggml-large-v3-turbo.bin");
        assert_eq!(entry("large-v3-turbo").bytes, 1_624_555_275);
        assert_eq!(entry("large-v3-turbo").min_ram_gb, 16);
    }

    #[test]
    fn every_model_comes_from_a_pinned_hugging_face_repo() {
        // The URLs are written out in full because Rust cannot template a const
        // string; this is the check the constants would otherwise be.
        for c in CATALOGUE {
            let repo = if c.mixed_as == Some("sr") { HF_SERBIAN } else { HF };
            assert_eq!(c.url, format!("{repo}/{}", c.file), "{}", c.id);
        }
    }

    #[test]
    fn a_serbian_model_runs_as_serbian_in_the_mixed_mode_only() {
        assert_eq!(whisper_lang_for("sr-en", Some("sr")), "sr");
        assert_eq!(whisper_lang_for("sr-en", None), "auto");
        // An explicit choice is respected whatever the model.
        assert_eq!(whisper_lang_for("en", Some("sr")), "en");
        assert_eq!(whisper_lang_for("sr", None), "sr");
    }

    #[test]
    fn the_word_list_and_the_voice_detector_reach_whisper_when_there_are_any() {
        let s = |v: Vec<std::ffi::OsString>| -> Vec<String> {
            v.into_iter().map(|a| a.to_string_lossy().to_string()).collect()
        };
        let plain = s(whisper_args(Path::new("m.bin"), Path::new("a.wav"), "sr", 4, None, None));
        assert_eq!(plain, ["-m", "m.bin", "-f", "a.wav", "-l", "sr", "-nt", "-np", "-t", "4"]);

        let blank = s(whisper_args(Path::new("m.bin"), Path::new("a.wav"), "sr", 4, Some("  "), None));
        assert!(!blank.contains(&"--prompt".to_string()), "an empty prompt is not sent");

        let full = s(whisper_args(
            Path::new("m.bin"),
            Path::new("a.wav"),
            "auto",
            4,
            Some("SpaleVoice, Kubernetes"),
            Some(Path::new("vad.bin")),
        ));
        let at = full.iter().position(|a| a == "--prompt").expect("the prompt is passed");
        assert_eq!(full[at + 1], "SpaleVoice, Kubernetes");
        let at = full.iter().position(|a| a == "--vad-model").expect("the detector is passed");
        assert_eq!(full[at + 1], "vad.bin");
        assert!(full.contains(&"--vad".to_string()));
    }

    #[test]
    fn the_engine_comes_from_the_newest_release_that_has_the_windows_build() {
        // whisper.cpp's tagged versions carry no files; the build releases do.
        let releases = json!([
            { "tag_name": "v1.9.5", "draft": false, "prerelease": false, "assets": [] },
            { "tag_name": "b5455", "draft": true, "prerelease": true, "assets": [
                { "name": "whisper-bin-x64.zip", "browser_download_url": "https://x/draft.zip" }
            ] },
            { "tag_name": "b5454", "draft": false, "prerelease": true, "assets": [
                { "name": "whisper-blas-bin-x64.zip", "browser_download_url": "https://x/blas.zip" },
                { "name": "whisper-bin-x64.zip", "browser_download_url": "https://x/b5454.zip" }
            ] },
            { "tag_name": "b5130", "draft": false, "prerelease": true, "assets": [
                { "name": "whisper-bin-x64.zip", "browser_download_url": "https://x/b5130.zip" }
            ] }
        ]);
        assert_eq!(
            newest_engine_asset(&releases),
            Some(("https://x/b5454.zip".to_string(), "b5454".to_string()))
        );
        assert_eq!(newest_engine_asset(&json!([])), None);
        // The single-object shape `/releases/latest` used to answer with.
        let one = json!({ "tag_name": "v1.7.0", "assets": [
            { "name": "whisper-bin-x64.zip", "browser_download_url": "https://x/old.zip" }
        ] });
        assert_eq!(newest_engine_asset(&one), Some(("https://x/old.zip".to_string(), "v1.7.0".to_string())));
    }

    #[test]
    fn the_voice_detector_is_not_named_like_a_model_the_walk_would_list() {
        assert!(!is_model_file(VAD_FILE));
    }

    #[test]
    fn tiny_is_deliberately_not_offered() {
        // It is fast and produces something that reads like a bad phone line;
        // offering it would be offering a disappointment.
        assert!(catalogue_entry("tiny").is_none());
        assert!(catalogue_entry("tiny.en").is_none());
    }

    #[test]
    fn a_file_of_the_right_size_is_installed_and_a_short_one_is_damaged() {
        let m = entry("base");
        let whole = describe(m, Some(m.bytes), None, 32.0, Some(500.0), None);
        assert!(whole.installed);
        assert!(!whole.damaged);

        // A download that died at 90% leaves a plausible-looking file.
        let partial = describe(m, Some(m.bytes - 1), None, 32.0, Some(500.0), None);
        assert!(!partial.installed, "the wrong size is not installed");
        assert!(partial.damaged, "it is offered as a repair rather than a download");
    }

    #[test]
    fn a_model_that_is_nowhere_is_neither_installed_nor_damaged() {
        let m = entry("small");
        let row = describe(m, None, None, 32.0, Some(500.0), None);
        assert!(!row.installed);
        assert!(!row.damaged, "absent is not broken");
        assert!(row.foreign_path.is_none());
    }

    #[test]
    fn somebody_elses_copy_counts_as_installed_and_is_never_called_damaged() {
        let m = entry("medium");
        // Nothing of ours on disk, but a whisper.cpp checkout has it.
        let row = describe(m, None, Some(r"D:\llm\ggml-medium.bin"), 32.0, Some(500.0), None);
        assert!(row.installed);
        assert_eq!(row.foreign_path.as_deref(), Some(r"D:\llm\ggml-medium.bin"));
        assert!(!row.damaged);

        // Even with a half-written file of ours beside it: a file we did not
        // fetch is not ours to call broken, and the whole copy is the one used.
        let both = describe(m, Some(12), Some(r"D:\llm\ggml-medium.bin"), 32.0, Some(500.0), None);
        assert!(!both.damaged, "the foreign copy suppresses the repair offer");
        assert!(both.installed);
    }

    #[test]
    fn our_own_whole_copy_wins_over_a_foreign_one() {
        let m = entry("base");
        // `size === m.bytes ? undefined : ...` — once ours is whole, the other
        // path is not shown at all.
        let row = describe(m, Some(m.bytes), Some(r"D:\llm\ggml-base.bin"), 32.0, Some(500.0), None);
        assert!(row.foreign_path.is_none());
        assert!(row.installed);
    }

    #[test]
    fn enough_ram_is_about_the_machine_not_about_the_file() {
        let medium = entry("medium");
        // 1.5 GB of file, but whisper loads the whole thing and then wants
        // working room: 8 GB is a promise this machine cannot keep.
        assert!(!describe(medium, None, None, 8.0, None, None).enough_ram);
        assert!(describe(medium, None, None, 16.0, None, None).enough_ram);
        // Exactly the minimum passes — `>=`, not `>`.
        assert!(describe(entry("small"), None, None, 8.0, None, None).enough_ram);
        assert!(!describe(entry("small"), None, None, 7.9, None, None).enough_ram);
    }

    #[test]
    fn enough_disk_wants_a_tenth_more_than_the_file() {
        let base = entry("base"); // 147_951_465 bytes ≈ 0.1378 GiB
        let needed = base.bytes as f64 * 1.1 / GIB;
        assert!(describe(base, None, None, 32.0, Some(needed + 0.01), None).enough_disk);
        assert!(!describe(base, None, None, 32.0, Some(needed - 0.01), None).enough_disk);
    }

    #[test]
    fn a_filesystem_that_will_not_say_never_blocks_a_download() {
        // `freeDiskGb === undefined ? true : ...` — a statfs that failed must
        // not turn into "you have no room".
        for m in CATALOGUE {
            assert!(describe(m, None, None, 64.0, None, None).enough_disk, "{}", m.id);
        }
    }

    #[test]
    fn the_engine_row_reports_a_foreign_engine_but_only_when_ours_is_absent() {
        let ours = PathBuf::from(r"C:\Users\x\AppData\Roaming\spalevoice\engine\whisper-cli.exe");

        let nothing = engine_row(None, None, None);
        assert!(!nothing.installed);
        assert!(nothing.foreign_path.is_none());

        let theirs = engine_row(None, Some(r"D:\llm\whisper.cpp\main.exe"), None);
        assert!(theirs.installed);
        assert_eq!(theirs.foreign_path.as_deref(), Some(r"D:\llm\whisper.cpp\main.exe"));

        let mine = engine_row(Some(ours.as_path()), Some(r"D:\llm\whisper.cpp\main.exe"), None);
        assert!(mine.installed);
        assert!(mine.foreign_path.is_none(), "ours wins and theirs is not shown");
    }

    #[test]
    fn the_engine_is_never_damaged_and_never_short_of_room() {
        // It is 8 MB and it is not ours to size-check, so the three questions
        // the models answer are answered flat.
        let row = engine_row(None, None, None);
        assert_eq!(row.id, ENGINE_ID);
        assert_eq!(row.bytes, 8 * 1024 * 1024);
        assert_eq!(row.min_ram_gb, 0);
        assert!(!row.damaged);
        assert!(row.enough_ram);
        assert!(row.enough_disk);
    }

    #[test]
    fn the_serialised_row_uses_the_typescript_key_names() {
        let m = entry("small");
        let row = describe(m, None, None, 4.0, Some(1.0), None);
        let v = serde_json::to_value(&row).expect("a row must serialise");
        assert!(v.get("minRamGb").is_some());
        assert!(v.get("enoughRam").is_some());
        assert!(v.get("enoughDisk").is_some());
        assert_eq!(v.get("state"), Some(&Value::Null), "null, not absent");
        assert!(v.get("foreignPath").is_none(), "undefined is dropped, not sent as null");
        assert!(v.get("min_ram_gb").is_none());
    }

    #[test]
    fn a_download_state_serialises_with_the_names_the_panel_reads() {
        let v = serde_json::to_value(ModelDownloadState {
            percent: 42,
            received_bytes: 10,
            total_bytes: 100,
            unpacking: false,
        })
        .expect("state must serialise");
        assert_eq!(v["percent"], 42);
        assert_eq!(v["receivedBytes"], 10);
        assert_eq!(v["totalBytes"], 100);
    }

    #[test]
    fn a_system_check_without_a_disk_answer_omits_the_key_entirely() {
        let sc = SystemCheck {
            platform: "Windows_NT 10.0.26200".into(),
            arch: "x64".into(),
            cpu_name: "unknown".into(),
            cpu_cores: 0,
            total_ram_gb: 0.0,
            free_ram_gb: 0.0,
            free_disk_gb: None,
            models_dir: "C:\\models".into(),
        };
        let v = serde_json::to_value(&sc).expect("a system check must serialise");
        assert!(v.get("freeDiskGb").is_none());
        assert!(v.get("modelsDir").is_some());
        assert!(v.get("cpuCores").is_some());
    }

    #[test]
    fn the_three_magic_headers_are_accepted_and_a_login_page_is_not() {
        assert!(magic_is_a_model(b"ggml"));
        assert!(magic_is_a_model(b"GGUF"));
        assert!(magic_is_a_model(b"lmgg"));
        // A captive-portal login page is also 148 MB of something.
        assert!(!magic_is_a_model(b"<!DO"));
        assert!(!magic_is_a_model(b"<htm"));
        assert!(!magic_is_a_model(&[0, 0, 0, 0]));
        // Case matters: the magic is bytes, not a word.
        assert!(!magic_is_a_model(b"GGML"));
        assert!(!magic_is_a_model(b"gguf"));
    }

    #[test]
    fn a_file_too_short_to_hold_the_magic_is_not_a_model() {
        let path = std::env::temp_dir()
            .join(format!("spalevoice-magic-{}.part", crate::core::now_ms() as u64));
        std::fs::write(&path, b"gg").expect("the temp directory must be writable");
        assert!(!looks_like_a_model(&path));
        std::fs::write(&path, b"ggml-and-then-some").expect("rewrite");
        assert!(looks_like_a_model(&path));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_file_that_is_not_there_is_not_a_model() {
        assert!(!looks_like_a_model(Path::new(
            r"C:\this\path\does\not\exist\ggml-base.bin"
        )));
    }

    #[test]
    fn the_scan_accepts_a_ggml_name_and_nothing_else() {
        assert!(is_model_file("ggml-base.bin"));
        assert!(is_model_file("ggml-large-v3-turbo.bin"));
        assert!(is_model_file("GGML-Small.BIN"), "the walk is case-insensitive");
        // `.+` needs at least one character between the prefix and the suffix.
        assert!(!is_model_file("ggml-.bin"));
        assert!(!is_model_file("ggml-base.bin.part"), "a half-written file is not a model");
        assert!(!is_model_file("model.bin"));
        assert!(!is_model_file("ggml-base.gguf"));
    }

    /// The rule that lets the whole-computer walk say "engine" about a file
    /// called main.exe: only beside whisper's own libraries or under a folder
    /// named after whisper. whisper-cli.exe needs no company.
    #[test]
    fn main_exe_is_the_engine_only_in_whispers_company() {
        let base = std::env::temp_dir().join(format!("sv-engine-here-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lonely = base.join("homework");
        std::fs::create_dir_all(&lonely).expect("mkdir");
        std::fs::write(lonely.join("main.exe"), b"MZ").expect("write");
        assert!(!engine_here(&lonely.join("main.exe")), "a main.exe on its own is anybody's");

        std::fs::write(lonely.join("ggml-base.dll"), b"MZ").expect("write");
        assert!(engine_here(&lonely.join("main.exe")), "beside a ggml library it is whisper's");

        let named = base.join("whisper.cpp").join("build").join("bin");
        std::fs::create_dir_all(&named).expect("mkdir");
        std::fs::write(named.join("main.exe"), b"MZ").expect("write");
        assert!(engine_here(&named.join("main.exe")), "under a whisper folder it is whisper's");

        std::fs::write(lonely.join("whisper-cli.exe"), b"MZ").expect("write");
        assert!(engine_here(&lonely.join("whisper-cli.exe")), "whisper-cli.exe is its own proof");
        assert!(!engine_here(&lonely.join("ggml-base.dll")), "a library is not the engine");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_walk_skips_the_system_and_caches_but_not_a_build_folder() {
        let base = std::env::temp_dir().join(format!("sv-deep-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("target")).expect("mkdir");
        assert!(deep_skip(&base.join("Windows"), "windows"));
        assert!(deep_skip(&base.join("node_modules"), "node_modules"));
        assert!(deep_skip(&base.join("$Recycle.Bin"), "$recycle.bin"));
        assert!(!deep_skip(&base.join("build"), "build"), "whisper.cpp is built in one");
        assert!(!deep_skip(&base.join("target"), "target"), "a plain folder called target is walked");
        std::fs::write(base.join("target").join("CACHEDIR.TAG"), b"Signature: 8a477f597d28d172789f06886806bc55")
            .expect("write");
        assert!(deep_skip(&base.join("target"), "target"), "a cargo target dir marks itself a cache");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A header as the file holds it: the magic, then eleven i32s.
    fn header_bytes(h: [i32; 11]) -> Vec<u8> {
        let mut v = WHISPER_MAGIC.to_vec();
        for n in h {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v
    }

    // The four whisper files on this machine, as `od` read them on 2026-08-29:
    // n_vocab, n_audio_ctx, n_audio_state, n_audio_head, n_audio_layer,
    // n_text_ctx, n_text_state, n_text_head, n_text_layer, n_mels, ftype.
    const BASE: [i32; 11] = [51865, 1500, 512, 8, 6, 448, 512, 8, 6, 80, 1];
    const TURBO_Q5: [i32; 11] = [51866, 1500, 1280, 20, 32, 448, 1280, 20, 4, 128, 2008];
    const LARGE_V3: [i32; 11] = [51866, 1500, 1280, 20, 32, 448, 1280, 20, 32, 128, 1];
    const MEDIUM_EN: [i32; 11] = [51864, 1500, 1024, 16, 24, 448, 1024, 16, 24, 80, 1];

    fn kind(h: [i32; 11]) -> Kind {
        Kind::of(&WhisperHeader::parse(&header_bytes(h)).expect("a whisper header"))
            .expect("a known size")
    }

    #[test]
    fn a_model_is_named_from_its_header_not_its_file_name() {
        assert_eq!(kind(BASE).name(), "Whisper Base");
        assert_eq!(kind(TURBO_Q5).name(), "Whisper Large v3 Turbo · q5_0");
        assert_eq!(kind(LARGE_V3).name(), "Whisper Large v3");
        assert_eq!(kind(MEDIUM_EN).name(), "Whisper Medium (English only)");
        assert_eq!(kind(TURBO_Q5).min_ram_gb(), 8, "a quantised large fits in half the room");
        assert_eq!(kind(LARGE_V3).min_ram_gb(), 16);
        assert_eq!(kind(BASE).min_ram_gb(), entry("base").min_ram_gb);
        assert!(kind(MEDIUM_EN).note().contains("English only"), "the one thing a Serbian speaker must be told");
        assert!(!kind(LARGE_V3).note().contains("English only"));
    }

    #[test]
    fn a_llama_weight_and_a_short_file_are_not_whisper() {
        assert!(WhisperHeader::parse(b"lmgg").is_none(), "too short to hold a header");
        let mut llama = b"ggjt".to_vec();
        llama.extend_from_slice(&[0u8; 44]);
        assert!(WhisperHeader::parse(&llama).is_none(), "llama's magic is not whisper's");
        assert_eq!(judge_bytes(None, 5_000_000_000), Judged::NotWhisper);
        // Whisper's magic on nonsense numbers is refused too.
        let mut junk = WHISPER_MAGIC.to_vec();
        junk.extend_from_slice(&[0xFFu8; 44]);
        assert!(WhisperHeader::parse(&junk).is_none());
    }

    #[test]
    fn a_download_that_died_is_incomplete_whatever_its_header_says() {
        // D:\projekti\_subcut_tools\models\ggml-base.bin: a perfect header on
        // 2.7 MB, which the panel used to offer as "already on this computer".
        let base = WhisperHeader::parse(&header_bytes(BASE));
        assert!(matches!(judge_bytes(base, 2_815_082), Judged::Incomplete { bytes: 2_815_082, .. }));
        assert!(matches!(judge_bytes(base, entry("base").bytes), Judged::Whisper { .. }));
        // The published sizes on this machine are all whole.
        let turbo = WhisperHeader::parse(&header_bytes(TURBO_Q5));
        assert!(matches!(judge_bytes(turbo, 574_041_195), Judged::Whisper { .. }));
        let large = WhisperHeader::parse(&header_bytes(LARGE_V3));
        assert!(matches!(judge_bytes(large, 3_095_033_483), Judged::Whisper { .. }));
        let medium = WhisperHeader::parse(&header_bytes(MEDIUM_EN));
        assert!(matches!(judge_bytes(medium, 1_533_774_781), Judged::Whisper { .. }));
    }

    #[test]
    fn a_found_model_is_selected_by_its_file_name_and_found_again_by_it() {
        assert_eq!(found_model_id("ggml-large-v3-turbo-q5_0.bin"), "large-v3-turbo-q5_0");
        assert_eq!(found_model_id("GGML-Medium.EN.BIN"), "medium.en");
        assert_eq!(found_model_id("ggml-base.bin"), "base", "the same id the catalogue uses");
        // `model_path` turns the id back into the basename the walk keyed by.
        assert_eq!(format!("ggml-{}.bin", found_model_id("ggml-large-v3.bin")), "ggml-large-v3.bin");
    }

    #[test]
    fn the_repository_listing_gives_size_and_sha_per_file() {
        let tree = json!([
            { "type": "file", "path": "ggml-base.bin", "size": 134, "lfs": { "oid": "abc", "size": 147951465 } },
            { "type": "file", "path": "README.md", "size": 120 },
            { "type": "directory", "path": "models" }
        ]);
        let files = parse_tree(&tree);
        assert_eq!(
            files.get("ggml-base.bin"),
            Some(&Remote { bytes: 147_951_465, sha256: Some("abc".into()) }),
            "the LFS size is the file's size; the git blob size is the pointer's"
        );
        assert_eq!(files.get("README.md"), Some(&Remote { bytes: 120, sha256: None }));
        assert!(files.get("models").is_none());
    }

    #[test]
    fn only_our_copies_are_updated_and_only_when_the_repository_moved() {
        let base = entry("base");
        let remote = |sha: &str, bytes: u64| {
            let mut r = BTreeMap::new();
            r.insert(base.file.to_string(), Remote { bytes, sha256: Some(sha.into()) });
            r
        };
        let ours = |bytes: u64| {
            let mut o = BTreeMap::new();
            o.insert(base.file.to_string(), bytes);
            o
        };
        let recorded = |sha: &str, bytes: u64| {
            let mut m = Manifest::default();
            m.files.insert(base.file.to_string(), Record { bytes, sha256: Some(sha.into()), at: 1.0 });
            m
        };
        let ids = |v: Vec<&Catalogue>| v.iter().map(|m| m.id).collect::<Vec<_>>();

        // Not in our folder: never a candidate, however far the repository moved.
        assert!(outdated_among(&BTreeMap::new(), &remote("new", 1), &Manifest::default()).is_empty());
        // Ours, written down, same sha: current.
        assert!(outdated_among(&ours(base.bytes), &remote("same", base.bytes), &recorded("same", base.bytes)).is_empty());
        // Ours, written down, the repository's sha changed: old — even at the same size.
        assert_eq!(ids(outdated_among(&ours(base.bytes), &remote("new", base.bytes), &recorded("old", base.bytes))), vec!["base"]);
        // Ours from before anything was written down: the repository's size means the repository's file.
        assert!(outdated_among(&ours(base.bytes), &remote("x", base.bytes), &Manifest::default()).is_empty());
        assert_eq!(ids(outdated_among(&ours(base.bytes), &remote("x", base.bytes + 7), &Manifest::default())), vec!["base"]);
        // A listing that does not know the size says nothing.
        assert!(outdated_among(&ours(base.bytes), &remote("x", 0), &Manifest::default()).is_empty());
    }

    #[test]
    fn a_quantised_copy_stands_in_for_its_catalogue_row_but_an_english_only_one_never_does() {
        assert!(stands_in_for(&kind(TURBO_Q5), entry("large-v3-turbo")), "the same model, quantised");
        assert!(!stands_in_for(&kind(LARGE_V3), entry("large-v3-turbo")), "large-v3 is not the turbo");
        assert!(!stands_in_for(&kind(MEDIUM_EN), entry("medium")), "English-only cannot do what the row promises");
        assert!(stands_in_for(&kind(BASE), entry("base")));
        assert!(!stands_in_for(&kind(BASE), entry("small")));
    }

    #[test]
    fn the_walk_finds_a_model_deep_down_and_an_engine_beside_its_library_but_not_in_a_cache() {
        let base = std::env::temp_dir().join(format!("sv-deep-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let deep_dir = base.join("a").join("b").join("c").join("d").join("models");
        std::fs::create_dir_all(&deep_dir).expect("mkdir");
        std::fs::write(deep_dir.join("GGML-Small.bin"), b"x").expect("write");
        let cache = base.join("node_modules").join("x");
        std::fs::create_dir_all(&cache).expect("mkdir");
        std::fs::write(cache.join("ggml-tiny.bin"), b"x").expect("write");
        let bin = base.join("whisper.cpp").join("build").join("bin");
        std::fs::create_dir_all(&bin).expect("mkdir");
        std::fs::write(bin.join("main.exe"), b"MZ").expect("write");
        std::fs::write(bin.join("whisper.dll"), b"MZ").expect("write");

        let (found, out_of_time) =
            deep_walk_roots(vec![base.clone()], crate::core::now_ms() + 60_000.0);
        assert!(!out_of_time);
        assert_eq!(
            found.models.get("ggml-small.bin").map(PathBuf::from),
            Some(deep_dir.join("GGML-Small.bin")),
            "keyed by the lower-cased name, found five levels down"
        );
        assert!(found.models.get("ggml-tiny.bin").is_none(), "node_modules is never entered");
        assert_eq!(found.engine.as_deref().map(PathBuf::from), Some(bin.join("main.exe")));

        // A deadline already gone: nothing is read, and the walk says so.
        let (nothing, out_of_time) = deep_walk_roots(vec![base.clone()], 0.0);
        assert!(out_of_time);
        assert!(nothing.models.is_empty());

        // The walk put its finds on the live panel state; take them off again
        // so no other test sees a model in a temp folder.
        let prefix = base.display().to_string();
        {
            let mut d = deep().lock().unwrap();
            if let Some(f) = d.found.as_mut() {
                f.models.retain(|_, p| !p.starts_with(&prefix));
                if f.engine.as_deref().map_or(false, |e| e.starts_with(&prefix)) {
                    f.engine = None;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `cargo test --offline the_whole_computer -- --ignored --nocapture`:
    /// the real walk over the real drives, timed. Writes nothing down.
    #[test]
    #[ignore]
    fn the_whole_computer_walk_timed() {
        let roots: Vec<PathBuf> = (b'C'..=b'Z')
            .map(|l| PathBuf::from(format!("{}:\\", l as char)))
            .filter(|p| p.is_dir())
            .collect();
        DEEP_FOLDERS.store(0, Ordering::Relaxed);
        let t0 = crate::core::now_ms();
        let (found, out_of_time) = deep_walk_roots(roots.clone(), t0 + DEEP_BUDGET_MS);
        let secs = (crate::core::now_ms() - t0) / 1000.0;
        println!(
            "walked {:?}: {} folders in {secs:.1} s on {DEEP_THREADS} threads, out of time: {out_of_time}",
            roots,
            DEEP_FOLDERS.load(Ordering::Relaxed)
        );
        for (k, p) in &found.models {
            println!("  {k}: {p} → {:?}", judge(Path::new(p)));
        }
        println!("  engine: {:?}", found.engine);
        assert!(!found.models.is_empty());
    }

    /// `cargo test --offline the_panel_as_it_would_be_drawn -- --ignored --nocapture`:
    /// the rows this machine would get, from the real disk and the real index.
    #[test]
    #[ignore]
    fn the_panel_as_it_would_be_drawn() {
        for r in list_models() {
            println!(
                "{:<36} {:>8}  installed={:<5} foreign={:?}\n    {}",
                r.name,
                human_size(r.bytes),
                r.installed,
                r.foreign_path,
                r.note
            );
        }
        println!("{}", serde_json::to_string_pretty(&scan_status()).unwrap_or_default());
    }

    #[test]
    fn the_engine_is_either_of_the_two_names_it_has_ever_had() {
        // main.exe before whisper.cpp v1.7, whisper-cli.exe after.
        assert!(is_engine_exe("main.exe"));
        assert!(is_engine_exe("whisper-cli.exe"));
        assert!(is_engine_exe("Whisper-CLI.EXE"));
        assert!(!is_engine_exe("whisper.exe"));
        assert!(!is_engine_exe("whisper-cli"));
        assert!(!is_engine_exe("main.exe.bak"));
    }

    #[test]
    fn the_scan_is_bounded_by_the_depth_and_the_budget_that_keep_the_panel_alive() {
        // Walking a whole drive to be thorough would freeze the window.
        assert_eq!(SCAN_DEPTH, 2);
        assert_eq!(SCAN_BUDGET_MS, 1200.0);
        assert_eq!(SCAN_TTL_MS, 300_000.0);
    }

    #[test]
    fn a_relative_scan_root_from_an_empty_localappdata_is_dropped() {
        // `path.join('', 'whisper.cpp')` is "whisper.cpp", and existsSync would
        // then answer about the working directory instead of a real folder.
        let roots = scan_roots();
        assert!(!roots.iter().any(|r| r.as_path() == Path::new("whisper.cpp")));
        // And nothing that is not really there — the walk is given only roots
        // that exist, so a missing D:\llm costs nothing.
        assert!(roots.iter().all(|r| r.exists()));
    }

    #[test]
    fn the_half_written_file_is_never_the_model_name() {
        let p = part_of(Path::new(r"C:\x\models\ggml-small.bin"));
        assert!(p.to_string_lossy().ends_with("ggml-small.bin.part"));
        assert_ne!(p, PathBuf::from(r"C:\x\models\ggml-small.bin"));
        // And the walk will not pick it up as a model.
        assert!(!is_model_file("ggml-small.bin.part"));
    }

    #[test]
    fn a_cancelled_download_says_so_rather_than_naming_the_plumbing() {
        assert_eq!(message_for("cancelled"), "Download cancelled.");
        assert_eq!(message_for(""), "The download failed.");
        assert_eq!(
            message_for("The download server answered 503."),
            "The download server answered 503."
        );
    }

    #[test]
    fn the_thread_count_leaves_one_core_for_the_rest_of_the_machine() {
        assert_eq!(threads_for(4), 3);
        assert_eq!(threads_for(9), 8);
        // Never more than eight, however many cores there are.
        assert_eq!(threads_for(32), 8);
        // And never zero, however few — including a machine that would not say.
        assert_eq!(threads_for(1), 1);
        assert_eq!(threads_for(0), 1);
    }

    #[test]
    fn the_mixed_language_mode_becomes_whispers_own_word_for_it() {
        assert_eq!(whisper_lang("sr-en"), "auto");
        assert_eq!(whisper_lang("sr"), "sr");
        assert_eq!(whisper_lang("en"), "en");
        assert_eq!(whisper_lang("auto"), "auto");
    }

    #[test]
    fn the_banner_is_stripped_and_the_sentence_survives() {
        let raw = "whisper_init_from_file_with_params_no_state: loading model\n\
                   whisper_model_load: n_vocab = 51865\n\
                   [00:00:00.000 --> 00:00:03.000]   Ovo je test.\n\
                   \n\
                   Ovo je test.\n";
        assert_eq!(clean_transcript(raw), "Ovo je test.");
    }

    #[test]
    fn several_transcript_lines_are_joined_into_one_sentence() {
        // `-nt` means whisper prints the text without timestamps, sometimes
        // across several lines; the renderer wants one string.
        assert_eq!(clean_transcript(" Zdravo. \n Kako si? \n"), "Zdravo. Kako si?");
        assert_eq!(clean_transcript(""), "");
        assert_eq!(clean_transcript("\n\n\n"), "");
        // A line that merely CONTAINS a bracket is kept; only a log line starts
        // with one.
        assert_eq!(clean_transcript("Zovi me [Spale].\n"), "Zovi me [Spale].");
    }

    #[test]
    fn gibibytes_are_rounded_the_way_math_round_rounded_them() {
        assert_eq!(gb(0), 0.0);
        assert_eq!(gb(1024 * 1024 * 1024), 1.0);
        // 8 GiB exactly, and a machine that reports slightly less than a round
        // number still reads as the number on the box.
        assert_eq!(gb(8 * 1024 * 1024 * 1024), 8.0);
        assert_eq!(gb(17_054_400_512), 15.9);
    }

    #[test]
    fn the_arch_is_spelled_the_way_node_spelled_it() {
        // The renderer prints this string; "x86_64" would be a new word to it.
        let a = node_arch();
        assert!(
            matches!(a, "x64" | "arm64" | "ia32") || a == std::env::consts::ARCH,
            "unexpected arch spelling: {a}"
        );
        #[cfg(target_arch = "x86_64")]
        assert_eq!(a, "x64");
    }

    #[test]
    fn the_models_live_beside_the_config_not_in_program_files() {
        // No elevation, and an uninstall that leaves them is a reinstall that is
        // instant.
        assert!(models_dir().starts_with(crate::core::user_data_path()));
        assert!(models_dir().ends_with("models"));
        assert!(engine_dir().ends_with("engine"));
    }

    #[test]
    fn the_engine_rides_under_an_id_no_model_could_ever_have() {
        assert_eq!(ENGINE_ID, "__engine__");
        assert!(catalogue_entry(ENGINE_ID).is_none());
        assert_eq!(ENGINE_ASSET, "whisper-bin-x64.zip");
        // The release LIST, never `/releases/latest`: whisper.cpp's latest
        // release carries no files (see `newest_engine_asset`).
        assert!(ENGINE_REPO.contains("/repos/ggml-org/whisper.cpp/releases?"));
        assert!(!ENGINE_REPO.contains("/latest"));
    }

    #[test]
    fn an_unknown_id_is_refused_by_every_call_that_takes_one() {
        assert_eq!(download_model("nope"), Outcome::failed("No such model."));
        assert_eq!(delete_model("nope"), Outcome::failed("No such model."));
        assert!(model_path("nope").is_none());
    }

    #[test]
    fn an_outcome_drops_the_error_key_when_there_is_nothing_wrong() {
        let v = serde_json::to_value(Outcome::ok()).expect("an outcome must serialise");
        assert_eq!(v["ok"], true);
        assert!(v.get("error").is_none());
        let bad = serde_json::to_value(Outcome::failed("No such model."))
            .expect("an outcome must serialise");
        assert_eq!(bad["error"], "No such model.");
    }
}
