//! «Переименовать» in the file list: whether a typed name can be a file's,
//! and the renaming itself, which never replaces another file. A file the
//! program was just reading is waited for: ffmpeg lets go of it a moment
//! after it is told to.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{export, process, trash};

/// Why a typed name is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadName {
    /// Nothing is typed, or only spaces and dots.
    Empty,
    /// One of `\ / : * ? " < > |`, or a control character.
    Characters,
    /// A name Windows keeps for a device (CON, NUL, COM1…): that name.
    Reserved(String),
    /// Longer than Windows takes.
    TooLong,
    /// Another file of the folder is called so.
    Taken,
}

impl BadName {
    /// The reason in words.
    pub fn text(&self) -> String {
        match self {
            BadName::Empty => crate::i18n::t("rename.empty").into(),
            BadName::Characters => crate::i18n::t("rename.bad_chars").into(),
            BadName::Reserved(name) => crate::tr!("rename.reserved", name = name),
            BadName::TooLong => crate::i18n::t("rename.too_long").into(),
            BadName::Taken => crate::i18n::t("rename.taken").into(),
        }
    }
}

/// The longest name of a file, and the longest path older parts of Windows
/// take (without the NUL at its end), in UTF-16 units.
const MAX_NAME: usize = 255;
const MAX_PATH: usize = 259;

fn units(text: &std::ffi::OsStr) -> usize {
    text.to_string_lossy().encode_utf16().count()
}

/// Where `from` goes when it is called `typed` (without the extension, which
/// stays as it is). Spaces around the name go. `taken`: whether a path is
/// another file's.
pub fn target(from: &Path, typed: &str, taken: impl Fn(&Path) -> bool) -> Result<PathBuf, BadName> {
    let name = typed.trim();
    if name.chars().all(|c| c == '.' || c.is_whitespace()) {
        return Err(BadName::Empty);
    }
    if name.chars().any(export::bad_in_name) {
        return Err(BadName::Characters);
    }
    let mut file = std::ffi::OsString::from(name);
    match from.extension() {
        Some(ext) => {
            file.push(".");
            file.push(ext);
        }
        // Windows drops dots at the end of a name: it would not be this one.
        None => file = name.trim_end_matches(['.', ' ']).into(),
    }
    if let Some(device) = export::device_name(&file.to_string_lossy()) {
        return Err(BadName::Reserved(device));
    }
    let to = from.with_file_name(&file);
    let long = units(to.as_os_str());
    if units(&file) > MAX_NAME || (long > MAX_PATH && long > units(from.as_os_str())) {
        return Err(BadName::TooLong);
    }
    if to != from && taken(&to) {
        return Err(BadName::Taken);
    }
    Ok(to)
}

/// Whether renaming `from` to `to` would meet another file: only the case of
/// the letters may change in a file's own name.
pub fn is_taken(from: &Path, to: &Path) -> bool {
    std::fs::symlink_metadata(to).is_ok()
        && !(trash::same_written(from, to) && trash::same_file(from, to))
}

/// How long a file still being read is waited for, and one Windows does not
/// let at (which seldom changes, but a scanner may be at it).
const PATIENCE: Duration = Duration::from_secs(3);
const DENIED_PATIENCE: Duration = Duration::from_millis(600);

/// Runs `op` until it works, waiting a little while the file is in use.
fn patiently<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let started = Instant::now();
    loop {
        let result = op();
        let wait = match &result {
            Err(e) if process::is_busy(e) => match e.kind() {
                io::ErrorKind::PermissionDenied => DENIED_PATIENCE,
                _ => PATIENCE,
            },
            _ => return result,
        };
        if started.elapsed() >= wait {
            return result;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Renames a file; another file of the new name stays as it is, and it fails.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if from == to {
        return Ok(());
    }
    patiently(|| process::rename_no_replace(from, to))
}

/// Waits until `path` can be moved or removed: nothing reads it, and the
/// user may. The error tells which of them it was.
pub fn wait_free(path: &Path) -> io::Result<()> {
    patiently(|| process::can_remove(path))
}

/// Why a file could not be renamed or removed, in plain words.
pub fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => crate::i18n::t("trash.no_file").into(),
        io::ErrorKind::AlreadyExists => crate::i18n::t("rename.exists").into(),
        io::ErrorKind::PermissionDenied => crate::i18n::t("file.no_access").into(),
        _ if process::is_busy(e) => crate::i18n::t("file.busy").into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(typed: &str) -> Result<String, BadName> {
        target(Path::new("D:/клипы/матч.MP4"), typed, |_| false).map(|p| {
            assert_eq!(p.parent(), Some(Path::new("D:/клипы")));
            p.file_name().unwrap().to_string_lossy().into_owned()
        })
    }

    #[test]
    fn the_extension_stays_and_the_name_is_as_typed() {
        for (typed, name) in [
            ("финал", "финал.MP4"),
            ("  финал 2 ", "финал 2.MP4"),
            ("v1.2", "v1.2.MP4"),
            // Not taken for the extension: it is another part of the name.
            ("клип.mkv", "клип.mkv.MP4"),
            ("матч", "матч.MP4"),
            (".скрытый", ".скрытый.MP4"),
            ("emoji 🎮", "emoji 🎮.MP4"),
        ] {
            assert_eq!(to(typed), Ok(name.into()), "{typed}");
        }
        let bare = target(Path::new("D:/видео"), "клип. .", |_| false);
        assert_eq!(bare, Ok(PathBuf::from("D:/клип")));
    }

    #[test]
    fn an_empty_name_is_not_taken() {
        for typed in ["", " ", "\t", ".", "..", " . . "] {
            assert_eq!(to(typed), Err(BadName::Empty), "{typed:?}");
        }
    }

    #[test]
    fn characters_windows_does_not_allow_are_not_taken() {
        for c in ['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\n', '\0'] {
            let typed = format!("кли{c}п");
            assert_eq!(to(&typed), Err(BadName::Characters), "{typed:?}");
        }
        // Not out of the folder either.
        assert_eq!(to("..\\клип"), Err(BadName::Characters));
        for fine in ["а+б=в", "#1 [клип] (2)", "100%", "a;b,c", "дом'"] {
            assert!(to(fine).is_ok(), "{fine}");
        }
    }

    #[test]
    fn names_of_devices_are_not_taken() {
        for typed in ["CON", "con", "Nul", "COM1", "lpt9", "aux.2", "prn .x"] {
            assert!(matches!(to(typed), Err(BadName::Reserved(_))), "{typed}");
        }
        assert_eq!(to("con"), Err(BadName::Reserved("con".into())));
        for fine in ["CONN", "COM10", "my con", "_nul"] {
            assert!(to(fine).is_ok(), "{fine}");
        }
    }

    #[test]
    fn a_name_too_long_is_not_taken() {
        assert_eq!(to(&"я".repeat(252)), Err(BadName::TooLong), "256 units");
        // The name is short enough, the path with it is not.
        assert_eq!(to(&"я".repeat(249)), Err(BadName::TooLong));
        assert!(to(&"я".repeat(200)).is_ok());
        // A path that is too long already may get shorter.
        let deep = PathBuf::from(format!("D:/{}/{}.mp4", "п".repeat(250), "ю".repeat(20)));
        assert!(target(&deep, "ю", |_| false).is_ok());
        assert!(target(&deep, &"ю".repeat(21), |_| false).is_err());
    }

    #[test]
    fn another_file_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let check = |typed: &str| target(&a, typed, |to| is_taken(&a, to));
        assert_eq!(check("b"), Err(BadName::Taken));
        assert_eq!(check("a"), Ok(a.clone()));
        // Made between the check and the renaming: it still stays.
        let e = rename(&a, &b).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        assert_eq!(std::fs::read(&a).unwrap(), b"a");
    }

    #[test]
    fn a_file_is_renamed_also_in_the_case_of_its_letters() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Клип.mp4");
        std::fs::write(&from, b"x").unwrap();
        let mut now = from;
        for name in ["клип", "КЛИП", "финал"] {
            let to = target(&now, name, |to| is_taken(&now, to)).unwrap();
            rename(&now, &to).unwrap();
            now = to;
            let names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names, [format!("{name}.mp4").as_str()]);
        }
        let gone = rename(&dir.path().join("нет.mp4"), &now).unwrap_err();
        assert_eq!(gone.kind(), io::ErrorKind::NotFound);
    }

    /// Held the way ffmpeg holds what it reads: the file cannot be moved.
    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_waited_for_and_then_said_to_be() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        std::fs::write(&from, b"x").unwrap();
        let hold = || {
            let mut open = std::fs::OpenOptions::new();
            // FILE_SHARE_READ | FILE_SHARE_WRITE, not FILE_SHARE_DELETE.
            open.read(true).share_mode(3).open(&from).unwrap()
        };
        let held = hold();
        let e = rename(&from, &to).unwrap_err();
        assert_eq!(reason(&e), crate::i18n::t("file.busy"));
        assert!(from.is_file() && !to.exists());
        drop(held);
        wait_free(&from).unwrap();
        // Let go of a moment later.
        let held = hold();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        rename(&from, &to).unwrap();
        letting_go.join().unwrap();
        assert!(to.is_file());
    }
}
