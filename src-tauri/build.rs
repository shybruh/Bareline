use std::path::Path;

/// The mic effect is built first and carried inside the app. In dev builds it
/// may not be there, and then it just can't be installed.
fn main() {
    let dll = Path::new("target/mic/bareline_mic.dll");
    println!("cargo:rerun-if-changed={}", dll.display());
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("bareline_mic.dll");
    if std::fs::copy(dll, &out).is_err() {
        std::fs::write(&out, []).unwrap();
    }
    // Has the version, which Tauri doesn't watch.
    println!("cargo:rerun-if-changed=../package.json");
    tauri_build::build()
}
