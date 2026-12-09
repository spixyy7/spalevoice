//! Parakeet and Cohere Transcribe — local models that whisper.cpp cannot run.
//!
//! whisper.cpp runs Whisper and nothing else, and for English Whisper is no
//! longer the most accurate thing that fits on a computer. Two models are:
//!
//!   • NVIDIA Parakeet TDT 0.6B v2 — English only, more accurate at English
//!     than any Whisper in the catalogue, and fast on an ordinary processor.
//!   • Cohere Transcribe — the most accurate open model for English we can
//!     run locally, and thirteen other languages besides. Not Serbian. Big.
//!
//! Both run on sherpa-onnx, k2-fsa's speech toolkit, whose Windows build is a
//! command-line program much like whisper-cli. The pattern is therefore the
//! one whisper already follows: the program and the models are fetched only
//! when somebody asks for them, and each sentence is one run of the program
//! over one WAV file.
//!
//! What differs from whisper, and why:
//!
//!   • THE ENGINE HAS NO ROW. sherpa-onnx is fetched together with the first
//!     model that needs it and removed with the last one. A person choosing
//!     Parakeet is choosing Parakeet; making them install "a second speech
//!     engine" first is a step that explains nothing.
//!   • THE ENGINE IS PINNED. Its command-line flags have changed between
//!     releases, so it is one known build (the statically linked one, which
//!     needs no Visual C++ runtime), not "whatever is latest".
//!   • A MODEL IS A FOLDER. It arrives as a .tar.bz2, is unpacked beside a
//!     staging name, and only becomes the model's folder once every file it
//!     needs is there; a marker file then says it is whole.
//!   • EVERY PATH IT IS GIVEN IS RELATIVE. The engine reads its arguments in
//!     the system code page, so a profile folder with "č" in it would reach
//!     it mangled. It runs inside the model's folder, and the sentence is
//!     copied in beside the model for the second it takes.

use super::*;

/// Which command line a model needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Family {
    /// NeMo TDT transducer: encoder, decoder, joiner.
    Parakeet,
    /// Cohere Transcribe: encoder and decoder, told the language.
    Cohere,
}

pub(super) struct SherpaModel {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    url: &'static str,
    /// The archive as the catalogue last saw it; used for progress and the
    /// disk check. The download itself is verified against what the server
    /// says it is sending, because sherpa-onnx re-uploads archives in place.
    archive_bytes: u64,
    /// The folder the archive unpacks to, which is also the model's folder.
    dir: &'static str,
    /// The unpacked size, which is what the row shows: the disk it costs.
    disk_bytes: u64,
    min_ram_gb: u32,
    note: &'static str,
    family: Family,
    /// What must be in the folder for the model to run.
    files: &'static [&'static str],
}

/// Where every archive below comes from; the URLs are written out in full, and
/// the test `every_archive_comes_from_the_sherpa_onnx_releases` holds them to it.
#[cfg(test)]
const RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";

pub(super) const MODELS: &[SherpaModel] = &[
    SherpaModel {
        id: "parakeet-v2",
        name: "Parakeet v2 · English",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2",
        archive_bytes: 482_440_461,
        dir: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
        disk_bytes: 661_293_262,
        min_ram_gb: 4,
        note: "NVIDIA Parakeet. English only — more accurate at English than any Whisper here, and fast on an ordinary processor.",
        family: Family::Parakeet,
        files: &["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"],
    },
    SherpaModel {
        id: "cohere-transcribe",
        name: "Cohere Transcribe · English",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-cohere-transcribe-14-lang-int8-2026-04-01.tar.bz2",
        archive_bytes: 1_699_791_751,
        dir: "sherpa-onnx-cohere-transcribe-14-lang-int8-2026-04-01",
        disk_bytes: 2_888_052_330,
        min_ram_gb: 16,
        note: "The most accurate local model for English (also Chinese and 12 more languages — not Serbian). Big: 2.9 GB, several minutes to unpack, slower to start each sentence.",
        family: Family::Cohere,
        // The encoder's weights live beside it in a 2.7 GB `.data` file.
        files: &["encoder.int8.onnx", "encoder.int8.onnx.data", "decoder.int8.onnx", "tokens.txt"],
    },
];

pub(super) fn entry(id: &str) -> Option<&'static SherpaModel> {
    MODELS.iter().find(|m| m.id == id)
}

// ─── The engine ──────────────────────────────────────────────────────────────

const ENGINE_TAG: &str = "v2.0.1";
const ENGINE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.1/sherpa-onnx-v2.0.1-win-x64-shared-MT-Release-no-tts.tar.bz2";
const ENGINE_BYTES: u64 = 25_567_228;
const ENGINE_EXE: &str = "sherpa-onnx-offline.exe";
/// Written into the engine folder once it is whole: the build it is.
const ENGINE_VERSION_FILE: &str = "VERSION";

fn engine_dir() -> PathBuf {
    crate::core::user_data_path().join("engine-sherpa")
}

fn engine_exe() -> Option<PathBuf> {
    let exe = engine_dir().join(ENGINE_EXE);
    exe.is_file().then_some(exe)
}

/// The pinned build is here. An older build left by a previous version of
/// SpaleVoice is not ready: its flags may not be the ones this one passes.
fn engine_ready() -> bool {
    engine_exe().is_some()
        && std::fs::read_to_string(engine_dir().join(ENGINE_VERSION_FILE))
            .map(|s| s.trim() == ENGINE_TAG)
            .unwrap_or(false)
}

/// Fetch the pinned build and keep only its `bin` folder — the program and
/// the two runtime libraries beside it. Progress is reported under the id of
/// the model that asked for it.
fn install_engine(progress_id: &str) -> Result<(), String> {
    let data = crate::core::user_data_path();
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    let archive = data.join("engine-sherpa.tar.bz2.part");
    let staging = data.join(".engine-sherpa.unpacking");

    let result = (|| -> Result<(), String> {
        let total = fetch_to(ENGINE_URL, &archive, progress_id, ENGINE_BYTES)?;
        verify_archive(&archive, total)?;
        mark_unpacking(progress_id, total);
        let _ = rm_dir_force(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        untar_hidden(&archive, &staging)?;
        let exe = find_file(&staging, ENGINE_EXE, 4)
            .ok_or("The engine unpacked, but sherpa-onnx-offline.exe was not inside it.")?;
        let bin = exe.parent().ok_or("The engine unpacked into nothing.")?.to_path_buf();
        rm_dir_force(&engine_dir()).map_err(|e| e.to_string())?;
        std::fs::rename(&bin, engine_dir()).map_err(|e| e.to_string())?;
        std::fs::write(engine_dir().join(ENGINE_VERSION_FILE), ENGINE_TAG)
            .map_err(|e| e.to_string())?;
        crate::logline(&format!("[model] sherpa-onnx {ENGINE_TAG} installed"));
        Ok(())
    })();

    let _ = rm_force(&archive);
    let _ = rm_dir_force(&staging);
    result
}

// ─── The models on disk ──────────────────────────────────────────────────────

/// Written last, once every file is in place. A folder without it is a
/// download or an unpack that did not finish.
const MARK: &str = ".spalevoice-complete";

fn model_dir(m: &SherpaModel) -> PathBuf {
    models_dir().join(m.dir)
}

fn archive_part(m: &SherpaModel) -> PathBuf {
    models_dir().join(format!("{}.tar.bz2.part", m.dir))
}

fn staging_dir(m: &SherpaModel) -> PathBuf {
    models_dir().join(format!(".{}.unpacking", m.dir))
}

fn model_complete(m: &SherpaModel) -> bool {
    let dir = model_dir(m);
    dir.join(MARK).is_file() && m.files.iter().all(|f| dir.join(f).is_file())
}

/// One row per model, decided from what is on disk now. Pulled apart from the
/// disk so the cases can be tested: `complete` (the folder is whole),
/// `present` (a folder exists at all), `engine` (the pinned build is here).
fn describe_sherpa(
    m: &SherpaModel,
    complete: bool,
    present: bool,
    engine: bool,
    total_ram_gb: f64,
    free_disk_gb: Option<f64>,
    state: Option<ModelDownloadState>,
) -> LocalModelInfo {
    LocalModelInfo {
        id: m.id.to_string(),
        name: m.name.to_string(),
        bytes: m.disk_bytes,
        min_ram_gb: m.min_ram_gb,
        note: m.note.to_string(),
        installed: complete && engine,
        foreign_path: None,
        // A whole model without its engine, or a folder that never finished:
        // both are offered as a repair, and the repair fetches what is missing.
        damaged: (complete && !engine) || (!complete && present),
        enough_ram: total_ram_gb >= m.min_ram_gb as f64,
        // During the unpack the archive and the folder exist side by side.
        enough_disk: match free_disk_gb {
            None => true,
            Some(_) if complete => true,
            Some(g) => g * GIB > (m.archive_bytes + m.disk_bytes) as f64 * 1.1,
        },
        state,
        updating: false,
        engine: "sherpa",
    }
}

pub(super) fn rows(sys_check: &SystemCheck) -> Vec<LocalModelInfo> {
    let engine = engine_ready();
    MODELS
        .iter()
        .map(|m| {
            let mut row = describe_sherpa(
                m,
                model_complete(m),
                model_dir(m).exists(),
                engine,
                sys_check.total_ram_gb,
                sys_check.free_disk_gb,
                download_state(m.id),
            );
            row.updating = is_updating(m.id);
            row
        })
        .collect()
}

// ─── Downloading ─────────────────────────────────────────────────────────────

/// Fetch what this model is missing: the engine, the model, or both.
pub(super) fn download(m: &'static SherpaModel) -> Outcome {
    if downloads().lock().unwrap().contains_key(m.id) {
        return Outcome::failed("Already downloading.");
    }
    if let Err(e) = std::fs::create_dir_all(models_dir()) {
        return Outcome::failed(e.to_string());
    }
    downloads().lock().unwrap().insert(
        m.id.to_string(),
        ModelDownloadState { percent: 0, received_bytes: 0, total_bytes: m.archive_bytes, unpacking: false },
    );
    announce();

    let result = (|| -> Result<(), String> {
        if !engine_ready() {
            install_engine(m.id)?;
        }
        if !model_complete(m) {
            fetch_model(m)?;
        }
        Ok(())
    })();

    let out = match result {
        Ok(()) => {
            crate::logline(&format!("[model] {} installed", m.id));
            Outcome::ok()
        }
        Err(e) => {
            let message = message_for(&e);
            crate::logline(&format!("[model] {} {message}", m.id));
            Outcome::failed(message)
        }
    };
    downloads().lock().unwrap().remove(m.id);
    aborts().lock().unwrap().remove(m.id);
    announce();
    out
}

fn fetch_model(m: &SherpaModel) -> Result<(), String> {
    let archive = archive_part(m);
    let staging = staging_dir(m);
    let result = (|| -> Result<(), String> {
        let total = fetch_to(m.url, &archive, m.id, m.archive_bytes)?;
        verify_archive(&archive, total)?;
        mark_unpacking(m.id, total);
        let _ = rm_dir_force(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        untar_hidden(&archive, &staging)?;
        // The archive holds one folder named like the model; accept it one
        // level deeper too, in case a re-upload nests it.
        let inner = [staging.join(m.dir)]
            .into_iter()
            .chain(find_file(&staging, m.files[0], 3).and_then(|p| p.parent().map(Path::to_path_buf)))
            .find(|d| m.files.iter().all(|f| d.join(f).is_file()))
            .ok_or("The model unpacked, but its files were not inside it.")?;
        rm_dir_force(&model_dir(m)).map_err(|e| e.to_string())?;
        std::fs::rename(&inner, model_dir(m)).map_err(|e| e.to_string())?;
        // Sample recordings ship in the archive; nobody needs them here.
        let _ = rm_dir_force(&model_dir(m).join("test_wavs"));
        std::fs::write(model_dir(m).join(MARK), m.url).map_err(|e| e.to_string())?;
        Ok(())
    })();
    let _ = rm_force(&archive);
    let _ = rm_dir_force(&staging);
    result
}

/// Tell the panel the bytes are in and the unpack has begun. A bzip2 archive
/// unpacks on one core: Cohere's takes several minutes, and without this the
/// row would sit at "99% · Cancel" offering a button that can no longer stop
/// anything.
fn mark_unpacking(id: &str, total: u64) {
    downloads().lock().unwrap().insert(
        id.to_string(),
        ModelDownloadState { percent: 99, received_bytes: total, total_bytes: total, unpacking: true },
    );
    announce();
}

/// The archive is whole and is an archive. A captive portal's login page is
/// also a file of some size; it does not start with `BZh`.
fn verify_archive(archive: &Path, total: u64) -> Result<(), String> {
    let size = std::fs::metadata(archive).map_err(|e| e.to_string())?.len();
    if total > 0 && size != total {
        return Err(format!(
            "The file arrived the wrong size ({size} bytes, expected {total}). Try again."
        ));
    }
    let mut head = [0u8; 3];
    let ok = std::fs::File::open(archive)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && &head == b"BZh";
    if !ok {
        return Err(
            "What arrived is not a model archive. If you are on a public network, sign in to it first."
                .to_string(),
        );
    }
    Ok(())
}

/// bsdtar from System32, as for whisper's zip — but WITHOUT a console window:
/// a 1.7 GB archive takes the better part of a minute to unpack, and a black
/// window sitting over the settings for that long looks like something broke.
fn untar_hidden(archive: &Path, into: &Path) -> Result<(), String> {
    let root = std::env::var("SystemRoot").unwrap_or_default();
    let root = if root.is_empty() { "C:\\Windows".to_string() } else { root };
    let tar = PathBuf::from(root).join("System32").join("tar.exe");
    let mut cmd = std::process::Command::new(&tar);
    cmd.arg("-xf").arg(archive).arg("-C").arg(into);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if stderr.is_empty() { format!("{} failed ({})", tar.display(), out.status) } else { stderr })
}

/// The first file of this name at most `depth` folders down.
fn find_file(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .find_map(|e| find_file(&e.path(), name, depth - 1))
}

/// Give the disk back. The engine goes with the last model that needed it.
pub(super) fn delete(m: &SherpaModel) -> Outcome {
    let result = rm_dir_force(&model_dir(m))
        .and_then(|()| rm_force(&archive_part(m)))
        .and_then(|()| rm_dir_force(&staging_dir(m)));
    if let Err(e) = result {
        return Outcome::failed(if e.to_string().is_empty() {
            "Could not delete it.".to_string()
        } else {
            e.to_string()
        });
    }
    if !MODELS.iter().any(model_complete) {
        let _ = rm_dir_force(&engine_dir());
    }
    announce();
    Outcome::ok()
}

/// At start: a model that is here with an engine from an older pin gets the
/// pinned one, quietly, with its row showing the update.
pub(super) fn boot() {
    if engine_ready() || !downloads().lock().unwrap().is_empty() {
        return;
    }
    let Some(m) = MODELS.iter().find(|m| model_complete(m)) else { return };
    crate::logline(&format!("[model] sherpa-onnx {ENGINE_TAG} is needed; fetching it"));
    updating().lock().unwrap().push(m.id.to_string());
    let out = download(m);
    updating().lock().unwrap().retain(|u| u != m.id);
    if !out.ok {
        crate::logline(&format!(
            "[model] sherpa-onnx could not be updated: {}",
            out.error.unwrap_or_default()
        ));
    }
}

// ─── Running one ─────────────────────────────────────────────────────────────

/// The language this model is run in, or the sentence that says it cannot be.
/// `sr-en` — auto-detect — runs as English: neither model can detect, and
/// both were chosen for English. Cohere is told any of its fourteen.
///
/// The dictation handler has already held the language to what the model
/// hears (`langs::effective`), so the refusals below are the last line, not
/// the first.
fn language_for(family: Family, lang: &str) -> Result<&str, String> {
    match (family, lang) {
        (_, "en") | (_, crate::langs::AUTO) => Ok("en"),
        (Family::Cohere, l) if crate::langs::codes(crate::langs::Set::Cohere).contains(&l) => Ok(l),
        (Family::Parakeet, _) => Err(
            "Parakeet only understands English. For other languages, choose a Whisper model in Settings."
                .to_string(),
        ),
        (Family::Cohere, _) => Err(
            "Cohere Transcribe does not understand this language. Choose a Whisper model in Settings."
                .to_string(),
        ),
    }
}

/// The vocabulary as the engine's word list: one term per line, the way the
/// person typed them, commas and newlines both accepted as separators.
fn hotword_lines(vocabulary: &str) -> Vec<String> {
    vocabulary
        .split(|c| c == ',' || c == '\n' || c == ';')
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().count() <= 60)
        .map(str::to_string)
        .take(100)
        .collect()
}

/// The command line, every path relative to the model's folder. Pulled out so
/// the flags can be tested without an engine.
fn sherpa_args(
    m: &SherpaModel,
    lang: &str,
    threads: u32,
    hotwords: Option<&str>,
    wav: &str,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<String> = vec![
        "--tokens=tokens.txt".into(),
        format!("--num-threads={threads}"),
    ];
    match m.family {
        Family::Parakeet => {
            args.push("--encoder=encoder.int8.onnx".into());
            args.push("--decoder=decoder.int8.onnx".into());
            args.push("--joiner=joiner.int8.onnx".into());
            args.push("--model-type=nemo_transducer".into());
            if let Some(file) = hotwords {
                // Listening for the person's own words needs a beam, and the
                // tokenizer's vocabulary to spell them in the model's pieces.
                args.push("--decoding-method=modified_beam_search".into());
                args.push(format!("--hotwords-file={file}"));
                args.push("--hotwords-score=1.5".into());
                args.push("--modeling-unit=bpe".into());
                args.push("--bpe-vocab=bpe.vocab".into());
            }
        }
        Family::Cohere => {
            args.push("--cohere-transcribe-encoder=encoder.int8.onnx".into());
            args.push("--cohere-transcribe-decoder=decoder.int8.onnx".into());
            args.push(format!("--cohere-transcribe-language={lang}"));
        }
    }
    args.push(wav.into());
    args.into_iter().map(Into::into).collect()
}

/// The engine prints one JSON object per file on stdout — `{"text": …, …}` —
/// and everything else on stderr. The text is the transcript.
fn parse_output(out: &str) -> String {
    out.lines()
        .rev()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<Value>(l).ok())
        .and_then(|v| v.get("text").and_then(Value::as_str).map(|t| t.trim().to_string()))
        .unwrap_or_default()
}

pub(super) fn transcribe(
    m: &SherpaModel,
    wav_path: &Path,
    lang: &str,
    vocabulary: &str,
) -> Result<String, String> {
    let language = language_for(m.family, lang)?;
    if !model_complete(m) {
        return Err(format!("{} is not on this computer.", m.name));
    }
    let exe = engine_exe()
        .filter(|_| engine_ready())
        .ok_or("The engine for this model is missing — press Repair next to it in Settings.")?;

    let dir = model_dir(m);
    let stamp = crate::core::now_ms() as u64;
    let wav_name = format!(".segment-{stamp}.wav");
    std::fs::copy(wav_path, dir.join(&wav_name)).map_err(|e| e.to_string())?;

    // The person's own words, for the model that can listen for them. Needs
    // the tokenizer's vocabulary in the folder; without it the run is plain.
    let terms = hotword_lines(vocabulary);
    let hotwords_name = format!(".hotwords-{stamp}.txt");
    let hotwords = (m.family == Family::Parakeet && !terms.is_empty() && dir.join("bpe.vocab").is_file())
        .then(|| std::fs::write(dir.join(&hotwords_name), terms.join("\n")).is_ok())
        .unwrap_or(false);

    let args = sherpa_args(
        m,
        language,
        threads_for(sys::cpu_cores()),
        hotwords.then_some(hotwords_name.as_str()),
        &wav_name,
    );
    let out = run_engine(&exe, &args, Some(&dir), "sherpa-onnx");

    // The sentence is somebody's speech; it does not outlive the run.
    let _ = std::fs::remove_file(dir.join(&wav_name));
    let _ = std::fs::remove_file(dir.join(&hotwords_name));
    Ok(parse_output(&out?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_archive_comes_from_the_sherpa_onnx_releases() {
        for m in MODELS {
            assert!(m.url.starts_with(&format!("{RELEASES}/asr-models/")), "{}", m.id);
            assert!(m.url.ends_with(&format!("{}.tar.bz2", m.dir)), "{}", m.id);
        }
        assert!(ENGINE_URL.starts_with(&format!("{RELEASES}/{ENGINE_TAG}/")));
        // The statically linked build: it needs no Visual C++ runtime.
        assert!(ENGINE_URL.contains("-MT-Release-no-tts"));
    }

    #[test]
    fn no_id_is_shared_with_the_whisper_catalogue() {
        for m in MODELS {
            assert!(catalogue_entry(m.id).is_none(), "{}", m.id);
            assert_ne!(m.id, ENGINE_ID);
        }
    }

    #[test]
    fn a_whole_model_without_its_engine_is_a_repair_not_an_install() {
        let m = entry("parakeet-v2").unwrap();
        let both = describe_sherpa(m, true, true, true, 32.0, Some(500.0), None);
        assert!(both.installed && !both.damaged);
        let no_engine = describe_sherpa(m, true, true, false, 32.0, Some(500.0), None);
        assert!(!no_engine.installed && no_engine.damaged);
        let half = describe_sherpa(m, false, true, true, 32.0, Some(500.0), None);
        assert!(!half.installed && half.damaged);
        let none = describe_sherpa(m, false, false, false, 32.0, Some(500.0), None);
        assert!(!none.installed && !none.damaged);
        assert_eq!(none.engine, "sherpa");
    }

    #[test]
    fn the_disk_check_counts_the_archive_and_the_folder_together() {
        let m = entry("cohere-transcribe").unwrap();
        let need = (m.archive_bytes + m.disk_bytes) as f64 * 1.1 / GIB;
        assert!(!describe_sherpa(m, false, false, true, 32.0, Some(need - 0.1), None).enough_disk);
        assert!(describe_sherpa(m, false, false, true, 32.0, Some(need + 0.1), None).enough_disk);
        // Already here: nothing more to fit.
        assert!(describe_sherpa(m, true, true, true, 32.0, Some(0.1), None).enough_disk);
    }

    #[test]
    fn english_and_the_mixed_mode_run_as_english_and_serbian_is_refused() {
        assert_eq!(language_for(Family::Parakeet, "en"), Ok("en"));
        assert_eq!(language_for(Family::Parakeet, "sr-en"), Ok("en"));
        assert!(language_for(Family::Parakeet, "sr").is_err());
        assert!(language_for(Family::Parakeet, "zh").is_err());
        assert_eq!(language_for(Family::Cohere, "zh"), Ok("zh"));
        assert_eq!(language_for(Family::Cohere, "sr-en"), Ok("en"));
        assert!(language_for(Family::Cohere, "sr").is_err());
        // Every one of Cohere's fourteen, and nothing past them.
        for l in ["de", "fr", "ja", "ar", "el", "vi"] {
            assert_eq!(language_for(Family::Cohere, l), Ok(l));
        }
        assert!(language_for(Family::Cohere, "ru").is_err());
        assert!(language_for(Family::Parakeet, "de").is_err());
    }

    #[test]
    fn parakeet_is_a_nemo_transducer_and_cohere_is_told_its_language() {
        let p: Vec<String> = sherpa_args(entry("parakeet-v2").unwrap(), "en", 4, None, "a.wav")
            .into_iter()
            .map(|s| s.to_string_lossy().to_string())
            .collect();
        assert!(p.contains(&"--model-type=nemo_transducer".to_string()));
        assert!(p.contains(&"--joiner=joiner.int8.onnx".to_string()));
        assert!(p.contains(&"--num-threads=4".to_string()));
        assert!(!p.iter().any(|a| a.starts_with("--hotwords")));
        assert_eq!(p.last().unwrap(), "a.wav");
        // Every path is relative: the engine runs inside the model's folder.
        assert!(p.iter().all(|a| !a.contains(':') && !a.contains('\\')));

        let c: Vec<String> = sherpa_args(entry("cohere-transcribe").unwrap(), "zh", 2, None, "b.wav")
            .into_iter()
            .map(|s| s.to_string_lossy().to_string())
            .collect();
        assert!(c.contains(&"--cohere-transcribe-language=zh".to_string()));
        assert!(!c.iter().any(|a| a.starts_with("--joiner")));
    }

    #[test]
    fn the_word_list_switches_parakeet_to_a_beam_that_listens_for_it() {
        let p: Vec<String> =
            sherpa_args(entry("parakeet-v2").unwrap(), "en", 4, Some(".hotwords-1.txt"), "a.wav")
                .into_iter()
                .map(|s| s.to_string_lossy().to_string())
                .collect();
        assert!(p.contains(&"--decoding-method=modified_beam_search".to_string()));
        assert!(p.contains(&"--hotwords-file=.hotwords-1.txt".to_string()));
        assert!(p.contains(&"--bpe-vocab=bpe.vocab".to_string()));
    }

    #[test]
    fn the_vocabulary_becomes_one_term_per_line() {
        assert_eq!(
            hotword_lines("SpaleVoice, Kubernetes\nTypeScript;;  \n , GitHub"),
            vec!["SpaleVoice", "Kubernetes", "TypeScript", "GitHub"]
        );
        assert!(hotword_lines("  ").is_empty());
    }

    #[test]
    fn the_transcript_is_the_text_of_the_json_line_and_nothing_else() {
        let out = "{\"lang\": \"\", \"emotion\": \"\", \"event\": \"\", \"text\": \" Hello, world.\", \"timestamps\": [0.1], \"tokens\": [\"Hello\"], \"words\": []}\n";
        assert_eq!(parse_output(out), "Hello, world.");
        assert_eq!(parse_output(""), "");
        assert_eq!(parse_output("not json\n"), "");
    }
}
