//! An opened file and everything computed about it in the background: preview
//! frames, the frame index, waveforms and thumbnails.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};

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
    pub size: (u32, u32),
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
        && s.pipe.size == request.size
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
    if let Ok(mut pipe) = decode::FramePipe::spawn(tools, info, request.t, request.size, cancel)
        && let Some(picture) = pipe.next_picture()
    {
        let at = lock(index).frame_at(target).unwrap_or(target);
        *stepper = Some(Stepper { pipe, at });
        return Some(picture);
    }
    // Past the last frame: the single decode looks a little earlier.
    decode::frame(
        tools,
        info,
        request.t,
        Seek::Exact,
        request.size,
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
                            request.size,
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

impl Drop for FrameService {
    fn drop(&mut self) {
        self.requests.quit();
        if let Some((_, token)) = lock(&self.running).as_ref() {
            token.cancel();
        }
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
    results: mpsc::Receiver<(ThumbKey, Option<egui::ColorImage>)>,
    textures: HashMap<ThumbKey, (egui::TextureHandle, u64)>,
    failed: HashSet<ThumbKey>,
    last_wanted: Vec<ThumbKey>,
    clock: u64,
    pub size: (u32, u32),
    cancel: CancelToken,
}

const THUMB_WORKERS: usize = 2;
const MAX_THUMB_TEXTURES: usize = 600;

impl ThumbStore {
    fn new(
        tools: FfTools,
        info: Arc<MediaInfo>,
        cache: Option<MediaCache>,
        ctx: egui::Context,
    ) -> Self {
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
            std::thread::spawn(move || {
                loop {
                    let key = {
                        let (state, wake) = &*queue;
                        let mut q = lock(state);
                        loop {
                            if q.quit {
                                return;
                            }
                            if let Some(key) = q.wanted.pop_front() {
                                if q.in_flight.insert(key) {
                                    break key;
                                }
                                continue;
                            }
                            q = wake
                                .wait(q)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let (frame, exact) = key;
                    let name = thumbs::cache_name(frame, exact);
                    let jpeg = cache.as_ref().and_then(|c| c.read(&name)).or_else(|| {
                        let _span = crate::perf::Span::start(|| {
                            format!("timeline thumbnail {frame} (exact: {exact})")
                        });
                        let jpeg = thumbs::grab(&tools, &info, frame as f64 / fps, exact, &cancel)
                            .ok()
                            .flatten()?;
                        if let Some(c) = &cache {
                            let _ = c.write(&name, &jpeg);
                        }
                        Some(jpeg)
                    });
                    let image = jpeg.and_then(|bytes| {
                        let img =
                            image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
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
                    ctx.request_repaint();
                }
            });
        }
        Self {
            queue,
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
        while let Ok((key, image)) = self.results.try_recv() {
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
        let missing: VecDeque<ThumbKey> = keys
            .iter()
            .filter(|k| !self.textures.contains_key(k) && !self.failed.contains(k))
            .copied()
            .collect();
        self.last_wanted = keys;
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

    pub fn get(&mut self, key: ThumbKey) -> Option<egui::TextureId> {
        let (texture, used) = self.textures.get_mut(&key)?;
        *used = self.clock;
        Some(texture.id())
    }
}

impl Drop for ThumbStore {
    fn drop(&mut self) {
        self.cancel.cancel();
        lock(&self.queue.0).quit = true;
        self.queue.1.notify_all();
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
    cancel: CancelToken,
}

impl Media {
    /// `cache_limit`: bytes the whole disk cache may take.
    pub fn new(tools: &FfTools, info: MediaInfo, ctx: &egui::Context, cache_limit: u64) -> Self {
        let info = Arc::new(info);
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

        // Whole-file analysis: waveforms first (visible), then the frame index.
        {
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
                );
            });
        }

        // Steady or variable frame rate: the stated rates tell at once when
        // they disagree; otherwise a sample of the first packets, once per file.
        let pacing = Arc::new(OnceLock::new());
        {
            let (tools, info, cache, pacing, cancel, ctx) = (
                tools.clone(),
                info.clone(),
                cache.clone(),
                pacing.clone(),
                cancel.clone(),
                ctx.clone(),
            );
            process::spawn_background("frame pacing", move || {
                let found = find_pacing(&tools, &info, cache.as_ref(), &cancel);
                if !cancel.is_cancelled() {
                    let _ = pacing.set(found);
                    ctx.request_repaint();
                }
            });
        }

        // Index windows around the places the user looks at.
        let windows: Arc<Latest<(f64, f64)>> = Latest::new();
        {
            let (tools, info, index, windows, cancel, ctx) = (
                tools.clone(),
                info.clone(),
                index.clone(),
                windows.clone(),
                cancel.clone(),
                ctx.clone(),
            );
            std::thread::spawn(move || {
                while let Some((from, to)) = windows.take() {
                    if lock(&index).is_covered(from, to) {
                        continue;
                    }
                    match frames::read_window(&tools, &info, from, to, &cancel) {
                        Ok(w) => lock(&index).insert(&w.packets, w.range),
                        Err(_) if cancel.is_cancelled() => return,
                        Err(_) => {}
                    }
                    ctx.request_repaint();
                }
            });
        }

        Self {
            // No hardware decoding: slower for single frames (device set-up per
            // process). Measured: 4K HEVC 671 ms with it, 382 ms without; 720p
            // H.264 368 ms against 90 ms.
            frames: FrameService::new(tools.clone(), info.clone(), index.clone(), ctx.clone()),
            thumbs: ThumbStore::new(tools.clone(), info.clone(), cache, ctx.clone()),
            cache_dir,
            pacing,
            info,
            index,
            sizes,
            sizes_failed,
            waveform,
            status,
            windows,
            cancel,
        }
    }

    /// Makes sure the frame index covers `[from, to]` soon.
    pub fn need_index(&self, from: f64, to: f64) {
        let from = from.max(0.0);
        let to = to.min(self.info.duration);
        if !lock(&self.index).is_covered(from, to) {
            self.windows.put((from, to));
        }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.windows.quit();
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
) {
    let set_status = |text: &str| {
        *lock(status) = text.to_string();
        ctx.request_repaint();
    };

    if !info.audio.is_empty() {
        let cached = cache
            .and_then(|c| c.read("waveform.bin"))
            .and_then(|b| Waveform::from_bytes(&b))
            .filter(|w| w.tracks.len() == info.audio.len());
        if let Some(w) = cached {
            *lock(waveform) = w;
        } else {
            set_status(t("media.building_waves"));
            let _span = crate::perf::Span::start(|| {
                format!(
                    "waveform of {} tracks, {:.0} s",
                    info.audio.len(),
                    info.duration
                )
            });
            let mut last_repaint = std::time::Instant::now();
            let result = waveform::decode(tools, info, cancel, |chunk| {
                lock(waveform).push_interleaved(chunk);
                if last_repaint.elapsed().as_millis() > 200 {
                    last_repaint = std::time::Instant::now();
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
                    let _ = c.write("waveform.bin", &bytes);
                }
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
