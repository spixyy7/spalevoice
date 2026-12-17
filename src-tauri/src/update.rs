//! Check for updates. Nothing here happens by itself: the version row in
//! Settings asks GitHub which release is the newest when somebody presses its
//! button, and the second press downloads that release's installer, checks it
//! against the size and SHA-256 GitHub gives for it, and starts it. The
//! installer closes SpaleVoice and opens the new one (nsis/installer.nsi).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const LATEST: &str = "https://api.github.com/repos/spixyy7/spalevoice/releases/latest";
const FILES: &str = "https://github.com/spixyy7/spalevoice/releases/download/";
const OURS: &str = env!("CARGO_PKG_VERSION");
/// No installer of ours comes near this; a file that does is not one.
const MOST_BYTES: u64 = 400 * 1024 * 1024;

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    bytes: u64,
    sha256: String,
}

/// `1.20.0` as numbers; None for anything else.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

fn newer(theirs: &str, ours: &str) -> bool {
    matches!((numbers(theirs), numbers(ours)), (Some(a), Some(b)) if a > b)
}

/// The installer in GitHub's answer. Only the one file name and the one place
/// a release of SpaleVoice has, and only with the hash it is checked against.
fn release_in(answer: &Value) -> Option<Release> {
    let version = answer.get("tag_name")?.as_str()?.strip_prefix('v')?.to_string();
    numbers(&version)?;
    let name = format!("SpaleVoice_{version}_x64-setup.exe");
    let file = answer.get("assets")?.as_array()?.iter().find(|a| a["name"] == name.as_str())?;
    let sha256 = file.get("digest")?.as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = file.get("size")?.as_u64().filter(|b| (1..=MOST_BYTES).contains(b))?;
    let url = format!("{FILES}v{version}/{name}");
    Some(Release { version, url, bytes, sha256 })
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let resp = ureq::get(url)
        .header("User-Agent", format!("SpaleVoice/{OURS}"))
        .config()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .call()
        .map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        200 => Ok(resp),
        status => Err(format!("GitHub answered {status}.")),
    }
}

fn latest() -> Result<Release, String> {
    let body = get(LATEST)?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let answer: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    release_in(&answer).ok_or_else(|| "The newest release has no installer to check.".to_string())
}

/// What the version row shows: `{ version, newest, newer, bytes }`, or `{ version, error }`.
pub fn check() -> Value {
    match latest() {
        Ok(r) => {
            json!({ "version": OURS, "newest": r.version, "newer": newer(&r.version, OURS), "bytes": r.bytes })
        }
        Err(error) => json!({ "version": OURS, "error": error }),
    }
}

fn fetch(r: &Release, to: &Path, progress: &dyn Fn(u32)) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let mut resp = get(&r.url)?;
    let mut reader = resp.body_mut().as_reader();
    let mut out = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let (mut buf, mut got, mut hash) = (vec![0u8; 64 * 1024], 0u64, Sha256::new());
    let mut told = Instant::now();
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > r.bytes {
            break;
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        if told.elapsed() > Duration::from_millis(200) {
            told = Instant::now();
            progress((got * 100 / r.bytes).min(99) as u32);
        }
    }
    out.sync_all().map_err(|e| e.to_string())?;
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != r.bytes || sum != r.sha256 {
        return Err("What arrived is not the file GitHub has. Try again.".to_string());
    }
    Ok(())
}

/// Download the newest version and start its installer. `Ok(true)`: it runs, and
/// SpaleVoice should close. `Ok(false)`: there is nothing newer.
pub fn install(progress: &dyn Fn(u32)) -> Result<bool, String> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("Already downloading.".to_string());
    }
    let done = (|| {
        let r = latest()?;
        if !newer(&r.version, OURS) {
            return Ok(false);
        }
        let file: PathBuf = std::env::temp_dir().join(format!("SpaleVoice_{}_x64-setup.exe", r.version));
        progress(0);
        let started = fetch(&r, &file, progress).and_then(|()| {
            // Its own small window with a bar, no questions, and the new version
            // opened at the end. It removes itself when it is done.
            std::process::Command::new(&file)
                .args(["/P", "/R", "/UPDATE"])
                .spawn()
                .map_err(|e| e.to_string())
        });
        if started.is_err() {
            let _ = std::fs::remove_file(&file);
        }
        crate::logline(&format!("[update] {} -> {}: {}", OURS, r.version, if started.is_ok() { "installing" } else { "failed" }));
        started.map(|_| true)
    })();
    BUSY.store(false, Ordering::SeqCst);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_version_is_told_by_its_numbers() {
        assert!(newer("1.21.0", "1.20.9") && newer("1.100.0", "1.99.9") && newer("2.0.0", "1.21.0"));
        assert!(!newer("1.21.0", "1.21.0") && !newer("1.9.0", "1.21.0"), "never an older one");
        for odd in ["", "1.22", "1.22.0.1", "1.22.0-beta", "v1.22.0", "1.-2.0"] {
            assert!(!newer(odd, "1.0.0"), "{odd}");
        }
        assert!(numbers(OURS).is_some());
    }

    #[test]
    fn only_our_installer_with_its_hash_is_taken() {
        let sha = "AB".repeat(32);
        let answer = |tag: &str, name: &str, digest: &str, size: u64| {
            json!({ "tag_name": tag, "assets": [
                { "name": "notes.txt", "size": 3, "digest": "sha256:00" },
                { "name": name, "size": size, "digest": digest, "browser_download_url": "https://elsewhere.example/x.exe" },
            ] })
        };
        let good = "SpaleVoice_1.22.0_x64-setup.exe";
        let digest = format!("sha256:{sha}");
        let r = release_in(&answer("v1.22.0", good, &digest, 27_000_000)).unwrap();
        assert_eq!(r.url, "https://github.com/spixyy7/spalevoice/releases/download/v1.22.0/SpaleVoice_1.22.0_x64-setup.exe");
        assert_eq!((r.version.as_str(), r.bytes, r.sha256.as_str()), ("1.22.0", 27_000_000, &*"ab".repeat(32)));
        assert_eq!(release_in(&answer("v1.23.0", good, &digest, 1)), None, "another version's file");
        assert_eq!(release_in(&answer("v1.22.0/../x", good, &digest, 1)), None);
        assert_eq!(release_in(&answer("v1.22.0", good, "sha256:zz", 1)), None);
        assert_eq!(release_in(&answer("v1.22.0", good, &digest, MOST_BYTES + 1)), None);
        assert_eq!(release_in(&json!({ "tag_name": "v1.22.0", "assets": [{ "name": good, "size": 5 }] })), None, "no hash");
        assert_eq!(release_in(&json!({ "message": "Not Found" })), None);
    }
}
