//! Timings for finding what is slow: how long Play takes to show and sound,
//! a preview frame while scrubbing, thumbnails and waveforms, the time to the
//! window's first frame. On with Settings → «Журнал производительности» (off
//! by default) or when the program is started with `FRAMECUT_PERF=1`.
//!
//! They go to `%APPDATA%\FrameCut\perf.log`, one line each, with the seconds
//! since the start. Past [`MAX_BYTES`] the file becomes `perf.old.log` (the
//! one before is replaced) and a new one is begun.
//!
//! Off (the usual case) every call is a single load of a flag.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The log is started anew past this size.
pub const MAX_BYTES: u64 = 1024 * 1024;

static ON: AtomicBool = AtomicBool::new(false);
/// `FRAMECUT_PERF=1` was given: on whatever the setting says.
static FORCED: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();
static FILE: Mutex<Option<Log>> = Mutex::new(None);

struct Log {
    file: std::fs::File,
    path: PathBuf,
    bytes: u64,
}

/// `%APPDATA%\FrameCut\perf.log`.
pub fn path() -> Option<PathBuf> {
    Some(framecut_core::config::app_dir()?.join("perf.log"))
}

/// The file the log goes on in once `path` is full.
fn old_path(path: &std::path::Path) -> PathBuf {
    path.with_file_name("perf.old.log")
}

/// Reads `FRAMECUT_PERF`; call first thing in `main`.
pub fn init() {
    let _ = START.set(Instant::now());
    if std::env::var("FRAMECUT_PERF").is_ok_and(|v| v.trim() == "1") {
        FORCED.store(true, Ordering::Relaxed);
        set_enabled(true);
    }
}

/// The setting: opens or closes the log. Cheap when nothing changes.
pub fn set_enabled(on: bool) {
    let on = on || FORCED.load(Ordering::Relaxed);
    if on == ON.load(Ordering::Relaxed) {
        return;
    }
    let mut slot = FILE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !on {
        ON.store(false, Ordering::Relaxed);
        *slot = None;
        return;
    }
    let Some(path) = path() else { return };
    if let Some(file) = open(path) {
        *slot = Some(file);
        ON.store(true, Ordering::Relaxed);
        drop(slot);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        log(format_args!(
            "--- start {stamp} (FrameCut {})",
            env!("CARGO_PKG_VERSION")
        ));
    }
}

/// Opens `path` to append to, first moving it aside when it is full.
fn open(path: PathBuf) -> Option<Log> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
    if bytes >= MAX_BYTES {
        let _ = std::fs::rename(&path, old_path(&path));
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let bytes = file.metadata().map_or(0, |m| m.len());
    Some(Log { file, path, bytes })
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Seconds since the program started.
pub fn since_start() -> f64 {
    START.get().map_or(0.0, |s| s.elapsed().as_secs_f64())
}

/// Writes one line: `[  1.234 s] what`.
pub fn log(what: impl std::fmt::Display) {
    if !on() {
        return;
    }
    let line = format!("[{:8.3} s] {what}", since_start());
    crate::trace::trace!("perf: {line}");
    let mut slot = FILE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(log) = slot.as_mut() else { return };
    if writeln!(log.file, "{line}").is_ok() {
        log.bytes += line.len() as u64 + 1;
    }
    if log.bytes >= MAX_BYTES {
        let path = log.path.clone();
        *slot = None;
        *slot = open(path);
    }
}

/// Logs how long it lived when dropped: `name: 12.3 ms`.
pub struct Span {
    name: String,
    started: Instant,
}

impl Span {
    /// `None` while timing is off, so nothing is even formatted.
    pub fn start(name: impl FnOnce() -> String) -> Option<Self> {
        on().then(|| Self {
            name: name(),
            started: Instant::now(),
        })
    }

    pub fn ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        log(format_args!("{}: {:.1} ms", self.name, self.ms()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_moved_aside_and_begun_anew() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perf.log");
        std::fs::write(&path, vec![b'x'; MAX_BYTES as usize + 10]).unwrap();
        let log = open(path.clone()).unwrap();
        assert_eq!(log.bytes, 0, "a new file");
        assert_eq!(
            std::fs::metadata(old_path(&path)).unwrap().len(),
            MAX_BYTES + 10
        );
        // Under the limit it is appended to.
        drop(log);
        std::fs::write(&path, b"line\n").unwrap();
        assert_eq!(open(path).unwrap().bytes, 5);
    }
}
