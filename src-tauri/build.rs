use std::{env, fs, path::Path};

/// The bubble draws the same "S" the renderer does. SpaleMark.tsx is the one
/// place the outline is written; its path data is copied into OUT_DIR here so
/// the native pill can include it.
fn mark_path(root: &Path, out: &Path) {
    let source = root.join("src/renderer/components/SpaleMark.tsx");
    println!("cargo:rerun-if-changed={}", source.display());
    let text = fs::read_to_string(&source).expect("src/renderer/components/SpaleMark.tsx");
    let start = text.find("const MARK = '").expect("SpaleMark.tsx has const MARK = '...'") + "const MARK = '".len();
    let end = text[start..].find('\'').expect("the MARK string ends") + start;
    fs::write(out.join("spale-mark.path"), &text[start..end]).expect("OUT_DIR is writable");
}

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest).parent().expect("repository root");
    let out = env::var("OUT_DIR").expect("OUT_DIR");
    mark_path(root, Path::new(&out));
    println!("cargo:rerun-if-changed=../src/native/bridge-init.js");
    tauri_build::build()
}
