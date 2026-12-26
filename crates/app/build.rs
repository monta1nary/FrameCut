//! Puts the program's icon and name into framecut.exe on Windows, so Explorer,
//! the taskbar and the context menu (`"framecut.exe",0`) show them, and the
//! manifest that makes it per-monitor DPI aware (v2). Also builds in the
//! changelog, for «Что нового» (empty when the file is not there). A release
//! names the file with its notes in `FRAMECUT_RELEASE_NOTES`: the build stops
//! unless the program would show just those.

/// The program's own reader of the changelog.
#[path = "../core/src/markdown.rs"]
#[allow(dead_code)]
mod markdown;

/// The version's notes, as «Что нового» will find them in `changelog`, are
/// those in the file `path`.
fn check_notes(changelog: &str, path: &str) {
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let notes = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("FRAMECUT_RELEASE_NOTES: could not read {path}: {e}"));
    let notes = markdown::without_link_references(&notes);
    assert!(
        !notes.is_empty(),
        "FRAMECUT_RELEASE_NOTES: {path} has no notes"
    );
    let shown = markdown::changelog_section(changelog, &version).unwrap_or_default();
    assert!(
        shown == notes,
        "the notes of {version} would not be in the program: CHANGELOG.md gives {} lines under \
         \"## [{version}]\", the release has {} ({path}). Make CHANGELOG.md with \
         scripts/release-notes.ps1 -Version {version} -WriteChangelog.",
        shown.lines().count(),
        notes.lines().count(),
    );
}

fn main() {
    const ICON: &str = "../../assets/icon2/framecut.ico";
    const MANIFEST: &str = "framecut.manifest";
    const CHANGELOG: &str = "../../CHANGELOG.md";
    println!("cargo:rerun-if-changed={CHANGELOG}");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let changelog = std::fs::read_to_string(CHANGELOG).unwrap_or_default();
    println!("cargo:rerun-if-env-changed=FRAMECUT_RELEASE_NOTES");
    if let Ok(path) = std::env::var("FRAMECUT_RELEASE_NOTES")
        && !path.is_empty()
    {
        println!("cargo:rerun-if-changed={path}");
        check_notes(&changelog, &path);
    }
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
