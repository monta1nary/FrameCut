//! Opening a file quickly when it was opened before in this run, and leaving
//! a file behind at once when another one is chosen.
//!
//! [`ProbeCache`] keeps ffprobe's answers for this run: going back and forth
//! with «Предыдущий/Следующий файл» does not ask ffprobe again while a file
//! is unchanged (the same path, size and time of change).
//!
//! [`Openings`] numbers the files chosen: choosing another one cancels the
//! ffprobe still running for the one before (its process is ended), and an
//! answer about an older number is dropped.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use framecut_core::{CancelToken, MediaInfo};

/// Answers kept, the oldest going first.
const MAX_KEPT: usize = 64;

/// A version of a file: another size or time of change is another file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileKey {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl FileKey {
    /// From the file system; `None` when the file cannot be looked at.
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

#[derive(Default)]
pub struct ProbeCache {
    known: HashMap<FileKey, MediaInfo>,
    order: VecDeque<FileKey>,
}

impl ProbeCache {
    pub fn get(&self, key: &FileKey) -> Option<&MediaInfo> {
        self.known.get(key)
    }

    pub fn insert(&mut self, key: FileKey, info: MediaInfo) {
        if self.known.insert(key.clone(), info).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > MAX_KEPT {
            if let Some(old) = self.order.pop_front() {
                self.known.remove(&old);
            }
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.known.len()
    }
}

/// The files chosen, numbered; see the module's notes.
#[derive(Default)]
pub struct Openings {
    current: u64,
    cancel: Option<CancelToken>,
}

impl Openings {
    /// Another file is chosen: the work for the one before is cancelled.
    /// Returns its number and the token its work stops with.
    pub fn next(&mut self) -> (u64, CancelToken) {
        if let Some(old) = self.cancel.take() {
            old.cancel();
        }
        self.current += 1;
        let token = CancelToken::new();
        self.cancel = Some(token.clone());
        (self.current, token)
    }

    /// Whether an answer about `generation` is about the file chosen last.
    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.current
    }

    /// Nothing is being opened any more (opened, failed or given up).
    pub fn settle(&mut self) {
        self.cancel = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(path: &str) -> MediaInfo {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":64,"height":36,
            "avg_frame_rate":"30/1","r_frame_rate":"30/1"}],"format":{"duration":"10"}}"#;
        framecut_core::probe::parse(json.as_bytes(), Path::new(path)).unwrap()
    }

    fn key(path: &str, size: u64, secs: u64) -> FileKey {
        FileKey {
            path: PathBuf::from(path),
            size,
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)),
        }
    }

    #[test]
    fn a_file_is_known_while_its_path_size_and_time_stay() {
        let mut cache = ProbeCache::default();
        cache.insert(key("a.mp4", 100, 5), info("a.mp4"));
        assert!(cache.get(&key("a.mp4", 100, 5)).is_some());
        assert!(
            cache.get(&key("a.mp4", 101, 5)).is_none(),
            "grew: recorded on"
        );
        assert!(cache.get(&key("a.mp4", 100, 6)).is_none(), "changed");
        assert!(cache.get(&key("b.mp4", 100, 5)).is_none());
    }

    #[test]
    fn the_oldest_answers_go_first() {
        let mut cache = ProbeCache::default();
        for n in 0..(MAX_KEPT as u64 + 3) {
            cache.insert(key("a.mp4", n, 0), info("a.mp4"));
        }
        assert_eq!(cache.len(), MAX_KEPT);
        assert!(cache.get(&key("a.mp4", 0, 0)).is_none());
        assert!(cache.get(&key("a.mp4", MAX_KEPT as u64 + 2, 0)).is_some());
        // The same file again is not counted twice.
        cache.insert(key("a.mp4", 5, 0), info("a.mp4"));
        assert_eq!(cache.len(), MAX_KEPT);
    }

    #[test]
    fn choosing_another_file_cancels_the_one_before() {
        let mut openings = Openings::default();
        let (first, first_token) = openings.next();
        assert!(openings.is_current(first));
        assert!(!first_token.is_cancelled());
        let (second, second_token) = openings.next();
        assert!(first_token.is_cancelled(), "its ffprobe is ended");
        assert!(!openings.is_current(first), "its answer is dropped");
        assert!(openings.is_current(second));
        assert!(!second_token.is_cancelled());
        // Opened: nothing left to cancel, the number stays.
        openings.settle();
        let (third, _) = openings.next();
        assert!(!second_token.is_cancelled(), "finished work is not touched");
        assert!(third > second);
    }

    #[test]
    fn a_file_on_disk_has_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        std::fs::write(&path, b"1234").unwrap();
        let k = FileKey::of(&path).unwrap();
        assert_eq!(k.size, 4);
        assert!(FileKey::of(&dir.path().join("none.mp4")).is_none());
    }
}
