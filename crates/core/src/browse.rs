//! Folder listing for the file panel: subfolders and video files only.

use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, SystemTime};

/// Extensions the program opens.
pub const VIDEO_EXTENSIONS: [&str; 7] = ["mp4", "mkv", "mov", "webm", "avi", "m4v", "ts"];

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.as_str()))
}

/// A hidden or system file (Windows' attributes).
pub fn is_hidden(meta: &std::fs::Metadata) -> bool {
    hidden(meta)
}

#[cfg(windows)]
fn hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    meta.file_attributes() & (HIDDEN | SYSTEM) != 0
}

#[cfg(not(windows))]
fn hidden(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Subfolders by name, then videos newest first. Hidden entries are left out.
pub fn list(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let path = item.path();
        let name = item.file_name().to_string_lossy().to_string();
        // Follows links, so a linked folder lists as a folder.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if name.starts_with('.') || hidden(&meta) {
            continue;
        }
        let is_dir = meta.is_dir();
        if !is_dir && !is_video(&path) {
            continue;
        }
        entries.push(Entry {
            path,
            name,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            if a.is_dir {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            } else {
                b.modified
                    .cmp(&a.modified)
                    .then_with(|| a.name.cmp(&b.name))
            }
        })
    });
    Ok(entries)
}

/// The drives there are. Asking a card reader or a disc drive may take a
/// while: not for the window's thread. A network drive is not asked at all: one
/// out of reach would hold up the rest, so it is there and says so when opened.
#[cfg(windows)]
pub fn roots() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const REMOTE: u32 = 4;
    // SAFETY: no arguments; a bit for each letter.
    let letters = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|k| letters & (1 << k) != 0)
        .map(|k| PathBuf::from(format!("{}:\\", (b'A' + k) as char)))
        .filter(|root| {
            let mut wide: Vec<u16> = root.to_string_lossy().encode_utf16().collect();
            wide.push(0);
            // SAFETY: a string ended by a zero, alive during the call.
            let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
            kind == REMOTE || root.is_dir()
        })
        .collect()
}

#[cfg(not(windows))]
pub fn roots() -> Vec<PathBuf> {
    vec![PathBuf::from("/")]
}

/// A folder of a path, as the row over the file list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Crumb {
    pub name: String,
    pub path: PathBuf,
}

/// The folders of `dir` from its drive to itself: "E:", "Videos", "export".
/// A network path starts with its share, "\\\\nas\\video": there is nothing to
/// open above it.
pub fn crumbs(dir: &Path) -> Vec<Crumb> {
    let mut all: Vec<Crumb> = Vec::new();
    let mut path = PathBuf::new();
    for part in dir.components() {
        let name = match part {
            Component::Prefix(prefix) => {
                path.push(prefix.as_os_str());
                // "E:" alone is wherever the program stands on that drive.
                path.push(std::path::MAIN_SEPARATOR_STR);
                match prefix.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                        format!("{}:", d.to_ascii_uppercase() as char)
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(
                        r"\\{}\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ),
                    Prefix::Verbatim(name) | Prefix::DeviceNS(name) => {
                        name.to_string_lossy().into_owned()
                    }
                }
            }
            Component::RootDir if all.is_empty() => {
                path.push(part);
                std::path::MAIN_SEPARATOR_STR.to_string()
            }
            Component::RootDir | Component::CurDir => continue,
            Component::ParentDir | Component::Normal(_) => {
                path.push(part);
                part.as_os_str().to_string_lossy().into_owned()
            }
        };
        all.push(Crumb {
            name,
            path: path.clone(),
        });
    }
    all
}

/// Which folders of a path are shown, and how wide (see [`fit_crumbs`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrumbFit {
    /// After the first folder come those from this one on.
    pub from: usize,
    /// The widths of the first and of the last: narrower than asked for when
    /// even the two do not fit.
    pub first: f32,
    pub last: f32,
}

/// Fits folders `widths` wide, `between` apart, into `room`: the first and
/// the last are always there, between them as many of the last ones as there is
/// room for. Too long a last one is cut; the first only when it would take
/// more than half (a network share's long name).
pub fn fit_crumbs(widths: &[f32], between: f32, room: f32) -> CrumbFit {
    let (Some(&first), Some(&last)) = (widths.first(), widths.last()) else {
        return CrumbFit {
            from: 0,
            first: 0.0,
            last: 0.0,
        };
    };
    if widths.len() == 1 {
        let all = first.min(room).max(0.0);
        return CrumbFit {
            from: 1,
            first: all,
            last: all,
        };
    }
    let for_both = (room - between).max(0.0);
    let mut from = widths.len() - 1;
    if first + last > for_both {
        let first = first.min((for_both - last).max(for_both / 2.0));
        return CrumbFit {
            from,
            first,
            last: for_both - first,
        };
    }
    let mut left = for_both - first - last;
    while from > 1 && widths[from - 1] + between <= left {
        from -= 1;
        left -= widths[from] + between;
    }
    CrumbFit { from, first, last }
}

/// Why a folder could not be read.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// There is no such folder (or drive).
    Missing,
    /// It is there, but not for this user.
    Denied,
    /// The computer or the share of a network folder does not answer.
    Network,
    /// A drive without its disc or card.
    NotReady,
    Other(String),
}

impl Problem {
    pub fn of(e: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        // Windows' own numbers first: Rust takes a server out of reach for a
        // missing file.
        let number = e.raw_os_error().filter(|_| cfg!(windows));
        match (number, e.kind()) {
            (Some(51 | 53 | 54 | 55 | 59 | 64 | 67 | 121 | 1203 | 1222 | 1231 | 1232), _) => {
                Problem::Network
            }
            (Some(21 | 1110 | 1112), _) => Problem::NotReady,
            (Some(65 | 86 | 1219 | 1326 | 1327 | 1330 | 1331), _)
            | (_, ErrorKind::PermissionDenied) => Problem::Denied,
            (_, ErrorKind::NotFound) => Problem::Missing,
            _ => Problem::Other(e.to_string()),
        }
    }

    /// What the user reads, in the interface's language.
    pub fn text(&self) -> String {
        use crate::i18n::t;
        match self {
            Problem::Missing => t("browser.missing").into(),
            Problem::Denied => t("browser.denied").into(),
            Problem::Network => t("browser.no_network").into(),
            Problem::NotReady => t("browser.not_ready").into(),
            Problem::Other(error) => crate::tr!("browser.open_failed", error = error),
        }
    }
}

/// The user's Videos folder, or their home folder.
pub fn default_dir() -> Option<PathBuf> {
    let user = directories::UserDirs::new()?;
    Some(user.video_dir().unwrap_or(user.home_dir()).to_path_buf())
}

/// "245 МБ", "1,4 ГБ" (in the interface's language).
pub fn size_text(bytes: u64) -> String {
    crate::i18n::size_short(bytes)
}

/// A video's length as players write it: "0:04", "12:34", "1:02:03".
pub fn duration_text(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds.max(0.0).round() as u64
    } else {
        0
    };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// How long ago, in words: "только что", "5 мин назад", "вчера", "12 дн. назад"
/// (in the interface's language).
pub fn age_text(age: Duration) -> String {
    crate::i18n::age(age)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_first_then_videos_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir(p.join("Яркие моменты")).unwrap();
        std::fs::create_dir(p.join("архив")).unwrap();
        std::fs::create_dir(p.join(".скрытая")).unwrap();
        for (name, age) in [("старое.mp4", 300), ("новое.MKV", 10), ("среднее.mov", 100)]
        {
            let f = std::fs::File::create(p.join(name)).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        std::fs::write(p.join("заметки.txt"), "x").unwrap();
        std::fs::write(p.join("клип.mp4.framecut-1.part"), "x").unwrap();

        let names: Vec<String> = list(p).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            [
                "архив",
                "Яркие моменты",
                "новое.MKV",
                "среднее.mov",
                "старое.mp4"
            ]
        );
    }

    #[test]
    fn a_folder_out_of_reach_says_why() {
        let e = list(Path::new(r"Z:\нет такой папки\x")).unwrap_err();
        assert_eq!(Problem::of(&e), Problem::Missing);
        // A file is no folder.
        let file = tempfile::NamedTempFile::new().unwrap();
        let e = list(file.path()).unwrap_err();
        assert!(!Problem::of(&e).text().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_reasons_are_told_apart() {
        let of = |n| Problem::of(&std::io::Error::from_raw_os_error(n));
        // Access denied, a wrong password; no such path, no such drive.
        assert_eq!([of(5), of(1326)], [Problem::Denied, Problem::Denied]);
        assert_eq!([of(3), of(15)], [Problem::Missing, Problem::Missing]);
        // No such computer, no such share, no network.
        assert_eq!([of(53), of(67), of(1231)], [const { Problem::Network }; 3]);
        // A card reader without a card.
        assert_eq!(of(21), Problem::NotReady);
        let Problem::Other(text) = of(1392) else {
            panic!("a damaged folder")
        };
        assert!(!text.is_empty());
        let said = [5, 3, 53, 21, 1392].map(|n| of(n).text());
        for (k, a) in said.iter().enumerate() {
            assert!(!a.is_empty() && !said[..k].contains(a), "{a}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_comes_apart_into_its_folders() {
        let of = |path: &str| {
            crumbs(Path::new(path))
                .into_iter()
                .map(|c| (c.name, c.path.display().to_string()))
                .collect::<Vec<_>>()
        };
        let some = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of(r"E:\Videos\nvidia\export"),
            some(&[
                ("E:", r"E:\"),
                ("Videos", r"E:\Videos"),
                ("nvidia", r"E:\Videos\nvidia"),
                ("export", r"E:\Videos\nvidia\export"),
            ])
        );
        // A drive's root, however it is written.
        for root in [r"E:\", "e:", "E:/"] {
            assert_eq!(of(root).len(), 1, "{root}");
            assert_eq!(of(root)[0].0, "E:");
            assert!(Path::new(&of(root)[0].1).has_root());
        }
        assert_eq!(of(r"\\?\E:\Videos")[0].0, "E:");
        // A network share is one step; its folders follow.
        assert_eq!(
            of(r"\\nas\video\2026\clips"),
            some(&[
                (r"\\nas\video", r"\\nas\video\"),
                ("2026", r"\\nas\video\2026"),
                ("clips", r"\\nas\video\2026\clips"),
            ])
        );
        assert_eq!(
            of(r"\\nas\video"),
            some(&[(r"\\nas\video", r"\\nas\video\")])
        );
        assert_eq!(of(r"\\?\UNC\nas\video\a")[0].0, r"\\nas\video");
        assert!(of("").is_empty());
    }

    #[test]
    fn a_path_keeps_its_drive_and_its_last_folders() {
        let widths = [20.0, 60.0, 50.0, 40.0, 70.0];
        let from = |room| fit_crumbs(&widths, 10.0, room).from;
        // All: 240 and four times 10.
        assert_eq!(from(280.0), 1);
        // Less: the folders after the drive go first, one by one.
        assert_eq!(from(279.0), 2);
        assert_eq!(from(210.0), 2);
        assert_eq!(from(209.0), 3);
        assert_eq!(from(150.0), 3);
        assert_eq!(from(149.0), 4);
        assert_eq!(from(100.0), 4);
        // Both ends whole in all of these.
        for room in [280.0, 150.0, 100.0] {
            let fit = fit_crumbs(&widths, 10.0, room);
            assert_eq!((fit.first, fit.last), (20.0, 70.0), "{room}");
        }
        // No gap is left for a folder further up that is narrow enough.
        assert_eq!(fit_crumbs(&[20.0, 5.0, 500.0, 70.0], 10.0, 200.0).from, 3);
    }

    #[test]
    fn names_too_long_are_cut_and_never_dropped() {
        let fit = |widths: &[f32], room| fit_crumbs(widths, 10.0, room);
        let cut = |from, first, last| CrumbFit { from, first, last };
        // The last folder takes what the drive leaves.
        assert_eq!(fit(&[20.0, 60.0, 900.0], 150.0), cut(2, 20.0, 120.0));
        // A long share: whole as long as the last folder is, else half each.
        assert_eq!(fit(&[300.0, 40.0], 210.0), cut(1, 160.0, 40.0));
        assert_eq!(fit(&[300.0, 400.0], 210.0), cut(1, 100.0, 100.0));
        // One alone.
        assert_eq!(fit(&[20.0], 210.0), cut(1, 20.0, 20.0));
        assert_eq!(fit(&[300.0], 210.0), cut(1, 210.0, 210.0));
        // Whatever the room, it is never overrun.
        for room in 0..400 {
            let room = room as f32;
            for widths in [&[20.0, 60.0, 50.0, 70.0][..], &[250.0, 30.0, 90.0]] {
                let f = fit(widths, room);
                let between = &widths[f.from..widths.len() - 1];
                let used = f.first + f.last + 10.0 + between.iter().map(|w| w + 10.0).sum::<f32>();
                assert!(used <= room.max(10.0) + 0.01, "{room} {widths:?}: {used}");
                assert!(f.first >= 0.0 && f.last >= 0.0);
            }
        }
        assert_eq!(fit(&[], 100.0), cut(0, 0.0, 0.0));
    }

    #[test]
    fn the_drives_are_there() {
        let all = roots();
        assert!(!all.is_empty());
        assert!(all.iter().all(|d| crumbs(d).len() == 1), "{all:?}");
    }

    #[test]
    fn texts() {
        assert_eq!(size_text(245 * 1024 * 1024), "245 МБ");
        assert_eq!(size_text(1536 * 1024 * 1024), "1,5 ГБ");
        assert_eq!(size_text(3 * 1024 * 1024 / 2), "1,5 МБ");
        assert_eq!(age_text(Duration::from_secs(5)), "только что");
        assert_eq!(age_text(Duration::from_secs(300)), "5 мин назад");
        assert_eq!(age_text(Duration::from_secs(7200)), "2 ч назад");
        assert_eq!(age_text(Duration::from_secs(100_000)), "вчера");
        assert_eq!(age_text(Duration::from_secs(12 * 86_400)), "12 дн. назад");
        assert_eq!(duration_text(4.2), "0:04");
        assert_eq!(duration_text(0.1), "0:00");
        assert_eq!(duration_text(754.0), "12:34");
        assert_eq!(duration_text(3723.4), "1:02:03");
        assert_eq!(duration_text(f64::NAN), "0:00");
    }

    #[test]
    fn video_extensions() {
        assert!(is_video(Path::new(r"C:\a\b.MP4")));
        assert!(!is_video(Path::new(r"C:\a\b.mp4.part")));
        assert!(!is_video(Path::new("без расширения")));
    }
}
