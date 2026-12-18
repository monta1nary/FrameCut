//! Puts the program's icon and name into framecut.exe on Windows, so Explorer,
//! the taskbar and the context menu (`"framecut.exe",0`) show them, and the
//! manifest that makes it per-monitor DPI aware (v2). Also builds in the
//! changelog, for «Что нового» (empty when the file is not there).

fn main() {
    const ICON: &str = "../../assets/icon2/framecut.ico";
    const MANIFEST: &str = "framecut.manifest";
    const CHANGELOG: &str = "../../CHANGELOG.md";
    println!("cargo:rerun-if-changed={CHANGELOG}");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let changelog = std::fs::read_to_string(CHANGELOG).unwrap_or_default();
    std::fs::write(out.join("CHANGELOG.md"), changelog).expect("OUT_DIR is writable");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    // Resource id 1: the first icon of the file, what `"framecut.exe",0` and
    // LoadImage(…, 1, …) both find.
    res.set_icon(ICON)
        .set("ProductName", "FrameCut")
        .set("FileDescription", "FrameCut")
        .set("OriginalFilename", "framecut.exe")
        .set("InternalName", "framecut")
        .set_manifest_file(MANIFEST);
    if let Err(e) = res.compile() {
        panic!("could not embed the icon (needs rc.exe from the Windows SDK): {e}");
    }
}
