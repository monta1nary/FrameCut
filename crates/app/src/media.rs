//! An opened file and everything computed about it in the background: preview
//! frames, the frame index, waveforms and thumbnails.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use framecut_core::cache::{self, MediaCache};
use framecut_core::decode::{self, Picture, Seek};
use framecut_core::frames::{self, FrameIndex};
use framecut_core::i18n::t;
use framecut_core::probe::{self, Pacing};
use framecut_core::process::{self, lock};
use framecut_core::sizes::{self, SizeIndex};
use framecut_core::waveform::{self, Waveform};
use framecut_core::{CancelToken, FfTools, MediaInfo, config, thumbs};

use crate::trace::trace;

/// Work about a file waits for its first picture this long at most: the
/// first picture comes first, the waveform and the frame index after it.
pub const AFTER_FIRST_FRAME: Duration = Duration::from_secs(2);

/// Opens once and stays open: what waits on it goes on.
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    wake: Condvar,
}

impl Gate {
    pub fn open(&self) {
        *lock(&self.open) = true;
        self.wake.notify_all();
    }

    pub fn is_open(&self) -> bool {
        *lock(&self.open)
    }

    /// Waits until it opens, `at_most` this long. Returns whether it opened.
    pub fn wait(&self, at_most: Duration) -> bool {
        let guard = lock(&self.open);
        let (guard, _) = self
            .wake
            .wait_timeout_while(guard, at_most, |open| !*open)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }
}

/// A file's size and time of its last change; `None`: it is not there.
type FileStamp = Option<(u64, Option<SystemTime>)>;

fn file_stamp(path: &std::path::Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// What ffprobe could not tell of the frames of the open file: it is not
/// asked again until the file changes. (Opened anew, a file has a new one.)
#[derive(Debug, Default)]
struct Unread {
    /// The file it could not read.
    stamp: FileStamp,
    /// ffprobe failed: it is not asked about any part of the file.
    failed: bool,
    /// Parts where it found no frames to begin with (the latest ones).
    parts: Vec<(f64, f64)>,
    /// When the file was last looked at for a change.
    looked: Option<Instant>,
}

impl Unread {
    /// The file is looked at for a change this often at most, and only while
    /// something wants its frames.
    const LOOK_EVERY: Duration = Duration::from_secs(2);
    const PARTS: usize = 64;

    fn has(&self, (from, to): (f64, f64)) -> bool {
        self.failed || self.parts.iter().any(|&(a, b)| a <= from && to <= b)
    }

    /// Whether the thread is to be woken for `part` now: always when nothing
    /// is known against it, else to look whether the file has changed.
    fn wakes(&mut self, part: (f64, f64), now: Instant) -> bool {
        if !self.has(part) {
            return true;
        }
        let due = self
            .looked
            .is_none_or(|at| now.saturating_duration_since(at) >= Self::LOOK_EVERY);
        if due {
            self.looked = Some(now);
        }
        due
    }

    /// Whether ffprobe is to be asked about `part` of the file as it is now
    /// (`stamp`): a changed one starts anew.
    fn asks(&mut self, part: (f64, f64), stamp: FileStamp) -> bool {
        if self.stamp != stamp {
            *self = Self {
                stamp,
                ..Self::default()
            };
        }
        !self.has(part)
    }

    /// ffprobe was asked about `part` and failed.
    fn fail(&mut self, now: Instant) {
        self.failed = true;
        self.looked = Some(now);
    }

    /// It answered, but `part` is not known after it either.
    fn nothing_in(&mut self, part: (f64, f64), now: Instant) {
        if self.parts.len() == Self::PARTS {
            self.parts.remove(0);
        }
        self.parts.push(part);
        self.looked = Some(now);
    }
}

/// The thread that reads the frame index around the places the user looks
/// at, with `read`; `shown` after each read.
fn read_windows(
    windows: &Latest<(f64, f64)>,
    index: &Mutex<FrameIndex>,
    unread: &Mutex<Unread>,
    path: &std::path::Path,
    cancel: &CancelToken,
    mut read: impl FnMut(f64, f64) -> anyhow::Result<frames::Window>,
    shown: impl Fn(),
) {
    while let Some(part) = windows.take() {
        let (from, to) = part;
        if lock(index).is_covered(from, to) || !lock(unread).asks(part, file_stamp(path)) {
            continue;
        }
        match read(from, to) {
            Ok(w) => {
                let known = {
                    let mut index = lock(index);
                    index.insert(&w.packets, w.range);
                    index.is_covered(from, to)
                };
                if !known {
                    lock(unread).nothing_in(part, Instant::now());
                }
            }
            Err(_) if cancel.is_cancelled() => return,
            Err(e) => {
                trace!("index: {from:.1}-{to:.1} s not read, not asked again: {e}");
                lock(unread).fail(Instant::now());
            }
        }
        shown();
    }
}

/// Milliseconds since `since`, for the performance log.
fn ms_since(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// Requests that wait for the newest one only.
struct Latest<T> {
    state: Mutex<LatestState<T>>,
    wake: Condvar,
}

struct LatestState<T> {
    pending: Option<T>,
    quit: bool,
}

impl<T> Latest<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(LatestState {
                pending: None,
                quit: false,
            }),
            wake: Condvar::new(),
        })
    }

    fn put(&self, value: T) {
        lock(&self.state).pending = Some(value);
        self.wake.notify_all();
    }

    fn quit(&self) {
        lock(&self.state).quit = true;
        self.wake.notify_all();
    }

    /// Like [`Self::take`], giving up after `wait`.
    fn take_for(&self, wait: std::time::Duration) -> Taken<T> {
        let mut state = lock(&self.state);
        let until = std::time::Instant::now() + wait;
        loop {
            if state.quit {
                return Taken::Quit;
            }
            if let Some(value) = state.pending.take() {
                return Taken::Value(value);
            }
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Taken::Idle;
            }
            state = self
                .wake
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// Blocks until there is a request; `None` when quitting.
    fn take(&self) -> Option<T> {
        let mut state = lock(&self.state);
        loop {
            if state.quit {
                return None;
            }
            if let Some(value) = state.pending.take() {
                return Some(value);
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

/// What [`Latest::take_for`] found.
enum Taken<T> {
    Value(T),
    Idle,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameRequest {
    /// Identifies the picture: milliseconds of the frame it shows.
    pub key: i64,
    pub t: f64,
    pub seek: Seek,
    /// The size and scaling (see [`framecut_core::preview::still_out`]).
    pub out: decode::Out,
}

pub struct FrameResult {
    pub request: FrameRequest,
    pub picture: Picture,
}

/// Decodes single preview frames. Only the newest request matters: older pending
/// requests are dropped, and a running one is cancelled when the new one is far
/// away from it (a jump). Nearby requests (scrubbing, stepping) let the running
/// one finish, so the picture keeps updating while the mouse moves.
pub struct FrameService {
    requests: Arc<Latest<FrameRequest>>,
    running: Arc<Mutex<Option<(f64, CancelToken)>>>,
    results: mpsc::Receiver<FrameResult>,
}

/// Running requests further away than this are cancelled by a new one.
const JUMP: f64 = 2.0;

/// An ffmpeg that has given the picture on screen and waits to give the next
/// ones (see [`decode::FramePipe`]), and the time of the frame it gave last.
struct Stepper {
    pipe: decode::FramePipe,
    out: decode::Out,
    at: f64,
}

/// A step forward of at most this many frames is read from the waiting ffmpeg.
const MAX_STEP: usize = 10;
/// The waiting ffmpeg goes after this long without a step.
const STEPPER_IDLE: std::time::Duration = std::time::Duration::from_secs(10);

/// The exact picture a request asks for: from the waiting ffmpeg when it is a
/// few frames ahead of the last one, else from a new one (which then waits).
fn exact_frame(
    stepper: &mut Option<Stepper>,
    tools: &FfTools,
    info: &MediaInfo,
    index: &Mutex<FrameIndex>,
    request: FrameRequest,
    cancel: &CancelToken,
) -> Option<Picture> {
    // Requests aim half a millisecond before the frame's time.
    let target = request.t + 0.0005;
    if let Some(s) = stepper.as_mut()
        && s.out == request.out
    {
        let ahead = {
            let index = lock(index);
            (1..=MAX_STEP).find(|&n| {
                index
                    .step(s.at, n as isize)
                    .is_some_and(|f| (f - target).abs() < 0.0015)
            })
        };
        if let Some(n) = ahead
            && s.pipe.skip(n - 1)
            && let Some(picture) = s.pipe.next_picture()
        {
            s.at = target;
            return Some(picture);
        }
    }
    *stepper = None;
    if let Ok(mut pipe) = decode::FramePipe::spawn(tools, info, request.t, request.out, cancel)
        && let Some(picture) = pipe.next_picture()
    {
        let at = lock(index).frame_at(target).unwrap_or(target);
        *stepper = Some(Stepper {
            pipe,
            out: request.out,
            at,
        });
        return Some(picture);
    }
    // Past the last frame: the single decode looks a little earlier.
    decode::frame(
        tools,
        info,
        request.t,
        Seek::Exact,
        request.out,
        false,
        cancel,
    )
    .ok()
    .flatten()
}

impl FrameService {
    fn new(
        tools: FfTools,
        info: Arc<MediaInfo>,
        index: Arc<Mutex<FrameIndex>>,
        ctx: egui::Context,
    ) -> Self {
        let requests = Latest::<FrameRequest>::new();
        let running: Arc<Mutex<Option<(f64, CancelToken)>>> = Arc::new(Mutex::new(None));
        let (tx, results) = mpsc::channel();
        let (req, run) = (requests.clone(), running.clone());
        std::thread::spawn(move || {
            let mut stepper: Option<Stepper> = None;
            loop {
                let request = match req.take_for(STEPPER_IDLE) {
                    Taken::Quit => break,
                    // Nobody stepped for a while: the waiting ffmpeg goes.
                    Taken::Idle => {
                        stepper = None;
                        continue;
                    }
                    Taken::Value(r) => r,
                };
                let token = CancelToken::new();
                *lock(&run) = Some((request.t, token.clone()));
                let span = crate::perf::Span::start(|| {
                    format!("preview frame {:?} at {:.3} s", request.seek, request.t)
                });
                let picture = match request.seek {
                    Seek::Exact => {
                        exact_frame(&mut stepper, &tools, &info, &index, request, &token)
                    }
                    Seek::Keyframe => {
                        stepper = None;
                        decode::frame(
                            &tools,
                            &info,
                            request.t,
                            request.seek,
                            request.out,
                            false,
                            &token,
                        )
                        .ok()
                        .flatten()
                    }
                };
                drop(span);
                *lock(&run) = None;
                if let Some(picture) = picture {
                    if tx.send(FrameResult { request, picture }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Self {
            requests,
            running,
            results,
        }
    }
    pub fn request(&self, request: FrameRequest) {
        if let Some((t, token)) = lock(&self.running).as_ref()
            && (t - request.t).abs() > JUMP
        {
            token.cancel();
        }
        self.requests.put(request);
    }

    pub fn try_recv(&self) -> Option<FrameResult> {
        self.results.try_recv().ok()
    }
}

impl FrameService {
    fn stop(&self) {
        self.requests.quit();
        if let Some((_, token)) = lock(&self.running).as_ref() {
            token.cancel();
        }
    }
}

impl Drop for FrameService {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A thumbnail on the frame grid: frame number and whether it is exact.
pub type ThumbKey = (u64, bool);

struct ThumbQueue {
    wanted: VecDeque<ThumbKey>,
    in_flight: HashSet<ThumbKey>,
    quit: bool,
}

pub struct ThumbStore {
    queue: Arc<(Mutex<ThumbQueue>, Condvar)>,
    /// Thumbnails read from the disk cache and made anew, for the log.
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
    /// When the file was chosen, and the steps logged so far: asked, first
    /// one there, all of the first screen there.
    opened: Instant,
    marks: u8,
    results: mpsc::Receiver<(ThumbKey, Option<egui::ColorImage>)>,
    textures: HashMap<ThumbKey, (egui::TextureHandle, u64)>,
    failed: HashSet<ThumbKey>,
    last_wanted: Vec<ThumbKey>,
    clock: u64,
    pub size: (u32, u32),
    cancel: CancelToken,
}

/// However many thumbnails are wanted, no more ffmpegs than this make them.
const THUMB_WORKERS: usize = 2;

/// The thumbnails a worker makes next: the first one wanted (the most
/// important) and after it more of the same kind (exact pictures or
/// keyframes), up to [`thumbs::BATCH`], none that another worker has.
fn take_batch(q: &mut ThumbQueue) -> Vec<ThumbKey> {
    let mut batch: Vec<ThumbKey> = Vec::new();
    while batch.len() < thumbs::BATCH {
        let Some(&key) = q.wanted.front() else { break };
        if batch.first().is_some_and(|first| first.1 != key.1) {
            break;
        }
        q.wanted.pop_front();
        if q.in_flight.insert(key) {
            batch.push(key);
        }
    }
    batch
}

/// What of `keys` (most important first) is still to be made, in that order.
fn still_wanted(
    keys: &[ThumbKey],
    have: impl Fn(&ThumbKey) -> bool,
    failed: &HashSet<ThumbKey>,
) -> VecDeque<ThumbKey> {
    keys.iter()
        .filter(|k| !have(k) && !failed.contains(k))
        .copied()
        .collect()
}
const MAX_THUMB_TEXTURES: usize = 600;

impl ThumbStore {
    fn new(
        tools: FfTools,
        info: Arc<MediaInfo>,
        cache: Option<MediaCache>,
        ctx: egui::Context,
        opened: Instant,
    ) -> Self {
        let hits = Arc::new(AtomicU64::new(0));
        let misses = Arc::new(AtomicU64::new(0));
        let queue = Arc::new((
            Mutex::new(ThumbQueue {
                wanted: VecDeque::new(),
                in_flight: HashSet::new(),
                quit: false,
            }),
            Condvar::new(),
        ));
        let (tx, results) = mpsc::channel();
        let cancel = CancelToken::new();
        let fps = info.video.fps();
        for _ in 0..THUMB_WORKERS {
            let (queue, tx, tools, info, cache, ctx, cancel) = (
                queue.clone(),
                tx.clone(),
                tools.clone(),
                info.clone(),
                cache.clone(),
                ctx.clone(),
                cancel.clone(),
            );
            let (hits, misses) = (hits.clone(), misses.clone());
            std::thread::spawn(move || {
                loop {
                    let batch = {
                        let (state, wake) = &*queue;
                        let mut q = lock(state);
                        loop {
                            if q.quit {
                                return;
                            }
                            let batch = take_batch(&mut q);
                            if !batch.is_empty() {
                                break batch;
                            }
                            q = wake
                                .wait(q)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    // From the disk cache what is there; the rest with one ffmpeg.
                    let mut jpegs: Vec<Option<Vec<u8>>> = batch
                        .iter()
                        .map(|&(frame, exact)| {
                            cache
                                .as_ref()
                                .and_then(|c| c.read(&thumbs::cache_name(frame, exact)))
                        })
                        .collect();
                    let missing: Vec<usize> =
                        (0..batch.len()).filter(|&i| jpegs[i].is_none()).collect();
                    hits.fetch_add((batch.len() - missing.len()) as u64, Ordering::Relaxed);
                    misses.fetch_add(missing.len() as u64, Ordering::Relaxed);
                    if !missing.is_empty() {
                        let exact = batch[0].1;
                        let times: Vec<f64> =
                            missing.iter().map(|&i| batch[i].0 as f64 / fps).collect();
                        let _span = crate::perf::Span::start(|| {
                            format!(
                                "timeline thumbnails {:?} (exact: {exact}), one ffmpeg",
                                missing.iter().map(|&i| batch[i].0).collect::<Vec<_>>()
                            )
                        });
                        let made = thumbs::grab_many(&tools, &info, &times, exact, &cancel)
                            .unwrap_or_default();
                        for (&i, jpeg) in missing.iter().zip(made) {
                            if let (Some(c), Some(bytes)) = (&cache, &jpeg) {
                                let _ = c.write(&thumbs::cache_name(batch[i].0, exact), bytes);
                            }
                            jpegs[i] = jpeg;
                        }
                    }
                    for (key, jpeg) in batch.into_iter().zip(jpegs) {
                        let image = jpeg.and_then(|bytes| {
                            let img = image::load_from_memory_with_format(
                                &bytes,
                                image::ImageFormat::Jpeg,
                            )
                            .ok()?
                            .to_rgba8();
                            Some(egui::ColorImage::from_rgba_unmultiplied(
                                [img.width() as usize, img.height() as usize],
                                img.as_raw(),
                            ))
                        });
                        lock(&queue.0).in_flight.remove(&key);
                        if cancel.is_cancelled() || tx.send((key, image)).is_err() {
                            return;
                        }
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            queue,
            hits,
            misses,
            opened,
            marks: 0,
            results,
            textures: HashMap::new(),
            failed: HashSet::new(),
            last_wanted: Vec::new(),
            clock: 0,
            size: thumbs::size(&info),
            cancel,
        }
    }

    /// Takes finished thumbnails. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.clock += 1;
        let mut came = false;
        while let Ok((key, image)) = self.results.try_recv() {
            came = true;
            match image {
                Some(image) => {
                    let texture = ctx.load_texture(
                        format!("thumb {key:?}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.textures.insert(key, (texture, self.clock));
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
        if came && self.marks == 1 {
            self.marks = 2;
            crate::perf::log(format_args!(
                "open: thumbs_first_ready at {:.0} ms",
                ms_since(self.opened)
            ));
        }
        if self.marks == 2 && {
            let q = lock(&self.queue.0);
            q.wanted.is_empty() && q.in_flight.is_empty()
        } {
            self.marks = 3;
            crate::perf::log(format_args!(
                "open: thumbs_all_ready at {:.0} ms, {} pictures; cache_hits {}, cache_misses {}",
                ms_since(self.opened),
                self.textures.len(),
                self.hits.load(Ordering::Relaxed),
                self.misses.load(Ordering::Relaxed)
            ));
        }
        if self.textures.len() > MAX_THUMB_TEXTURES {
            let mut by_age: Vec<(u64, ThumbKey)> = self
                .textures
                .iter()
                .map(|(k, (_, used))| (*used, *k))
                .collect();
            by_age.sort_unstable();
            for (_, key) in by_age.iter().take(self.textures.len() - MAX_THUMB_TEXTURES) {
                self.textures.remove(key);
            }
        }
    }

    /// Replaces the queue with what is visible now, most important first.
    pub fn want(&mut self, keys: Vec<ThumbKey>) {
        if keys == self.last_wanted {
            return;
        }
        let missing = still_wanted(&keys, |k| self.textures.contains_key(k), &self.failed);
        self.last_wanted = keys;
        if self.marks == 0 && !missing.is_empty() {
            self.marks = 1;
            crate::perf::log(format_args!(
                "open: thumbs_started at {:.0} ms, {} wanted",
                ms_since(self.opened),
                missing.len()
            ));
        }
        let (state, wake) = &*self.queue;
        lock(state).wanted = missing;
        wake.notify_all();
    }

    /// Lets the pictures go after a long idle time: they are read again
    /// from the disk cache when the timeline is next drawn.
    pub fn unload(&mut self) {
        self.textures.clear();
        self.last_wanted.clear();
    }

    /// No thumbnails are made any more, so none asks for a frame.
    pub fn stop(&self) {
        self.cancel.cancel();
        lock(&self.queue.0).quit = true;
        self.queue.1.notify_all();
    }

    pub fn get(&mut self, key: ThumbKey) -> Option<egui::TextureId> {
        let (texture, used) = self.textures.get_mut(&key)?;
        *used = self.clock;
        Some(texture.id())
    }
}

impl Drop for ThumbStore {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An open file.
pub struct Media {
    pub info: Arc<MediaInfo>,
    pub index: Arc<Mutex<FrameIndex>>,
    /// Every packet's size, once the whole file is read.
    pub sizes: Arc<OnceLock<SizeIndex>>,
    /// Reading the packet sizes failed: estimates stay on average bitrates.
    pub sizes_failed: Arc<AtomicBool>,
    pub waveform: Arc<Mutex<Waveform>>,
    /// What the background analysis is doing, for the status line.
    pub status: Arc<Mutex<String>>,
    /// This video's folder in the disk cache: «Очистить» leaves it.
    pub cache_dir: Option<std::path::PathBuf>,
    /// Whether frames come at a steady rate: set once known, from the stated
    /// rates or a sample of the first packets; `None` inside when it cannot be told.
    pub pacing: Arc<OnceLock<Option<Pacing>>>,
    pub frames: FrameService,
    pub thumbs: ThumbStore,
    windows: Arc<Latest<(f64, f64)>>,
    unread: Arc<Mutex<Unread>>,
    cancel: CancelToken,
    /// Opens with the first picture shown: the waveform, the frame index and
    /// the frame pacing wait for it (at most [`AFTER_FIRST_FRAME`]).
    pub first_frame: Arc<Gate>,
    /// When the file was chosen, for the performance log.
    pub opened: Instant,
}

impl Media {
    /// `cache_limit`: bytes the whole disk cache may take; `opened`: when
    /// the file was chosen.
    pub fn new(
        tools: &FfTools,
        info: MediaInfo,
        ctx: &egui::Context,
        cache_limit: u64,
        opened: Instant,
    ) -> Self {
        let info = Arc::new(info);
        let first_frame = Arc::new(Gate::default());
        let root = config::cache_root();
        let cache = root
            .as_ref()
            .and_then(|root| MediaCache::open(root, &info.path).ok());
        // The limit is kept away from the window: removing can take a while.
        if let Some(root) = root {
            let keep = cache.as_ref().map(|c| c.dir().to_path_buf());
            process::spawn_background("cache limit", move || {
                let freed = cache::enforce_limit(&root, cache_limit, keep.as_deref());
                if freed > 0 {
                    crate::perf::log(format_args!("cache: {freed} bytes over the limit removed"));
                }
            });
        }
        let cache_dir = cache.as_ref().map(|c| c.dir().to_path_buf());
        let index = Arc::new(Mutex::new(FrameIndex::default()));
        let sizes = Arc::new(OnceLock::new());
        let sizes_failed = Arc::new(AtomicBool::new(false));
        let waveform = Arc::new(Mutex::new(Waveform::new(info.audio.len())));
        let status = Arc::new(Mutex::new(String::new()));
        let cancel = CancelToken::new();

        // Whole-file analysis: waveforms first (visible), then the frame
        // index; after the first picture, which needs the disk and the
        // processor more.
        {
            let gate = first_frame.clone();
            let (tools, info, cache, index, sizes, sizes_failed, waveform, status, cancel, ctx) = (
                tools.clone(),
                info.clone(),
                cache.clone(),
                index.clone(),
                sizes.clone(),
                sizes_failed.clone(),
                waveform.clone(),
                status.clone(),
                cancel.clone(),
                ctx.clone(),
            );
            std::thread::spawn(move || {
                gate.wait(AFTER_FIRST_FRAME);
                if cancel.is_cancelled() {
                    return;
                }
                let indexes = Indexes {
                    frames: &index,
                    sizes: &sizes,
                    sizes_failed: &sizes_failed,
                };
                analyse(
                    &tools,
                    &info,
                    cache.as_ref(),
                    indexes,
                    &waveform,
                    &status,
                    &cancel,
                    &ctx,
                    opened,
                );
            });
        }

        // Steady or variable frame rate: the stated rates tell at once when
        // they disagree; otherwise a sample of the first packets, once per file.
        let pacing = Arc::new(OnceLock::new());
        {
            let gate = first_frame.clone();
            let (tools, info, cache, pacing, cancel, ctx) = (
                tools.clone(),
                info.clone(),
                cache.clone(),
                pacing.clone(),
                cancel.clone(),
                ctx.clone(),
            );
            process::spawn_background("frame pacing", move || {
                gate.wait(AFTER_FIRST_FRAME);
                if pacing.get().is_some() {
                    return;
                }
                let found = find_pacing(&tools, &info, cache.as_ref(), &cancel);
                if !cancel.is_cancelled() {
                    let _ = pacing.set(found);
                    ctx.request_repaint();
                }
            });
        }

        // Index windows around the places the user looks at.
        let windows: Arc<Latest<(f64, f64)>> = Latest::new();
        let unread = Arc::new(Mutex::new(Unread::default()));
        {
            let (tools, info, index, windows, unread, cancel, ctx) = (
                tools.clone(),
                info.clone(),
                index.clone(),
                windows.clone(),
                unread.clone(),
                cancel.clone(),
                ctx.clone(),
            );
            std::thread::spawn(move || {
                read_windows(
                    &windows,
                    &index,
                    &unread,
                    &info.path,
                    &cancel,
                    |from, to| frames::read_window(&tools, &info, from, to, &cancel),
                    || ctx.request_repaint(),
                );
            });
        }

        Self {
            // No hardware decoding: slower for single frames (device set-up per
            // process). Measured: 4K HEVC 671 ms with it, 382 ms without; 720p
            // H.264 368 ms against 90 ms.
            frames: FrameService::new(tools.clone(), info.clone(), index.clone(), ctx.clone()),
            thumbs: ThumbStore::new(tools.clone(), info.clone(), cache, ctx.clone(), opened),
            cache_dir,
            pacing,
            info,
            index,
            sizes,
            sizes_failed,
            waveform,
            status,
            windows,
            unread,
            cancel,
            first_frame,
            opened,
        }
    }

    /// The file's first picture is on screen: what waited for it starts.
    pub fn first_frame_shown(&self) {
        if self.first_frame.is_open() {
            return;
        }
        crate::perf::log(format_args!(
            "open: first_frame_shown at {:.0} ms",
            ms_since(self.opened)
        ));
        self.first_frame.open();
    }

    /// Makes sure the frame index covers `[from, to]` soon, unless ffprobe
    /// could not read it (see [`Unread`]).
    pub fn need_index(&self, from: f64, to: f64) {
        let from = from.max(0.0);
        let to = to.min(self.info.duration);
        if !lock(&self.index).is_covered(from, to)
            && lock(&self.unread).wakes((from, to), Instant::now())
        {
            self.windows.put((from, to));
        }
    }
}

impl Media {
    /// Everything that reads the file stops, for good, and lets go of it in a
    /// moment. What is known of it stays, for [`Self::take_over`].
    pub fn release(&self) {
        self.cancel.cancel();
        self.windows.quit();
        self.frames.stop();
        self.thumbs.stop();
    }

    /// What is known of the same file from `old`, before anything is read
    /// anew: its waves, frames, sizes and thumbnails.
    pub fn take_over(&mut self, old: &mut Media) {
        let waves = lock(&old.waveform).clone();
        if waves.complete {
            *lock(&self.waveform) = waves;
        }
        *lock(&self.index) = lock(&old.index).clone();
        if let Some(sizes) = old.sizes.get() {
            let _ = self.sizes.set(sizes.clone());
        }
        if let Some(pacing) = old.pacing.get() {
            let _ = self.pacing.set(*pacing);
        }
        self.thumbs.textures = std::mem::take(&mut old.thumbs.textures);
        self.thumbs.failed = std::mem::take(&mut old.thumbs.failed);
        if old.first_frame.is_open() {
            self.first_frame.open();
        }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.release();
    }
}

/// What the full read of the file fills in.
#[derive(Clone, Copy)]
struct Indexes<'a> {
    frames: &'a Mutex<FrameIndex>,
    sizes: &'a OnceLock<SizeIndex>,
    sizes_failed: &'a AtomicBool,
}

#[allow(clippy::too_many_arguments)]
fn analyse(
    tools: &FfTools,
    info: &MediaInfo,
    cache: Option<&MediaCache>,
    indexes: Indexes,
    waveform: &Mutex<Waveform>,
    status: &Mutex<String>,
    cancel: &CancelToken,
    ctx: &egui::Context,
    opened: Instant,
) {
    let set_status = |text: &str| {
        *lock(status) = text.to_string();
        ctx.request_repaint();
    };

    // Waves taken over from before the file was renamed are whole.
    if !info.audio.is_empty() && !lock(waveform).complete {
        let cached = cache
            .and_then(|c| c.read(waveform::CACHE_FILE))
            .and_then(|b| Waveform::from_bytes(&b))
            .filter(|w| w.tracks.len() == info.audio.len());
        if let Some(w) = cached {
            *lock(waveform) = w;
            crate::perf::log(format_args!(
                "open: waveform_ready at {:.0} ms (cache_hits 1)",
                ms_since(opened)
            ));
        } else {
            crate::perf::log(format_args!(
                "open: waveform_started at {:.0} ms (cache_misses 1), {} tracks",
                ms_since(opened),
                info.audio.len()
            ));
            set_status(&framecut_core::tr!("media.building_waves_pct", pct = 0));
            let _span = crate::perf::Span::start(|| {
                format!(
                    "waveform of {} tracks, {:.0} s",
                    info.audio.len(),
                    info.duration
                )
            });
            let mut last_repaint = std::time::Instant::now();
            let mut first_chunk = true;
            // Samples of the whole file, every track: for «Загрузка волны 40%».
            let total =
                (info.duration * f64::from(waveform::RATE)) as u64 * info.audio.len() as u64;
            let mut seen = 0u64;
            let mut shown_pct = 0;
            let result = waveform::decode(tools, info, cancel, |chunk| {
                if first_chunk {
                    first_chunk = false;
                    crate::perf::log(format_args!(
                        "open: waveform_first_chunk at {:.0} ms",
                        ms_since(opened)
                    ));
                }
                lock(waveform).push_mono(chunk);
                seen += chunk.len() as u64;
                if last_repaint.elapsed().as_millis() > 200 {
                    last_repaint = std::time::Instant::now();
                    let pct = (seen * 100).checked_div(total).unwrap_or(0).min(99);
                    if pct != shown_pct {
                        shown_pct = pct;
                        *lock(status) = framecut_core::tr!("media.building_waves_pct", pct = pct);
                    }
                    ctx.request_repaint();
                }
            });
            if cancel.is_cancelled() {
                return;
            }
            if result.is_ok() {
                let bytes = {
                    let mut w = lock(waveform);
                    w.complete = true;
                    w.to_bytes()
                };
                if let Some(c) = cache {
                    let _ = c.write(waveform::CACHE_FILE, &bytes);
                }
                crate::perf::log(format_args!(
                    "open: waveform_ready at {:.0} ms",
                    ms_since(opened)
                ));
            }
        }
    }

    // Frames and packet sizes come from one read of the file. A cache from
    // before packet sizes were kept has the frames only: then the file is read
    // again for the sizes.
    let cached_frames = cache
        .and_then(|c| c.read("frames.bin"))
        .and_then(|b| FrameIndex::from_bytes(&b, info.duration));
    let cached_sizes = cache
        .and_then(|c| c.read(SIZES_FILE))
        .and_then(|b| SizeIndex::from_bytes(&b, info));
    let have_frames = cached_frames.is_some();
    if let Some(full) = cached_frames {
        *lock(indexes.frames) = full;
    }
    if let Some(s) = cached_sizes {
        let _ = indexes.sizes.set(s);
    }
    if !have_frames || indexes.sizes.get().is_none() {
        set_status(if have_frames {
            t("media.reading_sizes")
        } else {
            t("media.reading_keyframes")
        });
        let started = std::time::Instant::now();
        let _span = crate::perf::Span::start(|| {
            format!("frame index and packet sizes, {:.0} s", info.duration)
        });
        let mut builder = sizes::Builder::new(info);
        let result = frames::read_all(tools, info, cancel, &mut builder, |packets, range| {
            if !have_frames {
                lock(indexes.frames).insert(packets, range);
            }
        });
        if cancel.is_cancelled() {
            return;
        }
        if result.is_ok() {
            let built = builder.finish();
            trace!(
                "sizes: {} packets, {} KB in memory, read in {:.1} s",
                built.packet_count(),
                built.heap_bytes() / 1024,
                started.elapsed().as_secs_f64()
            );
            if let Some(c) = cache {
                if !have_frames {
                    let bytes = lock(indexes.frames).to_bytes();
                    let _ = c.write("frames.bin", &bytes);
                }
                let _ = c.write(SIZES_FILE, &built.to_bytes(info));
            }
            let _ = indexes.sizes.set(built);
        } else {
            indexes.sizes_failed.store(true, Ordering::Relaxed);
        }
        ctx.request_repaint();
    }
    set_status("");
}

/// Packet sizes in the media cache.
const SIZES_FILE: &str = "sizes.bin";
/// Steady or variable frames, one byte: see [`pacing_byte`].
const PACING_FILE: &str = "pacing.bin";

/// 0 steady, 1 variable, 2 not to be told.
fn pacing_byte(p: Option<Pacing>) -> u8 {
    match p {
        Some(Pacing::Constant) => 0,
        Some(Pacing::Variable) => 1,
        None => 2,
    }
}

fn pacing_from(byte: u8) -> Option<Option<Pacing>> {
    match byte {
        0 => Some(Some(Pacing::Constant)),
        1 => Some(Some(Pacing::Variable)),
        2 => Some(None),
        _ => None,
    }
}

/// The stated rates when they disagree; else the cache; else a sample of the
/// first packets, kept in the cache.
fn find_pacing(
    tools: &FfTools,
    info: &MediaInfo,
    cache: Option<&MediaCache>,
    cancel: &CancelToken,
) -> Option<Pacing> {
    if let Some(stated) = info.video.stated_pacing() {
        return Some(stated);
    }
    if let Some(known) = cache
        .and_then(|c| c.read(PACING_FILE))
        .and_then(|b| b.first().copied())
        .and_then(pacing_from)
    {
        return known;
    }
    let times = frames::sample_times(tools, info, frames::PACING_SAMPLE, cancel).ok()?;
    let found = probe::pacing_of(&times);
    if let Some(c) = cache {
        let _ = c.write(PACING_FILE, &[pacing_byte(found)]);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(keys: &[ThumbKey]) -> ThumbQueue {
        ThumbQueue {
            wanted: keys.iter().copied().collect(),
            in_flight: HashSet::new(),
            quit: false,
        }
    }

    #[test]
    fn a_file_ffprobe_cannot_read_is_asked_about_once() {
        let mut u = Unread::default();
        let (file, other) = (Some((10, None)), Some((11, None)));
        let now = Instant::now();
        let at = |secs| now + Duration::from_secs(secs);
        assert!(u.wakes((0.0, 5.0), now) && u.asks((0.0, 5.0), file));
        u.fail(now);
        // No other part either; every two seconds a look at the file.
        assert!(!u.wakes((0.0, 5.0), at(1)) && !u.wakes((7.0, 9.0), at(1)));
        assert!(u.wakes((7.0, 9.0), at(2)) && !u.asks((7.0, 9.0), file));
        assert!(!u.wakes((7.0, 9.0), at(3)) && u.wakes((7.0, 9.0), at(4)));
        // Changed (or gone): asked again, all of it.
        assert!(u.asks((7.0, 9.0), other));
        assert!(u.wakes((0.0, 5.0), at(4)) && u.asks((0.0, 5.0), other));
        u.fail(at(5));
        assert!(!u.asks((0.0, 5.0), other) && u.asks((0.0, 5.0), None));
        // Nothing found in one part says nothing about the others.
        let mut u = Unread::default();
        assert!(u.asks((50.0, 60.0), file));
        u.nothing_in((50.0, 60.0), now);
        assert!(!u.wakes((50.0, 60.0), at(1)) && !u.wakes((52.0, 58.0), at(1)));
        assert!(u.wakes((40.0, 60.0), at(1)) && u.asks((40.0, 60.0), file));
    }

    #[test]
    fn the_index_thread_does_not_repeat_what_failed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        std::fs::write(&path, b"broken").unwrap();
        let (windows, index) = (Latest::new(), Mutex::new(FrameIndex::default()));
        let (unread, cancel) = (Mutex::new(Unread::default()), CancelToken::new());
        let (tx, asked) = mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let read = |from, to| {
                    let _ = tx.send((from, to));
                    if std::fs::read(&path).unwrap() == b"broken" {
                        return Err(anyhow::anyhow!("not a video"));
                    }
                    Ok(frames::Window {
                        packets: Vec::new(),
                        range: if from < 50.0 { (from, to) } else { (to, to) },
                    })
                };
                read_windows(&windows, &index, &unread, &path, &cancel, read, || {});
            });
            let wait = Duration::from_secs(10);
            // Whether the thread asks ffprobe about a part; the part after it
            // shows that it has got past this one.
            let taken = || {
                let started = Instant::now();
                while lock(&windows.state).pending.is_some() {
                    assert!(started.elapsed() < wait);
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            windows.put((0.0, 5.0));
            assert_eq!(asked.recv_timeout(wait), Ok((0.0, 5.0)));
            for part in [(0.0, 5.0), (7.0, 9.0), (0.0, 5.0)] {
                windows.put(part);
                taken();
            }
            assert!(asked.recv_timeout(Duration::from_millis(100)).is_err());
            // Another file under the same name: read, and known from then on.
            std::fs::write(&path, b"whole again").unwrap();
            windows.put((0.0, 5.0));
            assert_eq!(asked.recv_timeout(wait), Ok((0.0, 5.0)));
            windows.put((50.0, 60.0));
            assert_eq!(asked.recv_timeout(wait), Ok((50.0, 60.0)));
            assert!(lock(&index).is_covered(0.0, 5.0));
            // No frames there: once is enough as well.
            windows.put((50.0, 60.0));
            taken();
            assert!(asked.recv_timeout(Duration::from_millis(100)).is_err());
            windows.quit();
        });
    }

    #[test]
    fn the_visible_thumbnails_go_first_and_in_batches() {
        // The order asked for is kept: what is on screen first.
        let keys: Vec<ThumbKey> = (0..7).map(|f| (f * 60, false)).collect();
        let mut q = queue(&keys);
        assert_eq!(take_batch(&mut q), keys[..thumbs::BATCH]);
        assert_eq!(take_batch(&mut q), keys[thumbs::BATCH..]);
        assert!(take_batch(&mut q).is_empty());
    }

    #[test]
    fn a_batch_is_of_one_kind_and_skips_what_another_worker_makes() {
        let mut q = queue(&[(0, false), (60, false), (120, true), (180, true)]);
        q.in_flight.insert((60, false));
        assert_eq!(take_batch(&mut q), [(0, false)]);
        assert_eq!(take_batch(&mut q), [(120, true), (180, true)]);
        assert!(q.in_flight.len() == 4, "all taken");
    }

    #[test]
    fn only_what_is_missing_is_asked_for_in_order() {
        let keys: Vec<ThumbKey> = vec![(30, true), (0, false), (60, false), (90, false)];
        let failed: HashSet<ThumbKey> = [(60, false)].into();
        let have = |k: &ThumbKey| *k == (0, false);
        assert_eq!(
            still_wanted(&keys, have, &failed),
            VecDeque::from([(30, true), (90, false)])
        );
    }

    #[test]
    fn no_more_ffmpegs_than_the_pool_holds() {
        const { assert!(THUMB_WORKERS >= 1 && THUMB_WORKERS <= 3) };
        const { assert!(thumbs::BATCH <= 8) };
    }

    #[test]
    fn work_waits_for_the_first_picture_but_not_for_ever() {
        let gate = Arc::new(Gate::default());
        let started = Instant::now();
        assert!(!gate.wait(Duration::from_millis(30)), "gave up waiting");
        assert!(started.elapsed() >= Duration::from_millis(30));
        let opener = gate.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            opener.open();
        });
        assert!(gate.wait(Duration::from_secs(5)));
        t.join().unwrap();
        assert!(gate.is_open());
        // Open stays open.
        assert!(gate.wait(Duration::ZERO));
    }
}
