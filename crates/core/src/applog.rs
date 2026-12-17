//! The program's journal: `%APPDATA%\FrameCut\logs\framecut.log`.
//!
//! Lines of three levels (info, warn, error): a file opened, each ffmpeg and
//! ffprobe run that matters with its command and exit code, the end of its
//! error output when it failed, disk errors, crashes. A thread of its own
//! writes them through a buffer, so a call costs a formatted string and a
//! send. Past [`MAX_BYTES`] the file becomes `framecut.1.log`, the older ones
//! move up a number and the fifth goes: at most [`FILES`] files.
//!
//! Before [`init`] (and in tests) lines go nowhere but the last few kept in
//! memory for a report ([`recent`]).

use std::collections::VecDeque;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::process::lock;

/// A file is begun anew past this size.
pub const MAX_BYTES: u64 = 1024 * 1024;
/// The current file and the older ones kept.
pub const FILES: usize = 5;
/// The name of the current file.
pub const FILE_NAME: &str = "framecut.log";
/// Lines kept in memory for a report.
const RECENT: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

enum Message {
    Line(String),
    /// Everything sent before is on the disk; then the reply.
    Flush(Sender<()>),
}

static WRITER: OnceLock<Mutex<Sender<Message>>> = OnceLock::new();
static LAST: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// `%APPDATA%\FrameCut\logs`.
pub fn dir() -> Option<PathBuf> {
    Some(crate::config::app_dir()?.join("logs"))
}

/// Starts writing to `dir`; once per program. False when the folder cannot
/// be made: lines then stay in memory only.
pub fn init(dir: &Path) -> bool {
    if WRITER.get().is_some() {
        return true;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let (tx, rx) = mpsc::channel();
    let dir = dir.to_path_buf();
    let started = std::thread::Builder::new()
        .name("journal".into())
        .spawn(move || write_lines(&dir, rx))
        .is_ok();
    started && WRITER.set(Mutex::new(tx)).is_ok()
}

/// `2026-12-17 19:48:42.123`, by the local clock.
fn now() -> String {
    let s = crate::export::Stamp::now();
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_millis());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{millis:03}",
        s.year, s.month, s.day, s.hour, s.minute, s.second
    )
}

/// Writes one line (or several, for a text with line breaks).
pub fn write(level: Level, what: impl fmt::Display) {
    let text = what.to_string();
    let line = format!(
        "{} {} {}",
        now(),
        level.label(),
        text.trim_end().replace('\n', "\n    ")
    );
    {
        let mut last = lock(&LAST);
        if last.len() >= RECENT {
            last.pop_front();
        }
        last.push_back(line.clone());
    }
    if let Some(tx) = WRITER.get() {
        let _ = lock(tx).send(Message::Line(line));
    }
}

pub fn info(what: impl fmt::Display) {
    write(Level::Info, what);
}

pub fn warn(what: impl fmt::Display) {
    write(Level::Warn, what);
}

pub fn error(what: impl fmt::Display) {
    write(Level::Error, what);
}

/// The last lines written in this run, oldest first.
pub fn recent(count: usize) -> Vec<String> {
    // A crash may come while another thread is writing: then without them.
    let Ok(last) = LAST.try_lock() else {
        return Vec::new();
    };
    last.iter()
        .skip(last.len().saturating_sub(count))
        .cloned()
        .collect()
}

/// Waits up to `patience` until what was written so far is on the disk (a
/// crash is about to end the program).
pub fn flush(patience: Duration) {
    let Some(tx) = WRITER.get() else { return };
    let (done, wait) = mpsc::channel();
    if lock(tx).send(Message::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(patience);
    }
}

/// The last `count` lines of `text`, for an error output in the journal.
pub fn tail(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// `framecut.log`, `framecut.1.log` … `framecut.4.log`.
pub fn file_name(n: usize) -> String {
    if n == 0 {
        FILE_NAME.to_string()
    } else {
        format!("framecut.{n}.log")
    }
}

/// The current file is full: each file moves up a number, the oldest goes.
fn rotate(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(file_name(FILES - 1)));
    for n in (0..FILES - 1).rev() {
        let _ = std::fs::rename(dir.join(file_name(n)), dir.join(file_name(n + 1)));
    }
}

fn open(dir: &Path) -> Option<(std::io::BufWriter<std::fs::File>, u64)> {
    let path = dir.join(FILE_NAME);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        rotate(dir);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let size = file.metadata().map_or(0, |m| m.len());
    Some((std::io::BufWriter::new(file), size))
}

fn write_lines(dir: &Path, rx: Receiver<Message>) {
    let mut out = open(dir);
    while let Ok(first) = rx.recv() {
        // All that waits is written at once, then flushed once.
        let mut next = Some(first);
        while let Some(message) = next.take().or_else(|| rx.try_recv().ok()) {
            match message {
                Message::Line(line) => {
                    if out.is_none() {
                        out = open(dir);
                    }
                    let Some((file, size)) = out.as_mut() else {
                        continue;
                    };
                    if writeln!(file, "{line}").is_ok() {
                        *size += line.len() as u64 + 1;
                    }
                    if *size >= MAX_BYTES {
                        let _ = file.flush();
                        // Closed before it is renamed.
                        drop(out.take());
                        rotate(dir);
                        out = open(dir);
                    }
                }
                Message::Flush(done) => {
                    if let Some((file, _)) = out.as_mut() {
                        let _ = file.flush();
                    }
                    let _ = done.send(());
                }
            }
        }
        if let Some((file, _)) = out.as_mut() {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_rotated_and_no_more_than_five_kept() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..FILES {
            std::fs::write(dir.path().join(file_name(n)), format!("file {n}")).unwrap();
        }
        rotate(dir.path());
        // framecut.log became framecut.1.log, …; the fifth was dropped.
        assert!(!dir.path().join(FILE_NAME).exists());
        for n in 1..FILES {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(file_name(n))).unwrap(),
                format!("file {}", n - 1)
            );
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), FILES - 1);
    }

    #[test]
    fn a_full_file_is_rotated_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE_NAME), vec![b'x'; MAX_BYTES as usize]).unwrap();
        let (mut file, size) = open(dir.path()).unwrap();
        assert_eq!(size, 0);
        writeln!(file, "new").unwrap();
        drop(file);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            "new\n"
        );
        assert_eq!(
            std::fs::metadata(dir.path().join(file_name(1)))
                .unwrap()
                .len(),
            MAX_BYTES
        );
    }

    #[test]
    fn the_writer_thread_writes_flushes_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let writer = std::thread::spawn(move || write_lines(&path, rx));
        let long = "y".repeat(1000);
        for _ in 0..1100 {
            tx.send(Message::Line(long.clone())).unwrap();
        }
        let (done, wait) = mpsc::channel();
        tx.send(Message::Flush(done)).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        drop(tx);
        writer.join().unwrap();
        let first = std::fs::metadata(dir.path().join(file_name(1)))
            .unwrap()
            .len();
        let current = std::fs::metadata(dir.path().join(FILE_NAME)).unwrap().len();
        assert!((MAX_BYTES..MAX_BYTES + 1002).contains(&first), "{first}");
        assert_eq!(first + current, 1100 * 1001);
    }

    #[test]
    fn recent_lines_and_tails() {
        write(Level::Warn, "first\nsecond");
        let last = recent(1);
        assert!(last[0].contains("WARN  first\n    second"), "{last:?}");
        assert_eq!(tail("a\n\nb\nc\nd\n", 2), "c\nd");
        assert_eq!(tail("one", 40), "one");
    }
}
