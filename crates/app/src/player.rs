//! Playback: one ffmpeg process for pictures, one for all audio tracks.
//!
//! A session decodes from one position onwards. It is started ahead of time,
//! once the cursor has rested ([`SETTLE`], [`Player::prepare`]), and it
//! survives pauses: pausing only fades the sound out and stops taking samples
//! and pictures. The decoders then wait once their bounded buffers are full
//! (a few dozen pictures, [`AUDIO_AHEAD`] of sound), and Play simply carries
//! on with what is there. A seek a little further on keeps the session and
//! drops what lies between ([`REUSE_AHEAD`]); any other seek replaces it.
//!
//! The sound card is the clock. The audio callback counts the samples it has
//! handed out; the position is derived from that count, the time since the last
//! callback and the output latency. Pictures are shown when their time comes and
//! dropped when late, so sound and picture cannot drift apart. Play before the
//! first picture is decoded keeps the picture shown and the sound silent until
//! it is (at most [`START_WAIT`]): both then start together.
//!
//! Playback can be given an end ([`Bounds`]): the audio callback hands out no
//! sample past it, fading out over its last [`FADE`]. With «Цикл» a second
//! session is decoded ahead at the cut's start; the callback goes on with its
//! samples right where the first one ends, and the player follows.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use framecut_core::config::HwDecode;
use framecut_core::decode::{AudioPipe, Out, Picture, VideoPipe};
use framecut_core::i18n::t;
use framecut_core::process::lock;
use framecut_core::{CancelToken, FfTools, MediaInfo, mix, tr};

use crate::hwdecode;
use crate::trace::trace;

/// How long the cursor must rest before playback is prepared there: clicks
/// in a row on the timeline and arrow keys held down should not start a
/// decoder for every position.
pub const SETTLE: Duration = Duration::from_millis(150);
/// Where playback is to be prepared, and since when it has been wanted
/// there: it is prepared once that has not changed for [`SETTLE`].
#[derive(Debug, Default)]
pub struct Settle(Option<(f64, Instant)>);

impl Settle {
    /// Playback is wanted from `t` at `now`: how long until it has rested
    /// [`SETTLE`] there (zero: prepare it now). Another `t` starts the wait anew.
    pub fn left(&mut self, t: f64, now: Instant) -> Duration {
        let since = match self.0 {
            Some((at, since)) if at == t => since,
            _ => {
                self.0 = Some((t, now));
                now
            }
        };
        SETTLE.saturating_sub(now.saturating_duration_since(since))
    }

    /// Nothing is to be prepared for now.
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

/// Fade at every start and stop of the sound, against clicks.
const FADE: f64 = 0.005;
/// Sound decoded ahead of the device.
const AUDIO_AHEAD: f64 = 1.5;
/// Memory for pictures decoded ahead; see [`video_queue`].
const VIDEO_BUDGET: usize = 48 << 20;
/// Play waits no longer than this for the first picture before the sound starts anyway.
const START_WAIT: Duration = Duration::from_secs(2);
/// A paused session this much before where playback is wanted, or less, is
/// kept: what lies between is dropped instead of starting ffmpeg anew.
const REUSE_AHEAD: f64 = 1.0;
/// A play whose first picture or sound never came is written to the log after this.
const TRACE_GIVE_UP: Duration = Duration::from_secs(5);
/// With «Цикл», the next round starts decoding this long before the end.
const LOOP_AHEAD: f64 = 1.0;
/// The most pictures a second shown up to [`framecut_core::speed::MAX_SOUNDING`];
/// above it half as many, so that decoding the whole file ten times as fast
/// does not also carry sixty large pictures a second.
const SHOWN_FPS: f64 = 60.0;
const SHOWN_FPS_FAST: f64 = 30.0;
/// The picture on screen is this far (in seconds of playback) behind the
/// clock: playback is late. Pictures that come late are dropped (only the
/// newest is shown), so nothing piles up; see also [`CATCH_UP_AFTER`].
const LATE: f64 = 0.15;
/// Late this long in a row, the picture decoder starts again ahead of the
/// clock instead of decoding its way there: frames are skipped and the
/// picture stays with the clock (and the sound).
const CATCH_UP_AFTER: Duration = Duration::from_millis(600);
/// A new decoder takes about this long (in seconds of playback) to its
/// first picture: it starts that far ahead.
const CATCH_UP_LEAD: f64 = 0.3;
/// No more often than this.
const CATCH_UP_EVERY: Duration = Duration::from_secs(1);

/// Pictures a second of the file decoded for playback at `speed`: no more
/// than the screen shows (at 2× every other one).
fn decoded_fps(file_fps: f64, speed: f64) -> f64 {
    let shown = if framecut_core::speed::sounds_at(speed) {
        SHOWN_FPS
    } else {
        SHOWN_FPS_FAST
    };
    file_fps.min(shown / speed.max(1.0))
}

/// Whether the picture shown at `shown_at` (time in the file) is late at
/// `position`, played `speed` times as fast.
fn is_late(position: f64, shown_at: f64, speed: f64) -> bool {
    (position - shown_at) / speed.max(1e-6) > LATE
}

/// Where playback stops, and where it goes on from with «Цикл».
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// Nothing past this time of the file is played.
    pub until: f64,
    /// Instead of stopping at `until`, play on from here.
    pub again: Option<f64>,
}

/// The sound of the next round («Цикл»), decoded ahead.
struct NextAudio {
    session: u64,
    queue: VecDeque<f32>,
    done: bool,
    limit: Option<u64>,
}

/// Frames from `from` to `until` at `rate`.
fn frames_between(from: f64, until: f64, rate: u32) -> u64 {
    ((until - from).max(0.0) * rate as f64).round() as u64
}

/// Frames of the device from `from` to `until` of the file, played `speed`
/// times as fast.
fn device_frames(from: f64, until: f64, rate: u32, speed: f64) -> u64 {
    frames_between(from / speed, until / speed, rate)
}

/// Whether playback at `speed` has sound: up to 4×, the pitch kept.
pub fn sounds_at(speed: f64) -> bool {
    framecut_core::speed::sounds_at(speed)
}

#[derive(Default)]
struct AudioState {
    session: u64,
    /// Interleaved stereo of every track, `2 * tracks` samples per frame.
    queue: VecDeque<f32>,
    tracks: usize,
    gains: Vec<f32>,
    /// 1 while playing, 0 when paused; `level` follows it over [`FADE`].
    target: f32,
    level: f32,
    /// Frames handed to the device in this session.
    played: u64,
    /// When the last callback ran and how many frames had been played before it.
    anchor: Option<(Instant, u64)>,
    latency: f64,
    decoder_done: bool,
    scratch: Vec<f32>,
    /// When the first sound since the latest Play went to the device, and when
    /// the latest sound ends (as handed over; add `latency` for the speakers).
    first_sound: Option<Instant>,
    last_sound: Option<Instant>,
    /// Seconds of sound the device asks for in one callback.
    period: f64,
    /// Frames of this session that may be played: the end of the cut.
    limit: Option<u64>,
    /// The next round, carried on with at the limit.
    next: Option<NextAudio>,
    /// Frames of this session's decoder still to drop (see [`Self::skip_ahead`]).
    skip: u64,
}

impl AudioState {
    /// Takes decoder `id`'s samples into its queue; of this session's, the
    /// first [`Self::skip`] frames are dropped. False: nobody wants them.
    fn push(&mut self, id: u64, samples: &[f32]) -> bool {
        if self.session == id {
            let per_frame = (self.tracks * 2).max(1);
            let dropped = (self.skip as usize).min(samples.len() / per_frame);
            self.skip -= dropped as u64;
            self.queue.extend(&samples[dropped * per_frame..]);
            return true;
        }
        match self.next.as_mut().filter(|n| n.session == id) {
            Some(next) => {
                next.queue.extend(samples);
                true
            }
            None => false,
        }
    }

    /// This session goes on `frames` further on: they are dropped, from the
    /// queue and from what the decoder gives next, and count as played.
    fn skip_ahead(&mut self, frames: u64) {
        let per_frame = (self.tracks * 2).max(1);
        let now = frames.min((self.queue.len() / per_frame) as u64);
        self.queue.drain(..now as usize * per_frame);
        self.skip += frames - now;
        self.played += frames;
    }

    /// The queue decoder `id` fills: this session's or the next round's.
    fn queue_of(&mut self, id: u64) -> Option<&mut VecDeque<f32>> {
        if self.session == id {
            return Some(&mut self.queue);
        }
        self.next
            .as_mut()
            .filter(|n| n.session == id)
            .map(|n| &mut n.queue)
    }

    fn mark_done(&mut self, id: u64) {
        if self.session == id {
            self.decoder_done = true;
        } else if let Some(next) = self.next.as_mut().filter(|n| n.session == id) {
            next.done = true;
        }
    }

    /// Whether this session has nothing more to give once `pending` more
    /// frames are played: the end of the cut, or of the sound.
    fn at_end(&self, pending: u64) -> bool {
        self.limit.is_some_and(|l| self.played + pending >= l)
            || (self.decoder_done && self.queue.len() < self.tracks * 2)
    }

    /// At the end, with the next round decoded: goes on with it. `pending`:
    /// frames of this callback already taken from this session.
    fn wrap(&mut self, pending: u64) -> bool {
        let ready = self
            .next
            .as_ref()
            .is_some_and(|n| !n.queue.is_empty() || n.done);
        if self.target <= 0.0 || !ready || !self.at_end(pending) {
            return false;
        }
        let Some(next) = self.next.take() else {
            return false;
        };
        self.session = next.session;
        self.queue = next.queue;
        self.decoder_done = next.done;
        self.limit = next.limit;
        self.played = 0;
        // The end faded out; the start fades in.
        self.level = 0.0;
        true
    }
}

struct AudioOutput {
    _stream: cpal::Stream,
    state: Arc<Mutex<AudioState>>,
    rate: u32,
}

impl Player {
    /// Opens the sound device, once: it takes a while, so not before the
    /// window shows (and at the latest when something plays).
    pub fn open_audio(&mut self) {
        if std::mem::replace(&mut self.audio_tried, true) {
            return;
        }
        let started = std::time::Instant::now();
        match AudioOutput::open() {
            Ok(a) => self.audio = Some(a),
            Err(e) => self.audio_error = Some(tr!("player.no_sound", error = e)),
        }
        crate::perf::log(format_args!(
            "sound device opened in {:.0} ms",
            started.elapsed().as_secs_f64() * 1000.0
        ));
    }
}

impl AudioOutput {
    /// Opened once for the whole program. The buffer is the device's default:
    /// in shared mode Windows takes 10 ms per callback and nothing smaller.
    fn open() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .context(t("player.no_device"))?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        let state = Arc::new(Mutex::new(AudioState::default()));
        use cpal::SampleFormat as F;
        let stream = match supported.sample_format() {
            F::F32 => build::<f32>(&device, &config, state.clone()),
            F::F64 => build::<f64>(&device, &config, state.clone()),
            F::I16 => build::<i16>(&device, &config, state.clone()),
            F::I32 => build::<i32>(&device, &config, state.clone()),
            F::U16 => build::<u16>(&device, &config, state.clone()),
            F::U8 => build::<u8>(&device, &config, state.clone()),
            other => bail!(tr!("player.bad_format", format = other)),
        }?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            state,
            rate: config.sample_rate,
        })
    }

    /// Seconds of this session that have been heard.
    fn position(&self) -> f64 {
        let st = lock(&self.state);
        let rate = self.rate as f64;
        // Nothing heard yet: where it starts (further on after a skip).
        let Some((at, before)) = st.anchor else {
            return st.played as f64 / rate;
        };
        let estimate = before as f64 / rate + at.elapsed().as_secs_f64();
        let written = st.played as f64 / rate;
        (estimate.min(written) - st.latency).max(0.0)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    state: Arc<Mutex<AudioState>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate as f64;
    let step = (1.0 / (FADE * rate)) as f32;
    let stream = device.build_output_stream::<T, _, _>(
        *config,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            let silence = T::from_sample(0.0f32);
            // Never wait in the audio thread; a missed lock is one silent buffer.
            let Ok(mut guard) = state.try_lock() else {
                data.fill(silence);
                return;
            };
            let st = &mut *guard;
            let stamp = info.timestamp();
            st.latency = stamp.playback.duration_since(stamp.callback).as_secs_f64();
            let wanted = data.len() / channels;
            st.period = wanted as f64 / rate;
            let mut used = render(st, wanted, channels, step, 0);
            // «Цикл»: the cut ended inside this buffer; the next round fills the rest.
            let lead = used;
            let wrapped = used < wanted && st.wrap(lead as u64);
            if wrapped {
                used += render(st, wanted - lead, channels, step, lead);
            }
            for (out, s) in data.iter_mut().zip(&st.scratch[..used * channels]) {
                *out = T::from_sample(*s);
            }
            let now = Instant::now();
            if used > 0 {
                st.first_sound.get_or_insert(now);
                st.last_sound = Some(now + Duration::from_secs_f64(used as f64 / rate));
            }
            if wrapped {
                // The new round's first frame is heard `lead` frames later.
                st.anchor = Some((now + Duration::from_secs_f64(lead as f64 / rate), 0));
                st.played = (used - lead) as u64;
            } else if used > 0 {
                st.anchor = Some((now, st.played));
                st.played += used as u64;
            }
            data[used * channels..].fill(silence);
        },
        |err| eprintln!("audio: {err}"),
        None,
    )?;
    Ok(stream)
}

/// Mixes up to `wanted` frames from the queue into `st.scratch` from frame
/// `at` on, fading by `step` per frame towards `st.target`, and takes them
/// from the queue. Stops early when faded out, when the queue runs dry or at
/// the session's limit (fading out over its last [`FADE`], silent on its
/// last frame); returns the frames made.
fn render(st: &mut AudioState, wanted: usize, channels: usize, step: f32, at: usize) -> usize {
    let sounding = st.target > 0.0 || st.level > 0.0;
    let available = if st.tracks > 0 {
        st.queue.len() / (st.tracks * 2)
    } else {
        0
    };
    let room = st
        .limit
        .map_or(usize::MAX, |l| l.saturating_sub(st.played) as usize);
    let n = if sounding {
        wanted.min(available).min(room)
    } else {
        0
    };
    if n == 0 {
        return 0;
    }
    st.queue.make_contiguous();
    st.scratch.resize((at + n) * channels, 0.0);
    let (input, _) = st.queue.as_slices();
    mix::mix(
        &input[..n * st.tracks * 2],
        st.tracks,
        &st.gains,
        &mut st.scratch[at * channels..],
        channels,
    );
    let fade = (1.0 / step).ceil() as usize;
    let mut used = 0;
    for frame in st.scratch[at * channels..].chunks_exact_mut(channels) {
        if st.target == 0.0 && st.level <= 0.0 {
            break;
        }
        st.level = if st.level < st.target {
            (st.level + step).min(st.target)
        } else {
            (st.level - step).max(st.target)
        };
        // Frames after this one before the limit; near it the sound fades out.
        let left = room - used - 1;
        let gain = if left < fade {
            st.level.min(left as f32 * step)
        } else {
            st.level
        };
        frame.iter_mut().for_each(|s| *s *= gain);
        used += 1;
    }
    st.queue.drain(..used * st.tracks * 2);
    used
}

/// Whether a picture at `t`, shown for `frame` seconds, is still on screen
/// at `from` or later: the pictures before it are dropped, not shown.
fn seen_from(t: f64, frame: f64, from: f64) -> bool {
    t + frame > from + 1e-4
}

/// How many pictures of `size` are decoded ahead: what fits in
/// [`VIDEO_BUDGET`], no fewer than 8 (decoding is uneven) and no more than 30.
fn video_queue((w, h): (u32, u32)) -> usize {
    let bytes = (w as usize * h as usize * 4).max(1);
    (VIDEO_BUDGET / bytes).clamp(8, 30)
}

/// Pictures decoded ahead of the clock, at most `cap`: the decoder waits
/// while the queue is full (and ffmpeg on its full pipe behind it), so a
/// paused session holds its first pictures ready and nothing more piles up.
struct FrameQueue {
    state: Mutex<Frames>,
    room: Condvar,
    cap: usize,
    /// Seconds a picture is shown for.
    frame: f64,
}

#[derive(Default)]
struct Frames {
    queue: VecDeque<(f64, Picture)>,
    /// Pictures no longer seen at this time are dropped as they come.
    from: f64,
    /// The decoder ended.
    done: bool,
    /// The player let the session go.
    closed: bool,
}

impl FrameQueue {
    fn new(cap: usize, fps: f64) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(Frames::default()),
            room: Condvar::new(),
            cap: cap.max(1),
            frame: 1.0 / fps.max(1.0),
        })
    }

    /// Adds a decoded picture, first waiting while the queue is full. One
    /// before [`Self::skip_to`] is dropped. False: the session is gone.
    fn push(&self, frame: (f64, Picture)) -> bool {
        let mut st = lock(&self.state);
        if !seen_from(frame.0, self.frame, st.from) {
            return !st.closed;
        }
        while st.queue.len() >= self.cap && !st.closed {
            st = self.room.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
        if st.closed {
            return false;
        }
        st.queue.push_back(frame);
        true
    }

    fn pop(&self) -> Option<(f64, Picture)> {
        let frame = lock(&self.state).queue.pop_front();
        if frame.is_some() {
            self.room.notify_one();
        }
        frame
    }

    /// The decoder gave its last picture.
    fn finish(&self) {
        lock(&self.state).done = true;
    }

    /// Everything decoded was taken and there is no more.
    fn ended(&self) -> bool {
        let st = lock(&self.state);
        st.done && st.queue.is_empty()
    }

    /// Playback goes on at `from`: pictures not seen there are dropped,
    /// those queued and those still to come.
    fn skip_to(&self, from: f64) {
        let mut st = lock(&self.state);
        st.from = from;
        st.queue.retain(|(t, _)| seen_from(*t, self.frame, from));
        drop(st);
        self.room.notify_all();
    }

    /// The session is gone: the decoder stops waiting and ends.
    fn close(&self) {
        let mut st = lock(&self.state);
        st.closed = true;
        st.queue.clear();
        drop(st);
        self.room.notify_all();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        lock(&self.state).queue.len()
    }
}

/// When a session's steps happened, for the performance log.
#[derive(Default)]
struct Stamps {
    video_spawned: Option<Instant>,
    /// The first bytes of a picture came out of ffmpeg.
    first_packet: Option<Instant>,
    first_frame: Option<Instant>,
    audio_spawned: Option<Instant>,
    audio_first: Option<Instant>,
    /// Decoded on the video card.
    card: Option<bool>,
}

struct Session {
    id: u64,
    cancel: CancelToken,
    /// The picture decoder's own: it is started again to catch up.
    video_cancel: CancelToken,
    start: f64,
    /// How many seconds of the file a second of playback is.
    speed: f64,
    out: Out,
    /// Pictures a second of the file decoded.
    fps: f64,
    frames: Arc<FrameQueue>,
    next: Option<(f64, Picture)>,
    video_done: bool,
    has_audio: bool,
    playing: bool,
    /// Play was pressed before the first picture was decoded: since when
    /// the sound waits for it.
    waiting: Option<Instant>,
    /// Where it stands while paused. Play from here resumes it.
    paused_at: f64,
    /// Without sound the clock is the wall clock: time played before the
    /// latest Play, and when that Play started the clock.
    silent_played: f64,
    silent_since: Option<Instant>,
    stamps: Arc<Mutex<Stamps>>,
    /// Time in the file of the picture shown last.
    shown_at: f64,
    /// Late since then (see [`LATE`]).
    late_since: Option<Instant>,
    /// When the decoder was last started again to catch up.
    caught_up: Option<Instant>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.video_cancel.cancel();
        self.frames.close();
    }
}

/// One Play, for the performance log: written once its first picture is
/// shown and its sound started.
struct PlayTrace {
    at: f64,
    clicked: Instant,
    reused: bool,
    has_audio: bool,
    kind: String,
    stamps: Arc<Mutex<Stamps>>,
    shown: Option<Instant>,
}

/// Milliseconds from `from` to `at`, negative when `at` came first ("-" when
/// it never happened).
fn ms_since(from: Instant, at: Option<Instant>) -> String {
    let Some(at) = at else { return "-".into() };
    match at.checked_duration_since(from) {
        Some(d) => format!("{:.0}", d.as_secs_f64() * 1000.0),
        None => format!("-{:.0}", from.duration_since(at).as_secs_f64() * 1000.0),
    }
}

impl PlayTrace {
    /// The log line; `sound`: when the first sound went to the device, and
    /// the device's latency in seconds.
    fn line(&self, sound: Option<(Instant, f64)>) -> String {
        let st = lock(&self.stamps);
        let from = self.clicked;
        let seek = match (st.video_spawned, st.first_packet) {
            (Some(a), Some(b)) => format!(
                "{:.0}",
                b.saturating_duration_since(a).as_secs_f64() * 1000.0
            ),
            _ => "-".into(),
        };
        let decoder = match st.card {
            Some(true) => "card",
            Some(false) => "processor",
            None => "-",
        };
        let heard = sound.map_or("-".into(), |(_, latency)| {
            format!("{:.0}", latency * 1000.0)
        });
        format!(
            "play at {:.3} s: play_clicked=0 ffmpeg_spawned={} first_packet={} first_frame_decoded={} first_frame_shown={} audio_started={} (+{heard} ms to the speakers; audio ffmpeg_spawned={} first_samples={}) seek_ms={seek} hwaccel_init_ms={} decoder={decoder} decoder_reused={}",
            self.at,
            ms_since(from, st.video_spawned),
            ms_since(from, st.first_packet),
            ms_since(from, st.first_frame),
            ms_since(from, self.shown),
            if self.has_audio {
                ms_since(from, sound.map(|(at, _)| at))
            } else {
                "no sound".into()
            },
            ms_since(from, st.audio_spawned),
            ms_since(from, st.audio_first),
            hwdecode::extra_ms(&self.kind).map_or("n/a".into(), |v| format!("{v:.0}")),
            self.reused,
        )
    }
}

/// When sound went to the device, for measuring delays.
pub struct SoundTimes {
    pub first: Option<Instant>,
    /// When the latest sound handed to the device ends.
    pub last: Option<Instant>,
    /// From a callback to its first sample leaving the speakers, seconds.
    pub latency: f64,
    /// Length of one callback buffer, seconds.
    pub period: f64,
}

pub struct Tick {
    pub position: f64,
    pub picture: Option<Picture>,
    /// Time of `picture` in the file.
    pub picture_at: f64,
    pub ended: bool,
    /// «Цикл» went round: playback carries on from [`Bounds::again`].
    pub wrapped: bool,
    /// The picture is behind the clock (see [`LATE`]): decoding does not
    /// keep up at this size and speed.
    pub late: bool,
}

/// What the next round is decoded from.
struct Source {
    tools: FfTools,
    info: Arc<MediaInfo>,
    out: Out,
}

pub struct Player {
    audio: Option<AudioOutput>,
    /// [`Self::open_audio`] was called.
    audio_tried: bool,
    pub audio_error: Option<String>,
    session: Option<Session>,
    session_id: u64,
    bounds: Option<Bounds>,
    /// The next round with «Цикл», paused at [`Bounds::again`].
    standby: Option<Session>,
    source: Option<Source>,
    /// Went round since the last [`Player::tick`].
    went_round: bool,
    /// The speed of the next session (see [`Self::set_speed`]).
    speed: f64,
    /// Whether sessions decode the picture on the video card (see [`Self::set_hw_decode`]).
    hw_decode: HwDecode,
    /// The latest Play, until its timings are written.
    trace: Option<PlayTrace>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Player {
    /// The sound device is opened by [`Self::open_audio`], once the window shows.
    pub fn new() -> Self {
        let (audio, audio_error) = (None, None);
        Self {
            audio,
            audio_tried: false,
            audio_error,
            session: None,
            session_id: 0,
            bounds: None,
            standby: None,
            source: None,
            went_round: false,
            speed: 1.0,
            hw_decode: HwDecode::Off,
            trace: None,
        }
    }

    /// The speed sessions are opened with from now on; a session at another
    /// speed is replaced at the next [`Self::prepare`] or [`Self::play`].
    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(framecut_core::speed::MIN, framecut_core::speed::MAX);
    }

    /// Whether sessions opened from now on decode on the video card.
    pub fn set_hw_decode(&mut self, mode: HwDecode) {
        self.hw_decode = mode;
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn is_playing(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.playing)
    }

    /// Gets a paused session ready at `t`, so that Play starts at once. Keeps
    /// the current one when it stands there, or a little before (up to
    /// [`REUSE_AHEAD`]: what lies between is dropped). Returns whether it was kept.
    pub fn prepare(
        &mut self,
        tools: &FfTools,
        info: &Arc<MediaInfo>,
        t: f64,
        out: Out,
        gains: &[f32],
    ) -> bool {
        let speed = self.speed;
        if let Some(session) = self
            .session
            .as_mut()
            .filter(|s| !s.playing && s.out == out && s.speed == speed)
        {
            let ahead = t - session.paused_at;
            if ahead.abs() < 1e-6 {
                return true;
            }
            if ahead > 0.0 && ahead <= REUSE_AHEAD && !session.video_done {
                trace!("player: {ahead:.3} s further on, the prepared session goes on there");
                Self::skip(session, self.audio.as_ref(), t);
                return true;
            }
        }
        self.stop();
        self.went_round = false;
        trace!("player: preparing at {t:.3}");
        let session = self.open_session(tools, info, t, out, gains, false);
        self.session = Some(session);
        false
    }

    /// A paused session goes on at `t`, a little further on: pictures and
    /// sound before it are dropped.
    fn skip(session: &mut Session, audio: Option<&AudioOutput>, t: f64) {
        let from = session.paused_at;
        let frame = session.frames.frame;
        session.frames.skip_to(t);
        if session
            .next
            .as_ref()
            .is_some_and(|(at, _)| !seen_from(*at, frame, t))
        {
            session.next = None;
        }
        match audio.filter(|_| session.has_audio) {
            Some(audio) => {
                let mut st = lock(&audio.state);
                if st.session == session.id {
                    st.skip_ahead(device_frames(from, t, audio.rate, session.speed));
                }
            }
            None => session.silent_played += (t - from) / session.speed,
        }
        session.paused_at = t;
        session.shown_at = t;
        session.late_since = None;
    }

    /// Starts decoding at `t`, paused. `standby`: as the next round of
    /// «Цикл», its sound kept apart until the callback goes on with it.
    fn open_session(
        &mut self,
        tools: &FfTools,
        info: &Arc<MediaInfo>,
        t: f64,
        out: Out,
        gains: &[f32],
        standby: bool,
    ) -> Session {
        self.open_audio();
        self.session_id += 1;
        let id = self.session_id;
        let cancel = CancelToken::new();
        let stamps = Arc::new(Mutex::new(Stamps::default()));
        let speed = self.speed;
        let has_audio = self.audio.is_some() && !info.audio.is_empty() && sounds_at(speed);

        if let Some(audio) = self.audio.as_ref().filter(|_| has_audio) {
            {
                let mut st = lock(&audio.state);
                if standby {
                    st.next = Some(NextAudio {
                        session: id,
                        queue: VecDeque::new(),
                        done: false,
                        limit: None,
                    });
                } else {
                    st.session = id;
                    st.queue.clear();
                    st.tracks = info.audio.len();
                    st.gains = gains.to_vec();
                    st.target = 0.0;
                    st.level = 0.0;
                    st.played = 0;
                    st.anchor = None;
                    st.decoder_done = false;
                    st.first_sound = None;
                    st.last_sound = None;
                    st.limit = None;
                    st.next = None;
                    st.skip = 0;
                }
            }
            let (state, rate) = (audio.state.clone(), audio.rate);
            let (tools, info, cancel, stamps) =
                (tools.clone(), info.clone(), cancel.clone(), stamps.clone());
            std::thread::spawn(move || {
                decode_audio(&tools, &info, t, rate, speed, id, &state, &cancel, &stamps)
            });
        }

        let fps = decoded_fps(info.video.fps(), speed);
        let video_cancel = CancelToken::new();
        let frames = start_video(
            VideoStart {
                tools,
                info,
                start: t,
                out,
                fps,
                mode: self.hw_decode,
            },
            &video_cancel,
            &stamps,
        );

        Session {
            id,
            cancel,
            video_cancel,
            start: t,
            speed,
            out,
            fps,
            frames,
            next: None,
            video_done: false,
            has_audio,
            playing: false,
            waiting: None,
            paused_at: t,
            silent_played: 0.0,
            silent_since: None,
            stamps,
            shown_at: t,
            late_since: None,
            caught_up: None,
        }
    }

    /// Plays from `t`: resumes the paused session standing there, otherwise
    /// starts a new one. `bounds`: where to stop or go round; `None`: to the
    /// end of the file.
    pub fn play(
        &mut self,
        tools: &FfTools,
        info: &Arc<MediaInfo>,
        t: f64,
        out: Out,
        gains: &[f32],
        bounds: Option<Bounds>,
    ) {
        let clicked = Instant::now();
        trace!("player: play at {t:.3}");
        self.flush_trace();
        let reused = self.prepare(tools, info, t, out, gains);
        self.source = Some(Source {
            tools: tools.clone(),
            info: info.clone(),
            out,
        });
        self.set_bounds(bounds);
        self.apply_limits();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.playing = true;
        // Before the first picture the sound waits for it (see `tick`).
        Self::pull(session);
        let picture = session.next.is_some() || session.video_done;
        session.waiting = (!picture).then_some(clicked);
        if let (true, Some(audio)) = (session.has_audio, &self.audio) {
            let mut st = lock(&audio.state);
            st.gains = gains.to_vec();
            st.target = if picture { 1.0 } else { 0.0 };
            st.first_sound = None;
            st.last_sound = None;
        }
        self.trace = crate::perf::on().then(|| PlayTrace {
            at: t,
            clicked,
            reused,
            has_audio: session.has_audio,
            kind: hwdecode::kind(info),
            stamps: session.stamps.clone(),
            shown: None,
        });
    }

    /// Writes the latest Play's timings once its picture shows and its
    /// sound started (or never did, after [`TRACE_GIVE_UP`]).
    fn note_play(&mut self, shown: bool) {
        let Some(trace) = self.trace.as_mut() else {
            return;
        };
        if shown && trace.shown.is_none() {
            trace.shown = Some(Instant::now());
        }
        let sounded = !trace.has_audio
            || self
                .audio
                .as_ref()
                .is_some_and(|a| lock(&a.state).first_sound.is_some());
        if (trace.shown.is_none() || !sounded) && trace.clicked.elapsed() < TRACE_GIVE_UP {
            return;
        }
        self.flush_trace();
    }

    /// Writes the latest Play's timings, as far as they go.
    fn flush_trace(&mut self) {
        let Some(trace) = self.trace.take() else {
            return;
        };
        let sound = self.audio.as_ref().and_then(|a| {
            let st = lock(&a.state);
            st.first_sound.map(|at| (at, st.latency))
        });
        crate::perf::log(trace.line(sound));
    }

    /// Pauses; returns where. Nothing is stopped: Play at the same place
    /// carries on with what is already decoded.
    pub fn pause(&mut self) -> Option<f64> {
        self.follow_wrap();
        self.flush_trace();
        let position = self.position()?;
        let session = self.session.as_mut()?;
        if !session.playing {
            return Some(session.paused_at);
        }
        trace!("player: pause at {position:.3}");
        session.playing = false;
        session.waiting = None;
        session.paused_at = position;
        session.shown_at = position;
        session.late_since = None;
        if let Some(since) = session.silent_since.take() {
            session.silent_played += since.elapsed().as_secs_f64();
        }
        if let Some(audio) = &self.audio {
            lock(&audio.state).target = 0.0;
        }
        Some(position)
    }

    /// Ends the session and its ffmpeg processes.
    pub fn stop(&mut self) {
        self.drop_standby();
        self.flush_trace();
        let Some(session) = self.session.take() else {
            return;
        };
        trace!("player: stop");
        // Dropping it ends its decoders.
        drop(session);
        if let Some(audio) = &self.audio {
            let mut st = lock(&audio.state);
            st.target = 0.0;
            st.level = 0.0;
            st.session = 0;
            st.queue.clear();
            st.limit = None;
            st.next = None;
            st.skip = 0;
        }
    }

    /// Where playback stops or goes round; takes effect at once, also while
    /// playing (the cut was changed, «Цикл» switched).
    pub fn set_bounds(&mut self, bounds: Option<Bounds>) {
        self.follow_wrap();
        if self.bounds == bounds {
            return;
        }
        // A next round decoded from another place is of no use.
        let again = bounds.and_then(|b| b.again);
        if self
            .standby
            .as_ref()
            .is_some_and(|s| again.is_none_or(|a| (s.start - a).abs() > 1e-6))
        {
            self.drop_standby();
        }
        self.bounds = bounds;
        self.apply_limits();
    }

    /// Tells the audio callback where this session and the next round end.
    fn apply_limits(&self) {
        let Some(audio) = &self.audio else { return };
        let limit = |start: f64, speed: f64| {
            self.bounds
                .map(|b| device_frames(start, b.until, audio.rate, speed))
        };
        let mut st = lock(&audio.state);
        if let Some(session) = self.session.as_ref().filter(|s| s.id == st.session) {
            st.limit = limit(session.start, session.speed);
        }
        if let Some(standby) = &self.standby
            && let Some(next) = st.next.as_mut().filter(|n| n.session == standby.id)
        {
            next.limit = limit(standby.start, standby.speed);
        }
    }

    fn drop_standby(&mut self) {
        let Some(standby) = self.standby.take() else {
            return;
        };
        standby.cancel.cancel();
        standby.video_cancel.cancel();
        if let Some(audio) = &self.audio {
            let mut st = lock(&audio.state);
            if st.next.as_ref().is_some_and(|n| n.session == standby.id) {
                st.next = None;
            }
        }
    }

    /// The sound card went on with the next round: so does the player.
    fn follow_wrap(&mut self) {
        let Some(standby) = &self.standby else { return };
        let wrapped = match (&self.audio, self.session.as_ref()) {
            (Some(audio), Some(session)) if session.has_audio => {
                lock(&audio.state).session == standby.id
            }
            _ => false,
        };
        if wrapped {
            self.promote();
        }
    }

    /// The next round becomes the playing session.
    fn promote(&mut self) {
        let Some(mut next) = self.standby.take() else {
            return;
        };
        trace!("player: again from {:.3}", next.start);
        if let Some(old) = self.session.take() {
            old.cancel.cancel();
            old.video_cancel.cancel();
        }
        next.playing = true;
        self.session = Some(next);
        self.went_round = true;
    }

    /// With «Цикл», starts decoding the next round in good time.
    fn keep_standby(&mut self, position: f64, until: f64) {
        let Some(again) = self.bounds.and_then(|b| b.again) else {
            return;
        };
        if self.standby.is_some() || position < until - LOOP_AHEAD {
            return;
        }
        let Some(source) = self.source.take() else {
            return;
        };
        trace!("player: next round ready at {again:.3}");
        let standby = self.open_session(&source.tools, &source.info, again, source.out, &[], true);
        self.standby = Some(standby);
        self.source = Some(source);
        self.apply_limits();
    }

    /// Whether a paused session has its first picture and sound decoded, so
    /// that Play shows and sounds at once.
    pub fn ready(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        Self::pull(session);
        let video = session.next.is_some() || session.video_done;
        let audio = !session.has_audio
            || self.audio.as_ref().is_none_or(|a| {
                let st = lock(&a.state);
                st.decoder_done || !st.queue.is_empty()
            });
        video && audio
    }

    /// Volume of each track, 0 when disabled. Takes effect immediately.
    pub fn set_gains(&self, gains: &[f32]) {
        if let Some(audio) = &self.audio {
            lock(&audio.state).gains = gains.to_vec();
        }
    }

    /// When the latest sound went to the device. For measuring.
    pub fn sound_times(&self) -> Option<SoundTimes> {
        let st = lock(&self.audio.as_ref()?.state);
        Some(SoundTimes {
            first: st.first_sound,
            last: st.last_sound,
            latency: st.latency,
            period: st.period,
        })
    }

    fn pull(session: &mut Session) {
        if session.next.is_none() && !session.video_done {
            match session.frames.pop() {
                Some(frame) => session.next = Some(frame),
                None => session.video_done = session.frames.ended(),
            }
        }
    }

    /// Position of the playing session in the file.
    fn position(&self) -> Option<f64> {
        let session = self.session.as_ref()?;
        if !session.playing || session.waiting.is_some() {
            return Some(session.paused_at);
        }
        let clock = match (session.has_audio, &self.audio) {
            (true, Some(a)) => a.position(),
            _ => {
                session.silent_played
                    + session
                        .silent_since
                        .map_or(0.0, |s| s.elapsed().as_secs_f64())
            }
        };
        Some(session.start + clock * session.speed)
    }

    pub fn tick(&mut self, duration: f64) -> Option<Tick> {
        let tick = self.advance(duration, true);
        self.note_play(tick.as_ref().is_some_and(|t| t.picture.is_some()));
        tick
    }

    /// [`Self::tick`] of a window nobody sees: the sound goes on, stops and
    /// goes round as ever, the pictures stay in the queue, so their ffmpeg
    /// waits instead of decoding for nothing. Back in view, [`Self::tick`]
    /// finds the picture far behind and decodes on from where the sound is.
    pub fn tick_unseen(&mut self, duration: f64) -> Option<Tick> {
        let tick = self.advance(duration, false);
        self.note_play(false);
        tick
    }

    fn advance(&mut self, duration: f64, seen: bool) -> Option<Tick> {
        self.follow_wrap();
        let wrapped = std::mem::take(&mut self.went_round);
        let until = self.bounds.map_or(duration, |b| b.until.min(duration));
        let session = self.session.as_mut()?;
        if !session.playing {
            return None;
        }
        Self::pull(session);
        // Play came before the first picture: the picture shown stays and the
        // sound waits until it is decoded, then both start together.
        if let Some(since) = session.waiting {
            if session.next.is_none() && !session.video_done && since.elapsed() < START_WAIT {
                return Some(Tick {
                    position: session.paused_at,
                    picture: None,
                    picture_at: session.paused_at,
                    ended: false,
                    wrapped,
                    late: false,
                });
            }
            session.waiting = None;
            if let (true, Some(audio)) = (session.has_audio, &self.audio) {
                let mut st = lock(&audio.state);
                st.target = 1.0;
                st.first_sound = None;
            }
        }
        // Without sound the clock waits for the first picture.
        if !session.has_audio && session.silent_since.is_none() {
            if session.next.is_none() && !session.video_done {
                return Some(Tick {
                    position: session.paused_at,
                    picture: None,
                    picture_at: session.paused_at,
                    ended: false,
                    wrapped,
                    late: false,
                });
            }
            session.silent_since = Some(Instant::now());
        }
        let position = self.position()?;
        // Without sound the wall clock reaches the end: round again.
        if position >= until
            && self.session.as_ref().is_some_and(|s| !s.has_audio)
            && self.standby.is_some()
        {
            self.promote();
            self.went_round = false;
            let start = self.session.as_ref()?.start;
            return Some(Tick {
                position: start,
                picture: None,
                picture_at: start,
                ended: false,
                wrapped: true,
                late: false,
            });
        }
        self.keep_standby(position, until);
        let looping = self.standby.is_some();
        let audio = self.audio.as_ref();
        let session = self.session.as_mut()?;
        let position = position.min(until);

        if !seen {
            session.late_since.get_or_insert_with(Instant::now);
            // How far the pictures are is not known; the clock stands still
            // once the sound is over, so that is the end as well.
            let (audio_done, cut_heard) = sound_over(session, audio);
            let audio_done = session.has_audio && audio_done;
            return Some(Tick {
                position,
                picture: None,
                picture_at: position,
                ended: !looping && (position >= until || cut_heard || audio_done),
                wrapped,
                late: false,
            });
        }

        // Nothing past the end of the cut is shown.
        let mut picture = None;
        let mut picture_at = position;
        while session
            .next
            .as_ref()
            .is_some_and(|(t, _)| *t <= position + 0.004 && *t < until - 0.0005)
        {
            picture = session.next.take().map(|(t, p)| {
                picture_at = t;
                p
            });
            Self::pull(session);
        }
        if picture.is_some() {
            session.shown_at = picture_at;
        }
        let late = !session.video_done
            && position < until - 0.0005
            && is_late(position, session.shown_at, session.speed);
        let now = Instant::now();
        session.late_since = if late {
            Some(session.late_since.unwrap_or(now))
        } else {
            None
        };
        let catch_up = session
            .late_since
            .is_some_and(|since| now.duration_since(since) >= CATCH_UP_AFTER)
            && session
                .caught_up
                .is_none_or(|at| now.duration_since(at) >= CATCH_UP_EVERY);
        if catch_up && let Some(source) = &self.source {
            let at = (position + CATCH_UP_LEAD * session.speed).min(until);
            trace!(
                "player: {:.2} s behind, the picture goes on from {at:.3}",
                position - session.shown_at
            );
            crate::perf::log(format_args!(
                "playback late by {:.0} ms at {:.1}x: frames skipped, decoding again from {at:.3}",
                (position - session.shown_at) / session.speed * 1000.0,
                session.speed
            ));
            session.video_cancel.cancel();
            session.frames.close();
            session.video_cancel = CancelToken::new();
            session.frames = start_video(
                VideoStart {
                    tools: &source.tools,
                    info: &source.info,
                    start: at,
                    out: session.out,
                    fps: session.fps,
                    mode: self.hw_decode,
                },
                &session.video_cancel,
                &session.stamps,
            );
            session.next = None;
            session.video_done = false;
            session.caught_up = Some(now);
            session.late_since = None;
        }

        let (audio_done, cut_heard) = sound_over(session, audio);
        let video_done = session.video_done && session.next.is_none();
        // With the next round waiting the callback goes on by itself.
        let ended = !looping && (position >= until || cut_heard || (video_done && audio_done));
        Some(Tick {
            position,
            picture,
            picture_at,
            ended,
            wrapped,
            late,
        })
    }
}

/// Whether the session's sound is played to its end (always, when it has
/// none), and whether all of the cut's was heard.
fn sound_over(session: &Session, audio: Option<&AudioOutput>) -> (bool, bool) {
    let Some(audio) = audio.filter(|_| session.has_audio) else {
        return (true, false);
    };
    let st = lock(&audio.state);
    let done = st.decoder_done && st.queue.len() < st.tracks * 2;
    // All of the cut handed over, and out of the speakers by now.
    let heard = st.limit.is_some_and(|l| st.played >= l)
        && st
            .last_sound
            .is_none_or(|t| Instant::now() >= t + Duration::from_secs_f64(st.latency));
    (done, heard)
}

/// A session's pictures: one ffmpeg from `start` on, into `frames`.
/// What a picture decoder is started with.
struct VideoStart<'a> {
    tools: &'a FfTools,
    info: &'a Arc<MediaInfo>,
    start: f64,
    out: Out,
    fps: f64,
    mode: HwDecode,
}

/// Starts decoding pictures from `job.start` on, in the background; returns
/// the queue they come into.
fn start_video(
    job: VideoStart,
    cancel: &CancelToken,
    stamps: &Arc<Mutex<Stamps>>,
) -> Arc<FrameQueue> {
    let frames = FrameQueue::new(video_queue(job.out.size), job.fps);
    let video = VideoJob {
        tools: job.tools.clone(),
        info: job.info.clone(),
        start: job.start,
        out: job.out,
        fps: job.fps,
        mode: job.mode,
        cancel: cancel.clone(),
        frames: frames.clone(),
        stamps: stamps.clone(),
    };
    std::thread::spawn(move || video.run());
    frames
}

struct VideoJob {
    tools: FfTools,
    info: Arc<MediaInfo>,
    start: f64,
    out: Out,
    fps: f64,
    mode: HwDecode,
    cancel: CancelToken,
    frames: Arc<FrameQueue>,
    stamps: Arc<Mutex<Stamps>>,
}

impl VideoJob {
    fn run(self) {
        self.decode();
        self.frames.finish();
    }

    fn spawn(&self, card: bool) -> Option<VideoPipe> {
        trace!(
            "video: spawning ffmpeg at {:.3} (video card: {card})",
            self.start
        );
        let pipe = VideoPipe::spawn(
            &self.tools,
            &self.info,
            self.start,
            self.out,
            self.fps,
            card,
            &self.cancel,
        );
        // From the first try on: a second one on the processor counts too.
        lock(&self.stamps)
            .video_spawned
            .get_or_insert_with(Instant::now);
        pipe.ok()
    }

    fn decode(&self) {
        let kind = hwdecode::kind(&self.info);
        let mut card = hwdecode::wanted(self.mode, &kind);
        // On the video card the processor is left to a game. When the card
        // gives no picture at all, the processor takes over, and the card is
        // not tried again for this kind of video.
        let mut pipe = match self.spawn(card) {
            Some(pipe) => pipe,
            None if card => {
                hwdecode::failed(&kind);
                card = false;
                let Some(pipe) = self.spawn(false) else {
                    return;
                };
                pipe
            }
            None => return,
        };
        let mut opening = pipe.next_frame();
        if opening.is_none() && card && !self.cancel.is_cancelled() {
            hwdecode::failed(&kind);
            card = false;
            let Some(soft) = self.spawn(false) else {
                return;
            };
            pipe = soft;
            opening = pipe.next_frame();
        }
        {
            let mut st = lock(&self.stamps);
            st.first_packet = pipe.first_byte;
            st.first_frame = opening.is_some().then(Instant::now);
            st.card = Some(card);
        }
        if opening.is_some() {
            trace!("video: first frame decoded");
            // With this session's first picture there, «Авто» may measure the card.
            hwdecode::measure_once(
                self.mode,
                &self.tools,
                &self.info,
                self.start,
                self.out,
                self.fps,
            );
        }
        while let Some(frame) = opening.take().or_else(|| pipe.next_frame()) {
            // Waits while the queue is full (paused, or far enough ahead).
            if !self.frames.push(frame) {
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_audio(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    rate: u32,
    speed: f64,
    id: u64,
    state: &Mutex<AudioState>,
    cancel: &CancelToken,
    stamps: &Mutex<Stamps>,
) {
    let finish = || lock(state).mark_done(id);
    trace!("audio: spawning ffmpeg at {start:.3}");
    let spawned = AudioPipe::spawn_at_tempo(tools, info, start, rate, speed, cancel);
    lock(stamps).audio_spawned = Some(Instant::now());
    let Ok(Some(mut pipe)) = spawned else {
        finish();
        return;
    };
    let mut first = true;
    let per_frame = info.audio.len() * 2;
    let max_queued = (rate as f64 * AUDIO_AHEAD) as usize * per_frame;
    // Small reads: the first samples reach the queue sooner.
    let mut buf = Vec::with_capacity(1024 * per_frame);
    loop {
        if cancel.is_cancelled() {
            return;
        }
        // This session's queue, or the next round's until the callback goes on with it.
        let queued = match lock(state).queue_of(id) {
            Some(queue) => queue.len(),
            None => return,
        };
        if queued >= max_queued {
            // Paused, or far enough ahead: ffmpeg waits on its full pipe meanwhile.
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        buf.clear();
        let more = pipe.read_into(&mut buf, 1024);
        if first {
            trace!("audio: first samples decoded");
            lock(stamps).audio_first = Some(Instant::now());
            first = false;
        }
        let mut st = lock(state);
        if !st.push(id, &buf) {
            return;
        }
        if !more {
            st.mark_done(id);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone at half scale (below the limiter) that changes sign every
    /// sample: the worst case for a click, any sudden gain change is a jump.
    fn loud(frames: usize) -> AudioState {
        AudioState {
            tracks: 1,
            gains: vec![1.0],
            queue: (0..frames * 2)
                .map(|i| if (i / 2) % 2 == 0 { 0.5 } else { -0.5 })
                .collect(),
            ..Default::default()
        }
    }

    fn levels(st: &AudioState, used: usize) -> Vec<f32> {
        st.scratch[..used * 2]
            .chunks(2)
            .map(|f| f[0].abs() / 0.5)
            .collect()
    }

    #[test]
    fn sound_fades_in_and_out_without_jumps() {
        let rate = 48_000.0;
        let step = (1.0 / (FADE * rate)) as f32;
        let fade_frames = (FADE * rate) as usize;
        let mut st = loud(48_000);

        // Paused: nothing is taken.
        assert_eq!(render(&mut st, 480, 2, step, 0), 0);
        assert_eq!(st.queue.len(), 96_000);

        // Play: rises from silence to full over the fade, never by more than a step.
        st.target = 1.0;
        let mut heard = Vec::new();
        for _ in 0..2 {
            let used = render(&mut st, 480, 2, step, 0);
            assert_eq!(used, 480);
            heard.extend(levels(&st, used));
        }
        assert!(heard[0] <= step * 1.01, "starts at {}", heard[0]);
        assert!(heard.windows(2).all(|w| (w[1] - w[0]).abs() <= step * 1.01));
        // Full level after the fade (give or take a frame of rounding).
        assert!(heard[fade_frames - 1] > 0.99);
        assert!(
            heard[fade_frames + 1..]
                .iter()
                .all(|l| (l - 1.0).abs() < 1e-6)
        );

        // Pause: falls to silence over the fade, then stops taking samples.
        st.target = 0.0;
        let left = st.queue.len();
        let used = render(&mut st, 480, 2, step, 0);
        assert!((fade_frames..=fade_frames + 1).contains(&used), "{used}");
        let fading = levels(&st, used);
        assert!((fading[0] - (1.0 - step)).abs() < 1e-4);
        assert!(
            fading
                .windows(2)
                .all(|w| w[1] <= w[0] + 1e-6 && w[0] - w[1] <= step * 1.01)
        );
        assert!(*fading.last().unwrap() < 1e-6);
        assert_eq!(st.queue.len(), left - used * 2);
        assert_eq!(render(&mut st, 480, 2, step, 0), 0);

        // Resume: carries on with the next sample, rising again.
        let next = st.queue[0];
        st.target = 1.0;
        let used = render(&mut st, 480, 2, step, 0);
        assert_eq!(used, 480);
        assert!((st.scratch[0] - next * step).abs() < 1e-6);
        assert!(next.abs() == 0.5);
    }

    #[test]
    fn a_dry_queue_gives_what_there_is() {
        let mut st = loud(100);
        st.target = 1.0;
        assert_eq!(render(&mut st, 480, 2, 0.01, 0), 100);
        assert!(st.queue.is_empty());
        assert_eq!(render(&mut st, 480, 2, 0.01, 0), 0);
    }

    #[test]
    fn nothing_past_the_end_of_the_cut_is_heard() {
        let rate = 48_000.0;
        let step = (1.0 / (FADE * rate)) as f32;
        let fade_frames = (FADE * rate) as usize;
        let mut st = loud(4_800);
        st.target = 1.0;
        st.level = 1.0;
        st.limit = Some(300);
        let used = render(&mut st, 480, 2, step, 0);
        assert_eq!(used, 300);
        st.played += used as u64;
        let heard = levels(&st, used);
        // Full until the fade, then down to silence on the very last frame, without jumps.
        assert!(
            heard[..300 - fade_frames]
                .iter()
                .all(|l| (l - 1.0).abs() < 1e-6)
        );
        assert!(
            heard
                .windows(2)
                .all(|w| w[1] <= w[0] + 1e-6 && w[0] - w[1] <= step * 1.01)
        );
        assert!(heard[299] < 1e-6);
        // At the limit nothing more is taken.
        assert_eq!(render(&mut st, 480, 2, step, 0), 0);
        assert_eq!(st.queue.len(), (4_800 - 300) * 2);
        assert!(st.at_end(0));
    }

    #[test]
    fn the_next_round_goes_on_where_the_cut_ends() {
        let step = (1.0 / (FADE * 48_000.0)) as f32;
        let mut st = loud(1_000);
        st.session = 1;
        st.target = 1.0;
        st.level = 1.0;
        st.limit = Some(300);
        // Not at the end yet, or nothing decoded for the next round: no wrap.
        st.next = Some(NextAudio {
            session: 2,
            queue: VecDeque::new(),
            done: false,
            limit: Some(500),
        });
        assert!(!st.wrap(100));
        assert!(!st.wrap(300));
        st.next.as_mut().unwrap().queue = loud(1_000).queue;
        assert!(!st.wrap(299));
        // Paused at the end: no wrap either.
        st.target = 0.0;
        assert!(!st.wrap(300));
        st.target = 1.0;

        // One buffer: the end of the cut, then the next round in the same buffer.
        let lead = render(&mut st, 480, 2, step, 0);
        assert_eq!(lead, 300);
        assert!(st.wrap(lead as u64));
        assert_eq!(
            (st.session, st.played, st.limit, st.level),
            (2, 0, Some(500), 0.0)
        );
        assert!(st.next.is_none());
        let more = render(&mut st, 480 - lead, 2, step, lead);
        assert_eq!(more, 180);
        let heard = levels(&st, lead + more);
        // Silent at the seam, the new round rising from there.
        assert!(heard[299] < 1e-6 && heard[300] <= step * 1.01);
        assert!(heard[300..].windows(2).all(|w| w[1] >= w[0] - 1e-6));
        // The old decoder's samples now go nowhere, the new one's to the queue.
        assert!(st.queue_of(1).is_none());
        assert!(st.queue_of(2).is_some());
    }

    #[test]
    fn faster_playback_reaches_the_end_of_the_cut_sooner() {
        // 3 s of the file: 6 s at half speed, 1.5 s at twice the speed.
        assert_eq!(device_frames(10.0, 13.0, 48000, 1.0), 144_000);
        assert_eq!(device_frames(10.0, 13.0, 48000, 0.5), 288_000);
        assert_eq!(device_frames(10.0, 13.0, 48000, 2.0), 72_000);
        assert!(sounds_at(0.5) && sounds_at(1.0) && sounds_at(2.0));
        assert!(
            sounds_at(4.0),
            "4× sounds: a chain of atempo keeps the pitch"
        );
        assert!(!sounds_at(8.0));
        assert!(!sounds_at(10.0), "silent above 4×");
    }

    #[test]
    fn fast_playback_decodes_no_more_than_the_screen_shows() {
        assert_eq!(decoded_fps(30.0, 1.0), 30.0);
        assert_eq!(decoded_fps(60.0, 2.0), 30.0);
        assert_eq!(decoded_fps(60.0, 4.0), 15.0);
        // Silent above 4×: thirty pictures a second of playback.
        assert_eq!(decoded_fps(60.0, 10.0), 3.0);
        assert_eq!(decoded_fps(24.0, 0.25), 24.0);
    }

    #[test]
    fn a_picture_far_behind_the_clock_is_late() {
        assert!(!is_late(10.0, 10.0, 1.0));
        assert!(!is_late(10.1, 10.0, 1.0));
        assert!(is_late(10.2, 10.0, 1.0));
        // At 10× the same seconds of the file are a tenth of the wait.
        assert!(!is_late(11.0, 10.0, 10.0));
        assert!(is_late(12.0, 10.0, 10.0));
    }

    fn picture() -> Picture {
        Picture {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        }
    }

    #[test]
    fn the_decoder_is_prepared_once_the_cursor_rests() {
        assert!((150..=250).contains(&SETTLE.as_millis()), "{SETTLE:?}");
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut settle = Settle::default();
        // A new place waits the whole time; resting there counts down.
        assert_eq!(settle.left(5.0, at(0)), SETTLE);
        assert_eq!(
            settle.left(5.0, at(100)),
            SETTLE - Duration::from_millis(100)
        );
        // Moved before it was over (a click, a handle dragged): anew from there.
        assert_eq!(settle.left(6.0, at(120)), SETTLE);
        assert_eq!(
            settle.left(6.0, at(120) + SETTLE - Duration::from_millis(1)),
            Duration::from_millis(1)
        );
        assert_eq!(settle.left(6.0, at(120) + SETTLE), Duration::ZERO);
        assert_eq!(settle.left(6.0, at(5000)), Duration::ZERO, "stays ready");
        // While playing or dragging it is reset: the next rest waits again.
        settle.reset();
        assert_eq!(settle.left(6.0, at(5000)), SETTLE);
    }

    /// A video of `seconds` without sound, and an output for it.
    fn silent(path: &std::path::Path, seconds: u32) -> (Arc<MediaInfo>, Out) {
        let json = format!(
            r#"{{"streams":[{{"index":0,"codec_type":"video","codec_name":"h264","width":64,
            "height":36,"avg_frame_rate":"25/1","r_frame_rate":"25/1"}}],
            "format":{{"duration":"{seconds}"}}}}"#
        );
        let info = framecut_core::probe::parse(json.as_bytes(), path).unwrap();
        let out = Out {
            size: (64, 36),
            scaler: framecut_core::decode::Scaler::FastBilinear,
        };
        (Arc::new(info), out)
    }

    /// A player that does not open the sound device.
    fn mute() -> Player {
        let mut player = Player::new();
        player.audio_tried = true;
        player
    }

    #[test]
    fn unseen_playback_leaves_the_pictures_and_still_ends_or_goes_round() {
        let tools = FfTools {
            ffmpeg: "no-such-ffmpeg".into(),
            ffprobe: "no-such-ffprobe".into(),
        };
        let (info, out) = silent(std::path::Path::new("no-such.mp4"), 10);
        for again in [None, Some(0.0)] {
            let mut player = mute();
            let bounds = Bounds { until: 0.3, again };
            player.play(&tools, &info, 0.0, out, &[], Some(bounds));
            // Pictures decoded ahead, as if its ffmpeg were there.
            let queue = FrameQueue::new(8, 25.0);
            for k in 0..8 {
                assert!(queue.push((k as f64 / 25.0, picture())));
            }
            let session = player.session.as_mut().unwrap();
            session.frames = queue.clone();
            session.video_done = false;
            let started = Instant::now();
            let tick = player.tick_unseen(info.duration).unwrap();
            assert!(!tick.ended && !tick.wrapped);
            let last = loop {
                std::thread::sleep(Duration::from_millis(20));
                let tick = player.tick_unseen(info.duration).unwrap();
                assert!(tick.picture.is_none() && !tick.late);
                if tick.ended || tick.wrapped {
                    break tick;
                }
                assert_eq!(queue.len(), 7, "one taken to start with, no more");
                assert!(started.elapsed() < Duration::from_secs(5));
            };
            assert!(started.elapsed() >= Duration::from_millis(280));
            assert_eq!(
                (last.ended, last.wrapped),
                (again.is_none(), again.is_some())
            );
        }
    }

    #[test]
    fn the_picture_catches_up_once_it_is_seen_again() {
        let Ok(tools) = FfTools::locate() else {
            eprintln!("ffmpeg/ffprobe not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silent.mp4");
        let mut make = framecut_core::process::command(
            &tools.ffmpeg,
            framecut_core::process::Priority::Normal,
        );
        make.args(["-v", "error", "-f", "lavfi", "-i"])
            .args(["testsrc=size=64x36:rate=25:duration=20", "-c:v", "libx264"])
            .args(["-pix_fmt", "yuv420p", "-g", "25"])
            .arg(&path);
        assert!(make.status().unwrap().success());
        let (info, out) = silent(&path, 20);
        let mut player = mute();
        player.play(&tools, &info, 0.0, out, &[], None);
        let watch = |player: &mut Player, seen: bool, until: &dyn Fn(&Tick) -> bool| {
            let started = Instant::now();
            loop {
                let tick = if seen {
                    player.tick(info.duration)
                } else {
                    player.tick_unseen(info.duration)
                }
                .unwrap();
                if until(&tick) {
                    return tick;
                }
                assert!(started.elapsed() < Duration::from_secs(12));
                std::thread::sleep(Duration::from_millis(15));
            }
        };
        watch(&mut player, true, &|t| t.picture.is_some());
        // Longer than the pictures decoded ahead last.
        watch(&mut player, false, &|t| t.position > 3.0);
        watch(&mut player, true, &|t| {
            t.picture.is_some() && t.position - t.picture_at < LATE
        });
    }

    #[test]
    fn the_queue_of_pictures_does_not_grow_past_its_limit() {
        let queue = FrameQueue::new(8, 25.0);
        let pushed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let producer = {
            let (queue, pushed) = (queue.clone(), pushed.clone());
            std::thread::spawn(move || {
                for k in 0..100 {
                    if !queue.push((k as f64 / 25.0, picture())) {
                        return false;
                    }
                    pushed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                true
            })
        };
        let settle = || std::thread::sleep(Duration::from_millis(100));
        settle();
        // Nobody takes them: the decoder waits with the queue full.
        assert_eq!(queue.len(), 8);
        assert_eq!(pushed.load(std::sync::atomic::Ordering::SeqCst), 8);
        // Three taken, in order: three more come, and no more.
        for k in 0..3 {
            assert_eq!(queue.pop().map(|(t, _)| t), Some(k as f64 / 25.0));
        }
        settle();
        assert_eq!(queue.len(), 8);
        assert_eq!(pushed.load(std::sync::atomic::Ordering::SeqCst), 11);
        // The session goes: the waiting decoder is let go.
        queue.close();
        assert!(!producer.join().unwrap());
        assert!(!queue.ended(), "not ended by the decoder");
    }

    #[test]
    fn pictures_before_the_target_are_dropped() {
        let queue = FrameQueue::new(30, 25.0);
        for k in 0..5 {
            assert!(queue.push((10.0 + k as f64 * 0.04, picture())));
        }
        // On a picture's own time: it is the first one kept.
        queue.skip_to(10.08);
        assert_eq!(queue.pop().map(|(t, _)| (t * 100.0).round()), Some(1008.0));
        // Between two: the one still on screen there is kept.
        queue.skip_to(10.13);
        assert_eq!(queue.pop().map(|(t, _)| (t * 100.0).round()), Some(1012.0));
        // Pictures still to come from before it are dropped as they arrive.
        queue.skip_to(10.5);
        assert!(queue.push((10.2, picture())));
        assert!(queue.push((10.48, picture())));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.pop().map(|(t, _)| (t * 100.0).round()), Some(1048.0));
        queue.finish();
        assert!(queue.ended());
    }

    #[test]
    fn sound_before_the_target_is_dropped_and_counted_as_played() {
        let mut st = loud(100);
        st.session = 7;
        // 150 frames on: the 100 queued go, and 50 of what comes next.
        st.skip_ahead(150);
        assert!(st.queue.is_empty());
        assert_eq!((st.skip, st.played), (50, 150));
        assert!(st.push(7, loud(80).queue.make_contiguous()));
        assert_eq!(st.queue.len(), 30 * 2);
        assert_eq!(st.skip, 0);
        // Samples of a decoder that is gone are not taken.
        assert!(!st.push(3, &[0.0, 0.0]));
    }

    #[test]
    fn pictures_decoded_ahead_fit_in_their_memory() {
        assert_eq!(video_queue((1280, 720)), 13);
        assert_eq!(video_queue((640, 360)), 30);
        assert_eq!(video_queue((3840, 2160)), 8);
        assert!(video_queue((1280, 720)) * 1280 * 720 * 4 <= VIDEO_BUDGET);
    }

    #[test]
    fn timings_before_play_are_negative() {
        let t0 = Instant::now() + Duration::from_secs(1);
        assert_eq!(ms_since(t0, Some(t0 + Duration::from_millis(42))), "42");
        assert_eq!(ms_since(t0, Some(t0 - Duration::from_millis(300))), "-300");
        assert_eq!(ms_since(t0, None), "-");
    }

    #[test]
    fn a_cut_is_counted_in_frames_of_the_device() {
        assert_eq!(frames_between(10.0, 12.5, 48_000), 120_000);
        assert_eq!(frames_between(12.5, 10.0, 48_000), 0);
    }
}
