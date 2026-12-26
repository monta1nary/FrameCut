//! The disk cache in `%LOCALAPPDATA%\FrameCut\cache`: thumbnails, waveforms
//! and frame indexes, a folder per video under [`MEDIA_DIR`], and the file
//! list's thumbnails under [`LIST_DIR`]. One limit covers both; what was used
//! longest ago goes first.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Identifies a file by path, size and modification time, so an edited file gets
/// a new cache.
pub fn media_key(path: &Path) -> io::Result<String> {
    let meta = std::fs::metadata(path)?;
    Ok(key_of(path, meta.len(), meta.modified().ok()))
}

/// [`media_key`] from what is already known of the file.
pub fn key_of(path: &Path, size: u64, modified: Option<SystemTime>) -> String {
    let modified = modified
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let id = format!("{}|{size}|{modified}", path.display());
    format!("{:016x}", fnv1a(id.as_bytes()))
}

/// The folders inside the cache root. The number is the version of what is
/// inside: a new format gets a new folder, and the old one is removed.
pub const MEDIA_DIR: &str = "media-v2";
pub const LIST_DIR: &str = "list-v1";

/// Thumbnails, waveform and frame index of one video, in a folder of its own
/// under [`MEDIA_DIR`], named by [`media_key`].
#[derive(Debug, Clone)]
pub struct MediaCache {
    dir: PathBuf,
}

impl MediaCache {
    /// `root`: the cache root (`%LOCALAPPDATA%\FrameCut\cache`).
    pub fn open(root: &Path, media: &Path) -> io::Result<Self> {
        let dir = root.join(MEDIA_DIR).join(media_key(media)?);
        std::fs::create_dir_all(dir.join("thumbs"))?;
        // Marks the folder as recently used for the limit.
        std::fs::write(dir.join("used"), b"")?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name)).ok()
    }

    /// Written through a temporary file so a crash never leaves half an entry.
    pub fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(name);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `dir`, the folder of a video that is now called `media` (the same size and
/// time), goes on as its folder: nothing of it is read again.
pub fn follow_renamed(root: &Path, dir: &Path, media: &Path) -> io::Result<()> {
    let to = root.join(MEDIA_DIR).join(media_key(media)?);
    if to.exists() || !dir.is_dir() {
        return Ok(());
    }
    std::fs::rename(dir, to)
}

/// One thing the limit counts and removes whole: a video's folder, or one
/// thumbnail of the file list.
#[derive(Debug)]
struct Entry {
    used: SystemTime,
    bytes: u64,
    path: PathBuf,
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_bytes(&e.path()),
            _ => e.metadata().map_or(0, |m| m.len()),
        })
        .sum()
}

/// Everything in the cache, least recently used first.
fn entries(root: &Path) -> Vec<Entry> {
    let mut all = Vec::new();
    if let Ok(dirs) = std::fs::read_dir(root.join(MEDIA_DIR)) {
        for d in dirs.flatten().filter(|d| d.path().is_dir()) {
            let path = d.path();
            let used = std::fs::metadata(path.join("used"))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            all.push(Entry {
                used,
                bytes: dir_bytes(&path),
                path,
            });
        }
    }
    if let Ok(files) = std::fs::read_dir(root.join(LIST_DIR)) {
        for f in files.flatten() {
            let Ok(meta) = f.metadata() else { continue };
            if meta.is_file() {
                all.push(Entry {
                    used: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    bytes: meta.len(),
                    path: f.path(),
                });
            }
        }
    }
    all.sort_by_key(|e| e.used);
    all
}

fn remove(entry: &Entry) -> bool {
    if entry.path.is_dir() {
        std::fs::remove_dir_all(&entry.path).is_ok()
    } else {
        std::fs::remove_file(&entry.path).is_ok()
    }
}

/// Bytes the cache takes.
pub fn total(root: &Path) -> u64 {
    entries(root).iter().map(|e| e.bytes).sum()
}

/// Past `limit` bytes, removes what was used longest ago until 90 % of it is
/// left; never `keep` (the open video's folder). Returns the bytes freed.
pub fn enforce_limit(root: &Path, limit: u64, keep: Option<&Path>) -> u64 {
    let all = entries(root);
    let mut total: u64 = all.iter().map(|e| e.bytes).sum();
    if total <= limit {
        return 0;
    }
    let target = limit / 10 * 9;
    let mut freed = 0;
    for e in all.iter().filter(|e| Some(e.path.as_path()) != keep) {
        if total <= target {
            break;
        }
        if remove(e) {
            total -= e.bytes;
            freed += e.bytes;
        }
    }
    freed
}

/// Removes everything but `keep`. Returns the bytes freed.
pub fn clear(root: &Path, keep: Option<&Path>) -> u64 {
    entries(root)
        .iter()
        .filter(|e| Some(e.path.as_path()) != keep && remove(e))
        .map(|e| e.bytes)
        .sum()
}

/// Before 0.5 every video had its folder right in the cache root and the
/// list's thumbnails were in `FrameCut\thumbs`: both go. Returns the bytes freed.
pub fn remove_old_layout(root: &Path) -> u64 {
    let mut freed = 0;
    if let Ok(dirs) = std::fs::read_dir(root) {
        for d in dirs.flatten() {
            let name = d.file_name().to_string_lossy().into_owned();
            let old = name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
            if old && d.path().is_dir() {
                let bytes = dir_bytes(&d.path());
                if std::fs::remove_dir_all(d.path()).is_ok() {
                    freed += bytes;
                }
            }
        }
    }
    if let Some(thumbs) = root.parent().map(|p| p.join("thumbs"))
        && thumbs.is_dir()
    {
        let bytes = dir_bytes(&thumbs);
        if std::fs::remove_dir_all(&thumbs).is_ok() {
            freed += bytes;
        }
    }
    freed
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_video_keeps_what_was_read_of_it() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a.mp4"), root.path().join("b.mp4"));
        std::fs::write(&a, b"abc").unwrap();
        let before = MediaCache::open(root.path(), &a).unwrap();
        before.write("waveform.bin", b"waves").unwrap();
        std::fs::rename(&a, &b).unwrap();
        follow_renamed(root.path(), before.dir(), &b).unwrap();
        let after = MediaCache::open(root.path(), &b).unwrap();
        assert_ne!(after.dir(), before.dir());
        assert_eq!(after.read("waveform.bin").as_deref(), Some(&b"waves"[..]));
        assert!(!before.dir().exists());
    }

    #[test]
    fn keys_change_with_content() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("видео 1.mp4");
        std::fs::write(&file, b"abc").unwrap();
        let first = media_key(&file).unwrap();
        assert_eq!(first, media_key(&file).unwrap());
        std::fs::write(&file, b"abcd").unwrap();
        assert_ne!(first, media_key(&file).unwrap());
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(
            media_key(&file).unwrap(),
            key_of(&file, 4, meta.modified().ok())
        );
        assert_ne!(key_of(&file, 4, None), key_of(&file, 5, None));
    }

    #[test]
    fn the_cache_key_is_hex_and_the_format_is_in_the_folder_name() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("клип.mp4");
        std::fs::write(&file, b"x").unwrap();
        let cache = MediaCache::open(root.path(), &file).unwrap();
        let key = media_key(&file).unwrap();
        assert_eq!(key.len(), 16);
        assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(cache.dir(), root.path().join(MEDIA_DIR).join(&key));
        assert!(MEDIA_DIR.ends_with("-v2") && LIST_DIR.ends_with("-v1"));
    }

    /// `n` bytes in a video's folder, used `age` ticks ago.
    fn video(root: &Path, name: &str, n: usize) -> MediaCache {
        let file = root.join(name);
        std::fs::write(&file, name).unwrap();
        let cache = MediaCache::open(&root.join("cache"), &file).unwrap();
        cache.write("thumbs/1k.jpg", &vec![1; n]).unwrap();
        // Times on disk move in steps: the next one is newer.
        std::thread::sleep(std::time::Duration::from_millis(30));
        cache
    }

    #[test]
    fn the_limit_takes_the_least_recently_used_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let old = video(dir.path(), "1.mp4", 400);
        let list = root.join(LIST_DIR);
        std::fs::create_dir_all(&list).unwrap();
        std::fs::write(list.join("a-l.thumb"), vec![0; 300]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let open = video(dir.path(), "2.mp4", 400);
        let new = video(dir.path(), "3.mp4", 400);
        assert_eq!(total(&root), 1500);
        // Under the limit: nothing goes.
        assert_eq!(enforce_limit(&root, 2000, None), 0);
        // Over: the oldest video, then the list's thumbnail, down to 90 % of
        // the limit; the open video stays even though it is older than the last.
        let freed = enforce_limit(&root, 900, Some(open.dir()));
        assert_eq!(freed, 700);
        assert!(!old.dir().exists() && !list.join("a-l.thumb").exists());
        assert!(open.dir().exists() && new.dir().exists());
        // «Очистить»: everything but the open video.
        assert_eq!(clear(&root, Some(open.dir())), 400);
        assert_eq!(total(&root), 400);
        assert!(open.read("thumbs/1k.jpg").is_some());
    }

    #[test]
    fn the_layout_before_0_5_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("FrameCut").join("cache");
        let old = root.join("0123456789abcdef");
        std::fs::create_dir_all(old.join("thumbs")).unwrap();
        std::fs::write(old.join("frames.bin"), [0; 10]).unwrap();
        let thumbs = dir.path().join("FrameCut").join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        std::fs::write(thumbs.join("x.thumb"), [0; 5]).unwrap();
        let kept = video(&dir.path().join("FrameCut"), "4.mp4", 3);
        std::fs::write(root.join("encoders-v1.toml"), "key = \"k\"").unwrap();
        assert_eq!(remove_old_layout(&root), 15);
        assert!(!old.exists() && !thumbs.exists());
        assert!(kept.dir().exists() && root.join("encoders-v1.toml").exists());
    }
}
