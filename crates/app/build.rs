//! Puts the program's icon and name into framecut.exe on Windows, so Explorer,
//! the taskbar and the context menu (`"framecut.exe",0`) show them, and the
//! manifest that makes it per-monitor DPI aware (v2).

fn main() {
    const ICON: &str = "../../assets/icon2/framecut.ico";
    const MANIFEST: &str = "framecut.manifest";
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
