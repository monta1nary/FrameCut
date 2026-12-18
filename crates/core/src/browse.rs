//! Folder listing for the file panel: subfolders and video files only.

use std::path::{Path, PathBuf};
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

/// Drive roots that exist (Windows), or `/` elsewhere.
pub fn roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        (b'A'..=b'Z')
            .map(|d| PathBuf::from(format!("{}:\\", d as char)))
            .filter(|p| p.is_dir())
            .collect()
    } else {
        vec![PathBuf::from("/")]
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
    fn a_missing_folder_is_an_error() {
        assert!(list(Path::new(r"Z:\нет такой папки\x")).is_err());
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
