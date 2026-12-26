//! Thumbnails of the file list and of «Недавние», made in the background by
//! a small pool of workers. Only what is on screen is asked for: the rows
//! drawn this frame go first, rows scrolled away leave the queue. Each
//! version of a file is made once; a file that fails keeps the placeholder
//! and is not tried again until it changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::SystemTime;

use eframe::egui;
use framecut_core::listthumbs::{self, DiskCache, Size, Thumb};
use framecut_core::process::lock;
use framecut_core::{CancelToken, FfTools, cache};

use crate::anim;
use crate::theme;
use crate::trace::trace;

/// However long the list, no more ffmpegs than this run at once.
const WORKERS: usize = 2;
/// Textures kept in memory; the least recently shown go first.
const MAX_TEXTURES: usize = 400;

/// One thumbnail: a version of a file, at a size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub size: Size,
}

impl Key {
    pub fn new(path: &Path, bytes: u64, modified: Option<SystemTime>, size: Size) -> Self {
        Self {
            path: path.to_path_buf(),
            bytes,
            modified,
            size,
        }
    }

    fn cache_key(&self) -> String {
        cache::key_of(&self.path, self.bytes, self.modified)
    }
}

/// What can be shown of a thumbnail now.
#[derive(Clone, Copy, Default)]
pub struct Shown {
    /// `None`: the placeholder (still being made, or no frame could be read).
    pub texture: Option<egui::TextureId>,
    pub duration: Option<f64>,
    /// How far the picture has come in over the placeholder: 0 → 1.
    pub fade: f32,
}

struct Slot {
    texture: Option<egui::TextureHandle>,
    duration: Option<f64>,
    done: bool,
    /// The frame it was last shown in.
    used: u64,
    /// When its picture arrived (egui's clock).
    born: f64,
}

#[derive(Default)]
struct Queue {
    /// Waiting, with the frame they were last asked for in.
    jobs: Vec<(Key, u64)>,
    /// Being made, each with what stops it.
    busy: HashMap<Key, CancelToken>,
    quit: bool,
}

pub struct ListThumbs {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    tx: mpsc::Sender<(Key, Thumb)>,
    rx: mpsc::Receiver<(Key, Thumb)>,
    slots: HashMap<Key, Slot>,
    /// Asked for this frame and not made yet: handed to the workers at its end.
    wanted: Vec<Key>,
    frame: u64,
    tools: Option<FfTools>,
    cache: Option<Arc<DiskCache>>,
    started: bool,
    cancel: CancelToken,
    /// This frame's clock and how long a picture takes to come in (0: at once).
    now: f64,
    fade_secs: f32,
    /// A picture drawn this frame is still coming in.
    fading: bool,
    /// Being renamed or removed: nothing reads it meanwhile.
    held: Option<PathBuf>,
}

impl ListThumbs {
    /// `tools`: `None` when ffmpeg is missing; then every file keeps the placeholder.
    /// `limit`: bytes of the whole cache (Settings → General → Data).
    pub fn new(tools: Option<FfTools>, limit: u64) -> Self {
        let (tx, rx) = mpsc::channel();
        let cache = listthumbs::default_root().map(|root| Arc::new(DiskCache::new(root, limit)));
        Self {
            shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())),
            tx,
            rx,
            slots: HashMap::new(),
            wanted: Vec::new(),
            frame: 0,
            tools,
            cache,
            started: false,
            cancel: CancelToken::new(),
            now: 0.0,
            fade_secs: 0.0,
            fading: false,
            held: None,
        }
    }

    /// Nothing reads `path` until [`Self::release`]: what does now is stopped.
    pub fn hold(&mut self, path: &Path) {
        self.held = Some(path.to_path_buf());
        let mut q = lock(&self.shared.0);
        q.jobs.retain(|(k, _)| k.path != path);
        for (_, cancel) in q.busy.iter().filter(|(k, _)| k.path == path) {
            cancel.cancel();
        }
    }

    pub fn release(&mut self) {
        self.held = None;
    }

    /// `from` is called `to` now: its pictures are the same.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        let keys: Vec<Key> = self
            .slots
            .keys()
            .filter(|k| k.path == from)
            .cloned()
            .collect();
        for key in keys {
            if let Some(slot) = self.slots.remove(&key).filter(|s| s.done) {
                let path = to.to_path_buf();
                self.slots.insert(Key { path, ..key }, slot);
            }
        }
    }

    /// The workers start with the first thumbnail asked for.
    fn start(&mut self, ctx: &egui::Context) {
        if self.started {
            return;
        }
        self.started = true;
        let Some(tools) = self.tools.clone() else {
            return;
        };
        for _ in 0..WORKERS {
            let (shared, tx, tools, cache, cancel, ctx) = (
                self.shared.clone(),
                self.tx.clone(),
                tools.clone(),
                self.cache.clone(),
                self.cancel.clone(),
                ctx.clone(),
            );
            std::thread::spawn(move || {
                while let Some((key, stop)) = next_job(&shared) {
                    let started = std::time::Instant::now();
                    let (thumb, cached) = make(&tools, cache.as_deref(), &key, &stop);
                    trace!(
                        "list thumb {:?} {}: {} in {:.0} ms",
                        key.size,
                        key.path
                            .file_name()
                            .map(|n| n.to_string_lossy())
                            .unwrap_or_default(),
                        if cached {
                            "cache"
                        } else if thumb.rgb.is_some() {
                            "ffmpeg"
                        } else {
                            "failed"
                        },
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                    lock(&shared.0).busy.remove(&key);
                    if cancel.is_cancelled() {
                        return;
                    }
                    // Stopped halfway, it says nothing of the file.
                    if stop.is_cancelled() {
                        continue;
                    }
                    if tx.send((key, thumb)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
    }

    /// Takes finished thumbnails. Call at the start of every frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.now = ctx.input(|i| i.time);
        self.fade_secs = anim::secs(ctx, anim::Kind::Ui, theme::ANIM_THUMB_MS);
        self.fading = false;
        let now = self.now;
        while let Ok((key, thumb)) = self.rx.try_recv() {
            let texture = thumb.rgb.as_ref().map(|rgb| {
                let image =
                    egui::ColorImage::from_rgb([thumb.size.0 as usize, thumb.size.1 as usize], rgb);
                ctx.load_texture("list-thumb", image, egui::TextureOptions::LINEAR)
            });
            let frame = self.frame;
            let slot = self.slots.entry(key).or_insert(Slot {
                texture: None,
                duration: None,
                done: false,
                used: frame,
                born: now,
            });
            slot.born = now;
            slot.texture = texture;
            slot.duration = thumb.duration;
            slot.done = true;
        }
        let with_texture = self.slots.values().filter(|s| s.texture.is_some()).count();
        if with_texture > MAX_TEXTURES {
            let mut by_use: Vec<(u64, Key)> = self
                .slots
                .iter()
                .filter(|(_, s)| s.texture.is_some())
                .map(|(k, s)| (s.used, k.clone()))
                .collect();
            by_use.sort_by_key(|(used, _)| *used);
            for (_, key) in by_use.into_iter().take(with_texture - MAX_TEXTURES) {
                self.slots.remove(&key);
            }
        }
    }

    /// The thumbnail of a row drawn now; asks for it if it is not made yet.
    pub fn get(&mut self, key: &Key) -> Shown {
        let frame = self.frame;
        match self.slots.get_mut(key) {
            Some(slot) => {
                slot.used = frame;
                if !slot.done && self.held.as_ref() != Some(&key.path) {
                    self.wanted.push(key.clone());
                }
                let texture = slot.texture.as_ref().map(egui::TextureHandle::id);
                let fade = match texture {
                    None => 0.0,
                    Some(_) if self.fade_secs <= 0.0 => 1.0,
                    Some(_) => theme::ease((self.now - slot.born) as f32 / self.fade_secs),
                };
                self.fading |= fade < 1.0 && texture.is_some();
                Shown {
                    texture,
                    duration: slot.duration,
                    fade,
                }
            }
            None => {
                let done = self.tools.is_none();
                self.slots.insert(
                    key.clone(),
                    Slot {
                        texture: None,
                        duration: None,
                        done,
                        used: frame,
                        born: self.now,
                    },
                );
                if !done && self.held.as_ref() != Some(&key.path) {
                    self.wanted.push(key.clone());
                }
                Shown::default()
            }
        }
    }

    /// Hands this frame's wishes to the workers: these first, in the order
    /// drawn; whatever was not asked for again (scrolled away) leaves the
    /// queue. Call at the end of every frame.
    pub fn flush(&mut self, ctx: &egui::Context) {
        if self.fading {
            ctx.request_repaint();
        }
        let wanted = std::mem::take(&mut self.wanted);
        if wanted.is_empty() && !self.started {
            return;
        }
        self.start(ctx);
        let frame = self.frame;
        let (state, wake) = &*self.shared;
        let mut q = lock(state);
        q.jobs.retain(|(_, asked)| *asked >= frame);
        for key in wanted {
            if q.busy.contains_key(&key) {
                continue;
            }
            match q.jobs.iter_mut().find(|(k, _)| *k == key) {
                Some(job) => job.1 = frame,
                None => q.jobs.push((key, frame)),
            }
        }
        let any = !q.jobs.is_empty();
        drop(q);
        if any {
            wake.notify_all();
        }
    }

    /// Forgets the thumbnails in memory before the disk cache is emptied;
    /// those on screen are made again.
    pub fn forget(&mut self) {
        lock(&self.shared.0).jobs.clear();
        self.slots.clear();
        if let Some(cache) = &self.cache {
            cache.recount();
        }
    }
    /// The limit from now on.
    pub fn set_limit(&self, limit: u64) {
        if let Some(cache) = &self.cache {
            cache.set_limit(limit);
        }
    }

    /// Thumbnails being made or waiting: for checks in tests.
    #[cfg(test)]
    fn pending(&self) -> usize {
        let q = lock(&self.shared.0);
        q.jobs.len() + q.busy.len()
    }
}

impl Drop for ListThumbs {
    fn drop(&mut self) {
        self.cancel.cancel();
        {
            let mut q = lock(&self.shared.0);
            q.quit = true;
            q.busy.values().for_each(CancelToken::cancel);
        }
        self.shared.1.notify_all();
    }
}

/// The most recently asked-for job with what stops it, or `None` once the
/// store is gone.
fn next_job(shared: &(Mutex<Queue>, Condvar)) -> Option<(Key, CancelToken)> {
    let (state, wake) = shared;
    let mut q = lock(state);
    loop {
        if q.quit {
            return None;
        }
        // The newest wish first; among equals the one drawn first (higher up).
        let best = q
            .jobs
            .iter()
            .enumerate()
            .max_by_key(|(k, (_, asked))| (*asked, std::cmp::Reverse(*k)))
            .map(|(k, _)| k);
        if let Some(k) = best {
            let (key, _) = q.jobs.remove(k);
            let stop = CancelToken::new();
            q.busy.insert(key.clone(), stop.clone());
            return Some((key, stop));
        }
        q = wake
            .wait(q)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

/// From the disk cache (then `true`), or made and saved there. A file that
/// is not there (gone, a drive unplugged) is not written down as failed: it
/// may come back.
fn make(
    tools: &FfTools,
    cache: Option<&DiskCache>,
    key: &Key,
    cancel: &CancelToken,
) -> (Thumb, bool) {
    let name = key.cache_key();
    if let Some(thumb) = cache.and_then(|c| c.read(&name, key.size)) {
        return (thumb, true);
    }
    let span = crate::perf::Span::start(|| format!("list thumbnail {}", key.path.display()));
    let thumb = listthumbs::make(tools, &key.path, key.size, cancel);
    drop(span);
    if let Some(cache) = cache
        && !cancel.is_cancelled()
        && key.path.is_file()
    {
        let _ = cache.write(&name, key.size, &thumb);
    }
    (thumb, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> Key {
        Key::new(Path::new(name), 1, None, Size::List)
    }

    #[test]
    fn rows_scrolled_away_leave_the_queue_and_the_newest_go_first() {
        // No ffmpeg: nothing runs, so the queue can be looked at.
        let mut thumbs = ListThumbs::new(None, 1 << 20);
        let ctx = egui::Context::default();
        thumbs.poll(&ctx);
        assert!(thumbs.get(&key("a.mp4")).texture.is_none());
        thumbs.flush(&ctx);
        // Without tools nothing is queued: the placeholder stays.
        assert_eq!(thumbs.pending(), 0);

        let shared: (Mutex<Queue>, Condvar) = Default::default();
        lock(&shared.0).jobs = vec![
            (key("old.mp4"), 3),
            (key("top.mp4"), 7),
            (key("below.mp4"), 7),
        ];
        let next = || next_job(&shared).map(|(k, _)| k);
        assert_eq!(next(), Some(key("top.mp4")));
        assert_eq!(next(), Some(key("below.mp4")));
        assert!(lock(&shared.0).busy.contains_key(&key("top.mp4")));
        assert_eq!(next(), Some(key("old.mp4")));
    }

    #[test]
    fn a_held_file_is_not_read_and_keeps_its_picture_under_a_new_name() {
        let mut thumbs = ListThumbs::new(None, 1 << 20);
        thumbs.started = true;
        thumbs.tools = Some(FfTools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        });
        let ctx = egui::Context::default();
        let ask = |thumbs: &mut ListThumbs| {
            thumbs.poll(&ctx);
            thumbs.get(&key("a.mp4"));
            thumbs.get(&key("b.mp4"));
            thumbs.flush(&ctx);
        };
        ask(&mut thumbs);
        let shared = thumbs.shared.clone();
        let (made, stop) = next_job(&shared).unwrap();
        assert_eq!(made, key("a.mp4"));
        thumbs.hold(Path::new("a.mp4"));
        assert!(stop.is_cancelled());
        lock(&shared.0).busy.clear();
        ask(&mut thumbs);
        assert_eq!(next_job(&shared).unwrap().0, key("b.mp4"));
        assert_eq!(thumbs.pending(), 1, "only the other file");
        thumbs.release();
        ask(&mut thumbs);
        let (_, stop) = next_job(&shared).unwrap();
        assert!(!stop.is_cancelled());
        // Its picture is there under the new name.
        let slot = thumbs.slots.get_mut(&key("a.mp4")).unwrap();
        (slot.done, slot.duration) = (true, Some(7.0));
        thumbs.renamed(Path::new("a.mp4"), Path::new("c.mp4"));
        assert_eq!(thumbs.get(&key("c.mp4")).duration, Some(7.0));
        assert!(!thumbs.slots.contains_key(&key("a.mp4")));
    }

    #[test]
    fn the_queue_keeps_only_what_was_drawn_last() {
        let mut thumbs = ListThumbs::new(None, 1 << 20);
        // As if ffmpeg were there, without starting workers.
        thumbs.started = true;
        thumbs.tools = Some(FfTools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        });
        let ctx = egui::Context::default();
        thumbs.poll(&ctx);
        for name in ["1.mp4", "2.mp4", "3.mp4"] {
            thumbs.get(&key(name));
        }
        thumbs.flush(&ctx);
        assert_eq!(thumbs.pending(), 3);
        // Scrolled: only "3" is still on screen, "4" came in.
        thumbs.poll(&ctx);
        thumbs.get(&key("3.mp4"));
        thumbs.get(&key("4.mp4"));
        thumbs.flush(&ctx);
        thumbs.poll(&ctx);
        thumbs.get(&key("4.mp4"));
        thumbs.flush(&ctx);
        let jobs: Vec<String> = lock(&thumbs.shared.0)
            .jobs
            .iter()
            .map(|(k, _)| k.path.display().to_string())
            .collect();
        assert_eq!(jobs, ["4.mp4"]);
    }
}
