//! Building the ffmpeg command for an export and running it.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use crate::config::{self, AudioMode, ExportMode, OutputFormat, PreciseSettings, VideoCodec};
use crate::decode;
use crate::encoders::{self, Encoder, Tuning};
use crate::frames;
use crate::probe::{self, AudioStream, MediaInfo};
use crate::process::{self, CancelToken, Priority, Proc};
use crate::sizefit::{self, Plan, Refusal};
use crate::tools::FfTools;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackSetting {
    pub enabled: bool,
    /// 1.0 is unchanged; up to 2.0.
    pub volume: f32,
}

impl Default for TrackSetting {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 1.0,
        }
    }
}

impl TrackSetting {
    fn unchanged(&self) -> bool {
        (self.volume - 1.0).abs() < 0.005
    }
}

mod formats;
pub use formats::{
    GIF_BYTES_PER_PIXEL, GIF_LONG_SECS, GifFit, GifPlan, estimate_gif, estimate_webm, gif_fit,
    gif_plan, gif_refusal,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Mkv,
    WebM,
    Gif,
}

impl Container {
    pub fn extension(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
            Container::WebM => "webm",
            Container::Gif => "gif",
        }
    }

    fn format(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "matroska",
            Container::WebM => "webm",
            Container::Gif => "gif",
        }
    }
}

/// A GIF's frame rate and width (0: the source's), as chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifOptions {
    pub fps: u32,
    pub width: u32,
}

impl Default for GifOptions {
    fn default() -> Self {
        Self {
            fps: config::DEFAULT_GIF_FPS,
            width: config::DEFAULT_GIF_WIDTH,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    /// MP4 (the modes below), WebM or GIF. WebM and GIF are always encoded by
    /// the processor: `mode` only tells whether to fit a size.
    pub format: OutputFormat,
    pub gif: GifOptions,
    pub mode: ExportMode,
    pub codec: VideoCodec,
    /// What [`ExportMode::Precise`] makes.
    pub precise: PreciseSettings,
    pub encoder: Encoder,
    /// How a video card encoder is driven (the processor's settings are fixed).
    pub tuning: Tuning,
    /// A video card encoder that fails is replaced by the processor;
    /// otherwise the export fails.
    pub fallback: bool,
    pub audio_mode: AudioMode,
    /// One per entry of `MediaInfo::audio`.
    pub tracks: Vec<TrackSetting>,
    /// The limit for [`ExportMode::FitSize`], megabytes of 1 048 576 bytes.
    pub size_limit_mb: f64,
}

/// Whether an export with `settings` encodes video. «Быстрый» to MP4 copies
/// it: no encoder, video card or driver is asked anything.
pub fn encodes_video(settings: &Settings) -> bool {
    settings.format != OutputFormat::Mp4 || settings.mode != ExportMode::Fast
}

pub(crate) const MP4_VIDEO: &[&str] = &["h264", "hevc", "av1", "mpeg4", "vp9"];
pub(crate) const MP4_AUDIO: &[&str] = &["aac", "mp3", "opus", "ac3", "eac3", "flac", "alac"];
/// AAC bitrate of audio tracks the fast mode encodes (a mix, a changed
/// volume), and of the precise mode when the source's is unknown, kbit/s.
pub const AUDIO_KBPS: u32 = 192;

/// What a precise export makes of this source: its settings with "as the
/// source" filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreciseOut {
    pub width: u32,
    pub height: u32,
    /// The picture is made smaller than the source.
    pub scaled: bool,
    pub fps: f64,
    /// The frame rate is lowered.
    pub fps_changed: bool,
    pub video_kbps: u32,
    /// For each audio track.
    pub audio_kbps: u32,
}

/// The shorter side of the picture as shown: 1080 for 1920×1080 and 1080×1920.
pub fn source_short_side(info: &MediaInfo) -> u32 {
    let (w, h) = info.video.display_size();
    w.min(h)
}

/// Whether the resolution `short` (the shorter side, 720 for 720p) can be
/// chosen for a source whose shorter side is `source_short`: anything up to
/// the source's own, never above it (that would only blow the picture up).
/// The source's own size is no scaling at all.
pub fn resolution_allowed(source_short: u32, short: u32) -> bool {
    short > 0 && short <= source_short
}

/// The resolutions of [`config::RESOLUTIONS`] with whether each can be chosen
/// for this picture size (by its shorter side: 1080×1920 counts as 1080).
pub fn resolution_choices(width: u32, height: u32) -> Vec<(u32, bool)> {
    let source_short = width.min(height);
    config::RESOLUTIONS
        .iter()
        .map(|&s| (s, resolution_allowed(source_short, s)))
        .collect()
}

/// The source's video bitrate, kbit/s, when the file tells or its size does.
pub fn source_video_kbps(info: &MediaInfo) -> Option<u32> {
    crate::estimate::average_rates(info).map(|r| (r.video / 1000.0).round().max(1.0) as u32)
}

/// The highest stated bitrate among the enabled audio tracks, kbit/s, kept
/// within what AAC is offered at; [`AUDIO_KBPS`] when none states one.
pub fn source_audio_kbps(info: &MediaInfo, tracks: &[TrackSetting]) -> u32 {
    let (low, high) = (
        config::AUDIO_BITRATES[0],
        config::AUDIO_BITRATES[config::AUDIO_BITRATES.len() - 1],
    );
    info.audio
        .iter()
        .zip(tracks)
        .filter(|(_, t)| t.enabled)
        .filter_map(|(a, _)| a.bit_rate)
        .map(|b| (b / 1000.0).round() as u32)
        .max()
        .map_or(AUDIO_KBPS, |k| k.clamp(low, high))
}

/// [`PreciseSettings`] for this source. Size and frame rate are never raised
/// above the source's: that only costs bits.
pub fn precise_out(info: &MediaInfo, settings: &Settings) -> PreciseOut {
    let p = &settings.precise;
    let (w, h) = info.video.display_size();
    let source_short = w.min(h);
    // The source's own size is no scaling: no filter at all.
    let short = p
        .short_side
        .filter(|&s| resolution_allowed(source_short, s) && s < source_short);
    let (width, height) = match short {
        Some(s) => sizefit::scaled_size(w, h, s),
        None => (w, h),
    };
    let source_fps = info.video.fps();
    let lower_fps = p
        .fps
        .map(|f| f.clamp(config::FPS_RANGE.0, config::FPS_RANGE.1))
        .filter(|&f| f < source_fps - 0.01);
    let video_kbps = match p.video_mbps {
        Some(mbps) => (mbps.clamp(config::VIDEO_MBPS_RANGE.0, config::VIDEO_MBPS_RANGE.1) * 1000.0)
            .round() as u32,
        // Nothing to go by: twice what "fit to size" thinks the least for this size.
        None => source_video_kbps(info).unwrap_or_else(|| {
            let rung = sizefit::rung_for(width.min(height));
            2 * if lower_fps.unwrap_or(source_fps) > 30.5 {
                rung.min_kbps_high_fps
            } else {
                rung.min_kbps
            }
        }),
    };
    PreciseOut {
        width,
        height,
        scaled: short.is_some(),
        fps: lower_fps.unwrap_or(source_fps),
        fps_changed: lower_fps.is_some(),
        video_kbps,
        audio_kbps: p
            .audio_kbps
            .unwrap_or_else(|| source_audio_kbps(info, &settings.tracks)),
    }
}

/// Scaling and frame rate filters of a precise export, if any are needed.
fn precise_filters(out: &PreciseOut) -> Option<String> {
    let mut filters = Vec::new();
    if out.scaled {
        filters.push(format!(
            "scale={}:{}:flags=lanczos,setsar=1",
            out.width, out.height
        ));
    }
    if out.fps_changed {
        filters.push(format!("fps={}", trim_number(out.fps)));
    }
    (!filters.is_empty()).then(|| filters.join(","))
}

/// 30 rather than 30.000000, 29.97 kept as it is.
fn trim_number(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[derive(Debug, Clone, PartialEq)]
enum AudioOut {
    /// Stream copy of the stream with this absolute index.
    Copy(usize),
    /// Encoded from a filter graph output.
    Encode { label: String, title: String },
}

#[derive(Debug, Clone, PartialEq)]
struct AudioPlan {
    graph: Vec<String>,
    outputs: Vec<AudioOut>,
}

fn track_chain(stream: &AudioStream, setting: &TrackSetting, limit: bool, label: &str) -> String {
    // The same conversion as the preview uses, so the export sounds the same.
    let mut chain = decode::stereo_chain(stream, 48000, "fltp");
    if !setting.unchanged() {
        chain += &format!(",volume={:.3}", setting.volume);
    }
    if limit {
        chain += LIMITER;
    }
    chain + &format!("[{label}]")
}

/// Catches peaks above -0.4 dBFS without changing the overall level.
const LIMITER: &str = ",alimiter=limit=0.95:level=0:latency=1";

fn plan_audio(info: &MediaInfo, settings: &Settings) -> AudioPlan {
    // Re-encoding modes encode every track; only the fast mode may copy.
    let precise = settings.mode != ExportMode::Fast;
    // The precise mode's "sound" switched off: no track at all.
    let muted = settings.mode == ExportMode::Precise && !settings.precise.audio;
    let enabled: Vec<(usize, &TrackSetting)> = info
        .audio
        .iter()
        .enumerate()
        .zip(&settings.tracks)
        .filter(|(_, s)| s.enabled && !muted)
        .map(|((ordinal, _), s)| (ordinal, s))
        .collect();
    let mut plan = AudioPlan {
        graph: Vec::new(),
        outputs: Vec::new(),
    };
    match settings.audio_mode {
        AudioMode::Mix => match enabled.as_slice() {
            [] => {}
            [(k, s)] if !precise && s.unchanged() => {
                plan.outputs.push(AudioOut::Copy(info.audio[*k].index));
            }
            [(k, s)] => {
                plan.graph
                    .push(track_chain(&info.audio[*k], s, s.volume > 1.0, "mix"));
                plan.outputs.push(AudioOut::Encode {
                    label: "mix".into(),
                    title: info.audio[*k].label(*k),
                });
            }
            many => {
                for (n, (k, s)) in many.iter().enumerate() {
                    plan.graph
                        .push(track_chain(&info.audio[*k], s, false, &format!("m{n}")));
                }
                let inputs: String = (0..many.len()).map(|n| format!("[m{n}]")).collect();
                plan.graph.push(format!(
                    "{inputs}amix=inputs={}:duration=longest:normalize=0{LIMITER}[mix]",
                    many.len()
                ));
                plan.outputs.push(AudioOut::Encode {
                    label: "mix".into(),
                    title: crate::i18n::t("export.mix_title").into(),
                });
            }
        },
        AudioMode::Separate => {
            for (k, s) in enabled {
                let stream = &info.audio[k];
                if !precise && s.unchanged() {
                    plan.outputs.push(AudioOut::Copy(stream.index));
                } else {
                    let label = format!("s{k}");
                    plan.graph
                        .push(track_chain(stream, s, s.volume > 1.0, &label));
                    plan.outputs.push(AudioOut::Encode {
                        label,
                        title: stream.label(k),
                    });
                }
            }
        }
    }
    plan
}

/// ffmpeg says how far it is on its stdout, 5 times a second instead of its
/// usual 2, so that a progress bar has something to follow. `-stats_period`
/// is there since ffmpeg 4.4.
pub(crate) const PROGRESS_ARGS: [&str; 5] =
    ["-progress", "pipe:1", "-stats_period", "0.2", "-nostats"];

/// Audio tracks the result will have.
pub fn audio_outputs(info: &MediaInfo, settings: &Settings) -> usize {
    plan_audio(info, settings).outputs.len()
}

/// What one audio track of the result is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOutput {
    /// Copied unchanged from this entry of [`MediaInfo::audio`].
    Copy(usize),
    /// Encoded to AAC: a mix, a track with its volume changed, or any track of
    /// a re-encoding mode.
    Encode,
}

/// The result's audio tracks, in order.
pub fn audio_layout(info: &MediaInfo, settings: &Settings) -> Vec<AudioOutput> {
    plan_audio(info, settings)
        .outputs
        .iter()
        .map(|out| match out {
            AudioOut::Copy(index) => info
                .audio
                .iter()
                .position(|a| a.index == *index)
                .map_or(AudioOutput::Encode, AudioOutput::Copy),
            AudioOut::Encode { .. } => AudioOutput::Encode,
        })
        .collect()
}

/// WebM and GIF as chosen; for MP4, MP4 when every stream fits into it,
/// otherwise MKV.
pub fn container_for(info: &MediaInfo, settings: &Settings) -> Container {
    match settings.format {
        OutputFormat::WebM => return Container::WebM,
        OutputFormat::Gif => return Container::Gif,
        OutputFormat::Mp4 => {}
    }
    if settings.mode != ExportMode::Fast {
        return Container::Mp4;
    }
    let audio_fits = plan_audio(info, settings)
        .outputs
        .iter()
        .all(|out| match out {
            AudioOut::Copy(index) => info
                .audio
                .iter()
                .find(|a| a.index == *index)
                .is_some_and(|a| MP4_AUDIO.contains(&a.codec.as_str())),
            AudioOut::Encode { .. } => true,
        });
    if audio_fits && MP4_VIDEO.contains(&info.video.codec.as_str()) {
        Container::Mp4
    } else {
        Container::Mkv
    }
}

fn secs(t: f64) -> String {
    format!("{:.6}", t.max(0.0))
}

/// The full argument list. `start` is where the output really begins: for the fast
/// mode it must already be a keyframe.
pub fn build_args(
    info: &MediaInfo,
    start: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
) -> Vec<OsString> {
    let margin = largest_margin(info, start, None);
    build_args_with(info, start, margin, end, settings, container, output)
}

/// The most the fast mode may need: 16 frames of reordering delay, the most
/// H.264 and HEVC allow, but less than half the distance to the previous
/// keyframe, which must still be dropped.
pub fn largest_margin(info: &MediaInfo, start: f64, previous_keyframe: Option<f64>) -> f64 {
    let mut margin = 16.0 * info.video.frame_duration() + 0.001;
    if let Some(p) = previous_keyframe.filter(|&p| p < start) {
        margin = margin.min((start - p) / 2.0);
    }
    margin
}

/// How much earlier than the keyframe at `start` the fast mode's output seek
/// must be. Copying begins at the first keyframe whose *decoding* time is not
/// before the seek point, and that time is earlier than the keyframe's
/// presentation time by the reordering delay. ffprobe does not report that
/// delay reliably (an HEVC file with has_b_frames=2 needed 5 frames), so short
/// dry runs of the copy find the smallest margin that keeps the keyframe: the
/// smaller it is, the less copied audio leads the picture.
pub fn copy_margin(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    previous_keyframe: Option<f64>,
    cancel: &CancelToken,
) -> f64 {
    let largest = largest_margin(info, start, previous_keyframe);
    if start <= 0.0 {
        return largest;
    }
    let frame = info.video.frame_duration();
    let delay = info.video.reorder_delay as f64;
    let mut candidates: Vec<f64> = [delay + 1.0, delay + 3.0, 8.0, 12.0]
        .iter()
        .map(|frames| frames * frame + 0.001)
        .filter(|&m| m < largest)
        .collect();
    candidates.sort_by(f64::total_cmp);
    candidates.dedup();
    for margin in candidates {
        match keeps_keyframe(tools, info, start, margin, cancel) {
            Some(true) => return margin,
            Some(false) => {}
            None => break,
        }
    }
    largest
}

/// Copies a few frames with this margin and looks for the keyframe at `start`.
/// None when the dry run itself failed.
fn keeps_keyframe(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    margin: f64,
    cancel: &CancelToken,
) -> Option<bool> {
    let (coarse, fine) = fast_seeks(start, margin);
    let frame = info.video.frame_duration();
    let mut command = process::command(&tools.ffmpeg, Priority::Normal);
    command.args(["-hide_banner", "-nostdin", "-v", "error"]);
    if coarse > 0.0 {
        command.args(["-ss", &secs(coarse)]);
    }
    command.arg("-i").arg(&info.path);
    if fine > 0.0 {
        command.args(["-ss", &secs(fine)]);
    }
    command
        .args(["-t", &secs(margin + 3.0 * frame)])
        .args(["-map", &format!("0:{}", info.video.index)])
        .args(["-c", "copy", "-f", "framecrc", "-"]);
    let output = process::run(command, cancel).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let times = framecrc_times(&text)?;
    // In the output the keyframe is at `margin` (the output seek point is zero).
    Some(times.iter().any(|&t| (t - margin).abs() < frame / 2.0))
}

/// Presentation times of the packets in ffmpeg's framecrc output.
fn framecrc_times(text: &str) -> Option<Vec<f64>> {
    let mut timebase = None;
    let mut times = Vec::new();
    for line in text.lines() {
        if let Some(tb) = line.strip_prefix("#tb 0:") {
            let (num, den) = tb.trim().split_once('/')?;
            timebase = Some(num.trim().parse::<f64>().ok()? / den.trim().parse::<f64>().ok()?);
        } else if !line.starts_with('#') && !line.trim().is_empty() {
            let pts: f64 = line.split(',').nth(2)?.trim().parse().ok()?;
            times.push(pts * timebase?);
        }
    }
    Some(times)
}

/// Where the fast mode seeks: coarsely on the input, then on the output.
fn fast_seeks(start: f64, margin: f64) -> (f64, f64) {
    let coarse = (start - margin - 1.0).max(0.0);
    (coarse, (start - coarse - margin).max(0.0))
}

/// [`build_args`] with the fast mode's copy margin (see [`copy_margin`]).
pub fn build_args_with(
    info: &MediaInfo,
    start: f64,
    margin: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
) -> Vec<OsString> {
    build(info, start, margin, end, settings, container, output, None)
}

/// One pass of a "fit to size" export.
#[derive(Debug, Clone, Copy)]
pub struct FitPass {
    pub plan: Plan,
    /// The plan's bitrate, or less when a first try came out too big.
    pub video_kbps: u32,
    /// The processor's two passes: 1 analyses and writes the statistics, 2
    /// writes the file. 0: a single pass (a video card).
    pub pass: u8,
}

/// Name of the two-pass statistics, relative to the export's own temporary folder:
/// ffmpeg runs there, so no path with a drive letter ends up inside `-x265-params`.
pub const PASS_LOG: &str = "framecut-pass";

/// Where the first pass writes its unneeded picture.
pub const NULL_OUTPUT: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

fn fit_video_args(settings: &Settings, fit: &FitPass) -> Vec<String> {
    let (codec, encoder, plan) = (settings.codec, settings.encoder, &fit.plan);
    let mut filters = format!(
        "scale={}:{}:flags=lanczos,setsar=1",
        plan.width, plan.height
    );
    if plan.fps_reduced {
        filters += &format!(",fps={}", sizefit::REDUCED_FPS);
    }
    // A video card, or AV1 on the processor (no two passes there): one pass.
    if encoder != Encoder::Cpu || codec == VideoCodec::Av1 || fit.pass == 0 {
        let mut args = vec!["-vf".to_string(), filters];
        let tuning = Tuning {
            fit: true,
            ..settings.tuning
        };
        args.extend(encoders::video_args(
            encoder,
            codec,
            fit.video_kbps,
            false,
            tuning,
        ));
        return args;
    }
    let bitrate = format!("{}k", fit.video_kbps);
    let pass = fit.pass.to_string();
    let args: Vec<String> = match codec {
        VideoCodec::H264 => [
            "-vf",
            &filters,
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-b:v",
            &bitrate,
            "-pass",
            &pass,
            "-passlogfile",
            PASS_LOG,
            "-pix_fmt",
            "yuv420p",
        ]
        .map(String::from)
        .into(),
        VideoCodec::H265 | VideoCodec::Av1 => {
            let params = format!("pass={pass}:stats={PASS_LOG}.log:log-level=error");
            [
                "-vf",
                &filters,
                "-c:v",
                "libx265",
                "-preset",
                "medium",
                "-b:v",
                &bitrate,
                "-x265-params",
                &params,
                "-pix_fmt",
                "yuv420p",
                "-tag:v",
                "hvc1",
            ]
            .map(String::from)
            .into()
        }
    };
    args
}

#[allow(clippy::too_many_arguments)]
fn build(
    info: &MediaInfo,
    start: f64,
    margin: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
    fit: Option<&FitPass>,
) -> Vec<OsString> {
    if settings.format == OutputFormat::WebM {
        let video = match fit {
            Some(fit) => formats::WebmVideo::Fit(fit),
            None => formats::WebmVideo::Quality,
        };
        return formats::webm_args(info, start, end, settings, video, output);
    }
    let precise = settings.mode != ExportMode::Fast;
    // The first pass looks at the picture only.
    let first_pass = fit.is_some_and(|f| f.pass == 1);
    let audio = if first_pass {
        AudioPlan {
            graph: Vec::new(),
            outputs: Vec::new(),
        }
    } else {
        plan_audio(info, settings)
    };
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));

    push(&[
        "-hide_banner",
        "-nostdin",
        "-n",
        "-loglevel",
        "level+warning",
    ]);
    push(&PROGRESS_ARGS);
    // Precise: seek straight to the start; ffmpeg decodes and drops what is
    // before it. Fast: `start` is a keyframe. Seeking the input right to it is
    // unreliable: for formats like Matroska with B-frames ffmpeg backs off 3/23 s
    // and lands on the previous keyframe. So the input is seeked coarsely a
    // second earlier and the output starts copying from the first keyframe at
    // `start - margin`; see [`copy_margin`]. Copied audio begins by the margin
    // earlier, still in sync; encoded audio is cut exactly.
    let (input_seek, output_seek) = if precise {
        (start, None)
    } else {
        let (coarse, fine) = fast_seeks(start, margin);
        (coarse, Some(fine))
    };
    if input_seek > 0.0 {
        push(&["-ss", &secs(input_seek)]);
    }
    push(&["-i"]);
    a.push(info.path.clone().into_os_string());
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    let output_seek = output_seek.unwrap_or(0.0);
    if output_seek > 0.0 {
        push(&["-ss", &secs(output_seek)]);
    }
    // Times below count from the input seek point.
    let (from, to) = (start - input_seek, end - input_seek);
    push(&["-t", &secs(to - output_seek)]);
    let mut graph = audio.graph.clone();
    for out in &audio.outputs {
        if let AudioOut::Encode { label, .. } = out {
            // Encoded audio starts exactly with the picture, and fades in and out
            // over 5 ms: a waveform cut mid-swing clicks, and AAC overshoots on it.
            graph.push(format!(
                "[{label}]atrim=start={from:.6},afade=t=in:st={from:.6}:d=0.005,\
                 afade=t=out:st={:.6}:d=0.005[{label}_cut]",
                (to - 0.005).max(from)
            ));
        }
    }
    if !graph.is_empty() {
        push(&["-filter_complex", &graph.join(";")]);
    }
    push(&["-map", &format!("0:{}", info.video.index)]);
    for out in &audio.outputs {
        match out {
            AudioOut::Copy(index) => push(&["-map", &format!("0:{index}")]),
            AudioOut::Encode { label, .. } => push(&["-map", &format!("[{label}_cut]")]),
        }
    }

    if let Some(fit) = fit {
        a.extend(
            fit_video_args(settings, fit)
                .into_iter()
                .map(OsString::from),
        );
    } else if precise {
        let out = precise_out(info, settings);
        if let Some(filters) = precise_filters(&out) {
            a.extend(["-vf".into(), filters.into()]);
        }
        let args = encoders::video_args(
            settings.encoder,
            settings.codec,
            out.video_kbps,
            info.video.is_high_bit_depth(),
            Tuning {
                fit: false,
                ..settings.tuning
            },
        );
        a.extend(args.into_iter().map(OsString::from));
    } else {
        let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
        push(&["-c:v", "copy"]);
        if info.video.codec == "hevc" && container == Container::Mp4 {
            push(&["-tag:v", "hvc1"]);
        }
    }

    let audio_kbps = match fit {
        Some(f) => f.plan.audio_kbps_per_track,
        None if precise => precise_out(info, settings).audio_kbps,
        None => AUDIO_KBPS,
    };
    let audio_bitrate = format!("{audio_kbps}k");
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    if audio.outputs.is_empty() {
        push(&["-an"]);
    }
    for (k, out) in audio.outputs.iter().enumerate() {
        match out {
            AudioOut::Copy(_) => push(&[&format!("-c:a:{k}"), "copy"]),
            AudioOut::Encode { title, .. } => {
                push(&[
                    &format!("-c:a:{k}"),
                    "aac",
                    &format!("-b:a:{k}"),
                    &audio_bitrate,
                ]);
                push(&[&format!("-metadata:s:a:{k}"), &format!("title={title}")]);
                push(&[
                    &format!("-metadata:s:a:{k}"),
                    &format!("handler_name={title}"),
                ]);
            }
        }
        let disposition = if k == 0 { "default" } else { "0" };
        push(&[&format!("-disposition:a:{k}"), disposition]);
    }
    push(&["-map_metadata", "0", "-map_chapters", "-1"]);
    if !precise {
        push(&["-avoid_negative_ts", "make_zero"]);
    }
    if first_pass {
        push(&["-f", "null"]);
    } else {
        if container == Container::Mp4 {
            push(&["-movflags", "+faststart"]);
        }
        push(&["-f", container.format()]);
    }
    a.push(output.as_os_str().to_owned());
    a
}

/// `<name>_cut.mp4`, then `<name>_cut_2.mp4` and so on; never an existing file.
/// Added to the source's name for a cut: `clip_cut.mp4`.
pub const CUT_SUFFIX: &str = "_cut";

/// For a file compressed to a size: `clip_10MB.mp4`, `clip_7.5MB.mp4`.
pub fn size_suffix(limit_mb: f64) -> String {
    format!("_{}MB", format_mb(limit_mb).replace(',', "."))
}

pub fn output_path(
    dir: &Path,
    input: &Path,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    output_path_named(dir, input, CUT_SUFFIX, container, exists)
}

/// `<source name><suffix>.<ext>` in `dir`, numbered when taken.
pub fn output_path_named(
    dir: &Path,
    input: &Path,
    name_suffix: &str,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    output_path_base(
        dir,
        &format!("{}{name_suffix}", source_stem(input)),
        container,
        exists,
    )
}

/// The source's name without its extension.
fn source_stem(input: &Path) -> String {
    input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into())
}

/// `<base>.<ext>` in `dir`, then `<base>_2.<ext>` and so on: never a file that exists.
pub fn output_path_base(
    dir: &Path,
    base: &str,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    (1..)
        .map(|n| {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("_{n}")
            };
            dir.join(format!("{base}{suffix}.{}", container.extension()))
        })
        .find(|p| !exists(p))
        .expect("an unused name always exists")
}

/// A moment of the local clock, for `{date}` and `{time}` in a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Stamp {
    /// Now, by the computer's clock and time zone.
    #[cfg(windows)]
    pub fn now() -> Self {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime only writes the structure it is given.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t
        };
        Self {
            year: t.wYear,
            month: t.wMonth as u8,
            day: t.wDay as u8,
            hour: t.wHour as u8,
            minute: t.wMinute as u8,
            second: t.wSecond as u8,
        }
    }

    /// Now, in UTC: other systems have no time zone at hand here.
    #[cfg(not(windows))]
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (days, rest) = (secs / 86_400, secs % 86_400);
        // Days to a civil date (Howard Hinnant's algorithm).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
        Self {
            year,
            month,
            day,
            hour: (rest / 3600) as u8,
            minute: (rest / 60 % 60) as u8,
            second: (rest % 60) as u8,
        }
    }
}

/// What a name template may hold, in English; [`NAME_ALIASES`] are the same
/// fields as typed in Russian.
pub const NAME_FIELDS: [&str; 7] = [
    "{name}", "{n}", "{date}", "{time}", "{start}", "{end}", "{dur}",
];

/// The Russian names of the fields: {имя}, {номер}, {дата}, {время},
/// {начало}, {конец}, {длит}.
pub const NAME_ALIASES: [(&str, &str); 7] = [
    ("{\u{438}\u{43c}\u{44f}}", "{name}"),
    ("{\u{43d}\u{43e}\u{43c}\u{435}\u{440}}", "{n}"),
    ("{\u{434}\u{430}\u{442}\u{430}}", "{date}"),
    ("{\u{432}\u{440}\u{435}\u{43c}\u{44f}}", "{time}"),
    ("{\u{43d}\u{430}\u{447}\u{430}\u{43b}\u{43e}}", "{start}"),
    ("{\u{43a}\u{43e}\u{43d}\u{435}\u{446}}", "{end}"),
    ("{\u{434}\u{43b}\u{438}\u{442}}", "{dur}"),
];

/// The fields as a list for a hint: in Russian {имя}, {номер}…, else
/// {name}, {n}…; `other` the other way round.
pub fn field_list(other: bool) -> String {
    let russian = (crate::i18n::current() == crate::i18n::Lang::Ru) != other;
    NAME_ALIASES
        .iter()
        .map(|(ru, en)| if russian { *ru } else { *en })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether names made by `template` change with the cut.
pub fn names_the_cut(template: &str) -> bool {
    let cut = ["{start}", "{end}", "{dur}"];
    NAME_ALIASES
        .iter()
        .filter(|(_, en)| cut.contains(en))
        .any(|(ru, en)| template.contains(ru) || template.contains(en))
}

/// A full path of a finished file stays within this many characters: older
/// programs and Explorer's copy do not take longer ones.
pub const MAX_PATH_CHARS: usize = 240;

/// Room kept in a name for the number a taken name gets (`_2`, `_10`…).
const NUMBER_ROOM: usize = 4;

/// Names Windows keeps for devices: a file cannot be called so, with any
/// extension.
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A name made fit for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanName {
    pub name: String,
    /// Characters Windows does not allow were replaced with `_`, or the name
    /// was one Windows keeps for a device.
    pub changed: bool,
}

/// Whether Windows does not allow `c` in a file name.
pub fn bad_in_name(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// The device Windows would take `name` for: what comes before the first
/// dot counts («con.part 2»).
pub fn device_name(name: &str) -> Option<String> {
    let head = name.split('.').next().unwrap_or_default().trim_end();
    RESERVED_NAMES
        .contains(&head.to_uppercase().as_str())
        .then(|| head.to_string())
}

/// `raw` as a file name without its extension: characters Windows does not
/// allow (`\ / : * ? " < > |` and control characters) become `_`, a typed
/// video extension is dropped (the format gives it), spaces and dots at the
/// end go (Windows drops them), and a device name (CON, PRN, AUX, NUL,
/// COM1…, LPT1…) gets a `_`. `None`: nothing is left.
pub fn clean_name(raw: &str) -> Option<CleanName> {
    let mut changed = false;
    let replaced: String = raw
        .chars()
        .map(|c| {
            if bad_in_name(c) {
                changed = true;
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = replaced.trim().to_string();
    // «clip.mp4» typed: the extension comes from the format.
    let lower = name.to_lowercase();
    if let Some(ext) = crate::browse::VIDEO_EXTENSIONS
        .iter()
        .chain(&["gif"])
        .find(|e| lower.ends_with(&format!(".{e}")))
    {
        name.truncate(name.len() - ext.len() - 1);
    }
    // Windows drops dots and spaces at the end of a name.
    let name = name.trim_end_matches(['.', ' ']).trim().to_string();
    if name.is_empty() {
        return None;
    }
    if device_name(&name).is_some() {
        let (head, tail) = name.split_at(name.find('.').unwrap_or(name.len()));
        return Some(CleanName {
            name: format!("{head}_{tail}"),
            changed: true,
        });
    }
    Some(CleanName { name, changed })
}

/// `name` shortened so that `dir\name_NN.ext` stays within
/// [`MAX_PATH_CHARS`]; at least one character is kept.
pub fn fit_length(name: &str, dir: &Path, container: Container) -> String {
    let dir_chars = dir.as_os_str().to_string_lossy().chars().count();
    let room = MAX_PATH_CHARS
        .saturating_sub(dir_chars + 1 + 1 + container.extension().len() + NUMBER_ROOM)
        .max(1);
    if name.chars().count() <= room {
        return name.to_string();
    }
    let short: String = name.chars().take(room).collect();
    let short = short.trim_end_matches(['.', ' ']).to_string();
    if short.is_empty() {
        name.chars().take(1).collect()
    } else {
        short
    }
}

/// Whether `template` numbers the fragments itself ({n} or {номер}).
pub fn has_number_field(template: &str) -> bool {
    template.contains("{n}") || template.contains(NAME_ALIASES[1].0)
}

/// The template with every field filled in, not yet made fit for a file.
fn fill(
    template: &str,
    source: &Path,
    (start, end): (f64, f64),
    number: usize,
    now: &Stamp,
) -> String {
    let clock = |t: f64| crate::timefmt::tick_label(t.max(0.0), 1.0).replace([':', '.'], "-");
    let mut text = template.to_string();
    for (alias, field) in NAME_ALIASES {
        text = text.replace(alias, field);
    }
    text.replace("{name}", &source_stem(source))
        .replace("{n}", &number.to_string())
        .replace(
            "{date}",
            &format!("{:04}-{:02}-{:02}", now.year, now.month, now.day),
        )
        .replace(
            "{time}",
            &format!("{:02}-{:02}-{:02}", now.hour, now.minute, now.second),
        )
        .replace("{start}", &clock(start))
        .replace("{end}", &clock(end))
        .replace("{dur}", &clock(end - start))
}

/// The name of a cut, without its extension, from `template`: `{name}` the
/// source's name without its extension, `{date}` 2026-12-15, `{time}`
/// 14-03-27, `{start}` and `{end}` the cut's ends and `{dur}` its length as
/// 01-02 (minutes and seconds; with hours 1-02-03), `{n}` 1; the Russian
/// names of [`NAME_ALIASES`] the same. Anything else stays as written; see
/// [`clean_name`] for what a file name may not hold. A name of nothing is
/// the default `<name>_cut`.
pub fn render_name(template: &str, source: &Path, start: f64, end: f64, now: &Stamp) -> String {
    render_fragment(template, source, (start, end), (1, 1), now).name
}

/// [`render_name`] for fragment `number` of `count`. With more than one and
/// no `{n}` in the template, `_1`, `_2`… is added, so that they differ.
pub fn render_fragment(
    template: &str,
    source: &Path,
    range: (f64, f64),
    (number, count): (usize, usize),
    now: &Stamp,
) -> CleanName {
    let filled = fill(template, source, range, number, now);
    let mut clean = clean_name(&filled).unwrap_or_else(|| CleanName {
        name: format!("{}{CUT_SUFFIX}", source_stem(source)),
        changed: false,
    });
    if count > 1 && !has_number_field(template) {
        clean.name = format!("{}_{number}", clean.name);
    }
    clean
}

/// Unfinished files start with this, next to where the result goes: a crash
/// leaves only them, never half a video under the final name.
pub const TEMP_PREFIX: &str = ".framecut-";
const TEMP_EXT: &str = ".tmp";

/// `.framecut-<pid>-<n>.tmp` next to `final_path`. The process id tells
/// [`remove_leftovers`] whether its writer is still running.
pub(crate) fn temp_path(final_path: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    final_path.with_file_name(format!(
        "{TEMP_PREFIX}{}-{n}{nanos:09}{TEMP_EXT}",
        std::process::id()
    ))
}

/// The process that writes an unfinished file: `.framecut-<pid>-<n>.tmp`,
/// and before 0.5 `<name>.framecut-<pid>-<n>.part`.
fn temp_writer(name: &str) -> Option<u32> {
    let rest = match name.strip_prefix(TEMP_PREFIX) {
        Some(rest) => rest.strip_suffix(TEMP_EXT)?,
        None => name.strip_suffix(".part")?.rsplit_once(TEMP_PREFIX)?.1,
    };
    let (pid, n) = rest.split_once('-')?;
    n.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    pid.parse().ok()
}

/// Deletes in `dirs` the unfinished files of exports whose program is no
/// longer running (it crashed, or the power went). Returns how many.
pub fn remove_leftovers(dirs: &[PathBuf]) -> usize {
    let mut removed = 0;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = temp_writer(&name) else {
                continue;
            };
            if !process::is_running(pid)
                && entry.path().is_file()
                && std::fs::remove_file(entry.path()).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

/// "E:", or "\\server\share": the disk a folder is on, as people name it.
pub fn drive_name(dir: &Path) -> String {
    use std::path::{Component, Prefix};
    match dir.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                format!("{}:", char::from(d).to_ascii_uppercase())
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                format!(
                    r"\\{}\{}",
                    server.to_string_lossy(),
                    share.to_string_lossy()
                )
            }
            _ => p.as_os_str().to_string_lossy().into_owned(),
        },
        _ => dir
            .ancestors()
            .last()
            .map(|r| r.display().to_string())
            .unwrap_or_default(),
    }
}

/// Room asked for on top of the expected size.
const SPACE_MARGIN: f64 = 0.10;

/// Bytes a file of about `expected` bytes needs free, with the margin.
pub fn space_needed(expected: u64) -> u64 {
    (expected as f64 * (1.0 + SPACE_MARGIN)).ceil() as u64
}

/// «На диске E: не хватает места: нужно около 1,2 ГБ, свободно 0,8 ГБ»,
/// when `free` is less than `need`. Both in the same unit, so they compare.
pub fn space_shortage(drive: &str, need: u64, free: u64) -> Option<String> {
    if free >= need {
        return None;
    }
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let text = |bytes: u64| {
        if need as f64 >= GB {
            crate::tr!(
                "unit.gb",
                value = crate::i18n::decimal(bytes as f64 / GB, 1)
            )
        } else {
            crate::i18n::size(bytes)
        }
    };
    Some(crate::tr!(
        "export.no_space",
        drive = drive,
        need = text(need),
        free = text(free)
    ))
}

/// About how big the result will be; `None` when it cannot be told.
fn expected_size(job: &Job) -> Option<u64> {
    if job.settings.mode == ExportMode::FitSize {
        return Some((job.settings.size_limit_mb * 1024.0 * 1024.0) as u64);
    }
    match job.settings.format {
        OutputFormat::Gif => {
            return Some(estimate_gif(
                &job.info,
                job.settings.gif,
                job.start,
                job.end,
            ));
        }
        OutputFormat::WebM => return estimate_webm(&job.info, &job.settings, job.start, job.end),
        OutputFormat::Mp4 => {}
    }
    let input = crate::estimate::Input {
        info: &job.info,
        settings: &job.settings,
        start: job.start,
        end: job.end,
        sizes: None,
        keyframe: None,
    };
    crate::estimate::estimate(&input).map(|e| e.bytes)
}

/// Every disk the file goes to has room for it (each folder on it, a copy).
fn check_space(job: &Job, dest: &Dest) -> Result<(), Failure> {
    let Some(expected) = expected_size(job) else {
        return Ok(());
    };
    let mut drives: Vec<(String, &Path, u64)> = Vec::new();
    for dir in std::iter::once(&dest.main).chain(&dest.others) {
        let drive = drive_name(dir);
        match drives.iter_mut().find(|d| d.0 == drive) {
            Some(d) => d.2 += space_needed(expected),
            None => drives.push((drive, dir, space_needed(expected))),
        }
    }
    for (drive, dir, need) in drives {
        if let Some(message) =
            process::free_space(dir).and_then(|free| space_shortage(&drive, need, free))
        {
            return Err(Failure::new(message, None));
        }
    }
    Ok(())
}

/// A finished file shorter or longer than asked for by more than 0.3 s (or a
/// frame, when frames are longer): something went wrong, though the file
/// plays. The file is kept; this says so.
pub fn check_duration(tools: &FfTools, path: &Path, expected: f64, frame: f64) -> Option<String> {
    let made = probe::probe(tools, path, &CancelToken::new())
        .ok()?
        .duration;
    let off = made - expected;
    (off.abs() > DURATION_SLACK.max(frame)).then(|| {
        crate::tr!(
            "export.duration_off",
            made = crate::i18n::seconds(made),
            expected = crate::i18n::seconds(expected),
        )
    })
}

/// See [`check_duration`].
const DURATION_SLACK: f64 = 0.3;

/// Turns ffmpeg's log into something a person can act on.
pub fn explain(log: &str) -> String {
    let lower = log.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    let reason = if has(&["no space left", "not enough space", "disk full"]) {
        crate::i18n::t("export.disk_full")
    } else if has(&["permission denied", "access is denied"]) {
        crate::i18n::t("export.no_access")
    } else if has(&[
        "error while opening encoder",
        "could not open encoder",
        "openencodesessionex",
        "no capable devices",
        "nvenc",
        "error initializing output stream",
    ]) {
        crate::i18n::t("export.encoder_failed")
    } else if has(&[
        "not currently supported in container",
        "could not write header",
    ]) {
        crate::i18n::t("export.bad_container")
    } else if has(&["moov atom not found"]) {
        crate::i18n::t("probe.unfinished_mp4")
    } else if has(&[
        "decoder (codec",
        "unknown decoder",
        "no decoder",
        "codec not currently supported",
        "unsupported codec",
    ]) {
        crate::i18n::t("export.unknown_codec")
    } else if has(&["invalid data found", "error while decoding"]) {
        crate::i18n::t("export.bad_source")
    } else if has(&["no such file or directory"]) {
        crate::i18n::t("export.source_gone")
    } else {
        crate::i18n::t("export.ffmpeg_failed")
    };
    let detail = log
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("[error]") || l.starts_with("[fatal]"))
        .or_else(|| log.lines().rev().map(str::trim).find(|l| !l.is_empty()));
    match detail {
        Some(detail) => format!("{reason}\n{detail}"),
        None => reason.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub info: MediaInfo,
    pub start: f64,
    pub end: f64,
    pub settings: Settings,
    pub dir: PathBuf,
    pub log_dir: PathBuf,
    /// Where a two-pass export keeps its statistics, in a folder of its own that
    /// is always removed afterwards. Usually the system's temporary folder.
    pub work_dir: PathBuf,
    /// Added to the source's name: [`CUT_SUFFIX`] or [`size_suffix`].
    pub suffix: String,
    /// The whole name before the extension, from the name template (see
    /// [`render_name`]); `None`: the source's name and `suffix`.
    pub name: Option<String>,
    /// More folders to put a copy of the finished file in. The file is made
    /// once, in `dir`, and copied; a folder that fails does not stop the others.
    pub copy_to: Vec<PathBuf>,
    /// Files the new ones may take the place of, whole paths: only those the
    /// user chose to replace. Any other file stays, and the new one gets
    /// `_2`; so does the source, whatever is said here.
    pub replace: Vec<PathBuf>,
}

impl Job {
    /// The finished file's name without its extension and number.
    pub fn base_name(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("{}{}", source_stem(&self.info.path), self.suffix))
    }
}

/// A copy of the finished file in one more folder, or why there is none.
#[derive(Debug, Clone, PartialEq)]
pub struct Copied {
    pub dir: PathBuf,
    pub result: Result<PathBuf, String>,
}

/// Which ffmpeg run the progress belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// The only one.
    Only,
    /// "Fit to size": analysing the picture.
    First,
    /// "Fit to size": writing the file.
    Second,
    /// "Fit to size": writing it again with a lower bitrate, the n-th time.
    Retry(u8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stage {
    /// Finding the real start point.
    Preparing,
    /// `fraction` covers the whole export, every pass included.
    Encoding {
        fraction: f64,
        remaining: Option<f64>,
        pass: Pass,
    },
    /// ffmpeg is moving the index to the front of the MP4.
    Finishing,
    /// The file is made; copies go to the other folders. `fraction` covers
    /// the whole export, like [`Stage::Encoding`]'s.
    Copying {
        fraction: f64,
        done: usize,
        total: usize,
    },
}

/// The bar's share of encoding when copies follow; the copies share the rest.
pub const ENCODE_SHARE_WITH_COPIES: f64 = 0.85;

#[derive(Debug, Clone)]
pub struct Done {
    pub path: PathBuf,
    /// Where the output really starts in the source.
    pub start: f64,
    pub encoder: Option<Encoder>,
    /// The hardware encoder failed and the CPU was used instead.
    pub fell_back: bool,
    /// The video card encoder that failed, when [`Self::fell_back`].
    pub failed_encoder: Option<Encoder>,
    pub log: PathBuf,
    /// How a "fit to size" export came out.
    pub fit: Option<FitReport>,
    /// The other folders, in the order asked for: copies, or why they failed.
    pub copies: Vec<Copied>,
    /// The file is as long as asked for (see `check_duration`).
    pub length_ok: bool,
    /// What to tell of it: it is not that long, or it got a number because
    /// the file it should have replaced could not be.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitReport {
    pub plan: Plan,
    /// Bytes of the finished file.
    pub size: u64,
    /// The bitrate of the final pass.
    pub video_kbps: u32,
    /// Times the file came out over the limit and was written again.
    pub reencodes: u8,
}

/// A "fit to size" result still over the limit after the retries. It waits
/// next to the export folder's files under a temporary name for the user to
/// keep or delete it.
#[derive(Debug, Clone, PartialEq)]
pub struct Oversized {
    pub tmp: PathBuf,
    pub size: u64,
    pub limit_bytes: u64,
    pub dir: PathBuf,
    /// The name it gets, without its extension.
    pub base: String,
    /// Folders the file goes to once kept, and those that failed before.
    pub copy_to: Vec<PathBuf>,
    pub failed: Vec<Copied>,
    /// Every folder asked for, in order: the copies are reported in it.
    pub order: Vec<PathBuf>,
    /// MP4, WebM or GIF: the name it gets ends so.
    pub container: Container,
    /// Files that may be replaced (see [`Job::replace`]).
    pub replace: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub message: String,
    pub log: Option<PathBuf>,
    pub cancelled: bool,
    /// The unfinished file, when it could not be deleted.
    pub leftover: Option<PathBuf>,
    /// A finished file over the size limit, for the user to decide on.
    pub oversized: Option<Box<Oversized>>,
}

impl Failure {
    fn cancelled() -> Self {
        Self {
            message: crate::i18n::t("export.cancelled").into(),
            log: None,
            cancelled: true,
            leftover: None,
            oversized: None,
        }
    }

    fn new(message: String, log: Option<PathBuf>) -> Self {
        Self {
            message,
            log,
            cancelled: false,
            leftover: None,
            oversized: None,
        }
    }

    /// Deletes the unfinished file, or records that it is still there.
    fn discarding(mut self, tmp: &Path) -> Self {
        if !process::remove_file_patiently(tmp) {
            self.leftover = Some(tmp.to_path_buf());
        }
        self
    }
}

/// How long to wait for another program to let go of the finished file.
pub(crate) const RELEASE_PATIENCE: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 1 } else { 15 });

fn display_command(program: &Path, args: &[OsString]) -> String {
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(|a| {
            let a = a.to_string_lossy();
            if a.contains([' ', ';', '[']) {
                format!("\"{a}\"")
            } else {
                a.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Copies ffmpeg's stderr into the log file, keeping the text for the error message.
fn log_writer(
    mut pipe: impl Read + Send + 'static,
    mut file: std::fs::File,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let _ = file.write_all(&chunk[..n]);
            if all.len() < 4 * 1024 * 1024 {
                all.extend_from_slice(&chunk[..n]);
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    })
}

pub(crate) struct Attempt {
    pub(crate) ok: bool,
    pub(crate) log_text: String,
}

/// Where one ffmpeg run sits in the whole export's progress bar.
#[derive(Clone, Copy)]
pub(crate) struct Span {
    /// Share of the bar before this run, and this run's share.
    offset: f64,
    share: f64,
    pass: Pass,
    /// When the export started; the remaining time counts from there.
    started: Instant,
}

impl Span {
    pub(crate) fn whole(started: Instant) -> Self {
        Self {
            offset: 0.0,
            share: 1.0,
            pass: Pass::Only,
            started,
        }
    }

    /// This run writes the file (a first pass only learns the picture): its
    /// end is the index moved to the front.
    fn last(&self) -> bool {
        self.pass != Pass::First
    }
}

/// Exports run below normal priority (Settings, on by default).
static LOW_PRIORITY: AtomicBool = AtomicBool::new(true);
/// Processor threads an export may use; 0: ffmpeg's own choice.
static THREADS: AtomicUsize = AtomicUsize::new(0);

/// How hard exports from now on may load the computer: below normal
/// priority, so a game in front keeps its frames, and how many threads. The
/// program's own window keeps its priority.
pub fn set_load(low_priority: bool, threads: crate::config::ExportThreads) {
    static CORES: OnceLock<usize> = OnceLock::new();
    let cores = *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    LOW_PRIORITY.store(low_priority, Ordering::Relaxed);
    THREADS.store(threads.count(cores).unwrap_or(0), Ordering::Relaxed);
}

/// `args` limited to `n` threads: for the decoding of each input, for the
/// encoders (before the output, the last argument) and for x265, which keeps
/// pools of its own.
fn limit_threads(args: &[OsString], n: usize) -> Vec<OsString> {
    let count = OsString::from(n.to_string());
    let mut out = Vec::with_capacity(args.len() + 8);
    let mut x265 = false;
    for (k, arg) in args.iter().enumerate() {
        if arg == "-i" || k + 1 == args.len() {
            out.extend([OsString::from("-threads"), count.clone()]);
        }
        if x265 {
            let mut params = arg.clone();
            params.push(format!(":pools={n}"));
            out.push(params);
            x265 = false;
            continue;
        }
        x265 = arg == "-x265-params";
        out.push(arg.clone());
    }
    out
}

/// Runs ffmpeg, reporting progress. The log is appended to, so the passes of
/// one export share a file. `cwd` is the folder ffmpeg runs in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_ffmpeg(
    tools: &FfTools,
    args: &[OsString],
    duration: f64,
    log_path: &Path,
    cwd: Option<&Path>,
    span: Span,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
) -> std::io::Result<Attempt> {
    let threads = THREADS.load(Ordering::Relaxed);
    let limited;
    let args = if threads > 0 {
        limited = limit_threads(args, threads);
        &limited[..]
    } else {
        args
    };
    let shown = display_command(&tools.ffmpeg, args);
    crate::applog::info(format_args!("ffmpeg: {shown}"));
    let mut log = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        Ok(log) => log,
        Err(e) => {
            crate::applog::error(format_args!("export log {}: {e}", log_path.display()));
            return Err(e);
        }
    };
    writeln!(log, "{shown}\n")?;
    // The output, written under a temporary name: a crash deletes it.
    if let Some(out) = args.last().map(Path::new)
        && out
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(TEMP_PREFIX))
    {
        process::track_unfinished(out);
    }

    let priority = if LOW_PRIORITY.load(Ordering::Relaxed) {
        Priority::Background
    } else {
        Priority::Normal
    };
    let mut command = process::command(&tools.ffmpeg, priority);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut proc = match Proc::spawn(command, cancel) {
        Ok(proc) => proc,
        Err(e) => {
            crate::applog::error(format_args!("ffmpeg did not start: {e}"));
            return Err(e);
        }
    };
    let stderr = proc.stderr.take().map(|pipe| log_writer(pipe, log));
    if let Some(stdout) = proc.stdout.take() {
        let mut furthest = 0.0;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(us) = line.strip_prefix("out_time_us=") {
                let Some(own) = reached(us, duration, &mut furthest) else {
                    continue;
                };
                let fraction = span.offset + own * span.share;
                let elapsed = span.started.elapsed().as_secs_f64();
                let remaining = (fraction > 0.02).then_some(elapsed * (1.0 - fraction) / fraction);
                if own >= 0.999 && span.last() {
                    on_progress(Stage::Finishing);
                } else {
                    on_progress(Stage::Encoding {
                        fraction,
                        remaining,
                        pass: span.pass,
                    });
                }
            } else if line == "progress=end" && span.last() {
                on_progress(Stage::Finishing);
            }
        }
    }
    let status = proc.wait()?;
    let log_text = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
    let code = status.code().map_or("-".into(), |c| c.to_string());
    if status.success() {
        crate::applog::info(format_args!("ffmpeg: exit code {code}"));
    } else if cancel.is_cancelled() {
        crate::applog::info(format_args!("ffmpeg: cancelled, exit code {code}"));
    } else {
        let tail = crate::applog::tail(&log_text, crate::report::STDERR_LINES);
        crate::applog::warn(format_args!("ffmpeg: exit code {code}\n{tail}"));
        crate::report::record_failure(&shown, &log_text);
    }
    Ok(Attempt {
        ok: status.success(),
        log_text,
    })
}

/// The share of `duration` a run has reached, from ffmpeg's `out_time_us`;
/// `None` before anything is written ("N/A"). It names now the picture's
/// time, now the sound's, so it may be a little less than before: the
/// furthest so far counts.
fn reached(us: &str, duration: f64, furthest: &mut f64) -> Option<f64> {
    let us: f64 = us.trim().parse().ok()?;
    *furthest = (us / 1e6 / duration).clamp(0.0, 1.0).max(*furthest);
    Some(*furthest)
}

/// What a finished file may do to those already there.
#[derive(Clone, Copy)]
struct Place<'a> {
    /// See [`Job::replace`].
    replace: &'a [PathBuf],
    /// Never replaced.
    source: &'a Path,
    /// Until the file has its name, the export can be stopped.
    cancel: &'a CancelToken,
}

/// Moves the finished temporary file to its final name in `dir`. Someone may
/// have created a file with the same name meanwhile, and another program may be
/// looking into the new file for a moment. A file that is replaced is there
/// until the new one takes its place, in one step.
fn finish_file(
    tmp: &Path,
    dir: &Path,
    base: &str,
    container: Container,
    place: Place,
) -> Result<PathBuf, String> {
    let patiently = |op: &dyn Fn() -> std::io::Result<()>| {
        process::retry_while_busy(RELEASE_PATIENCE, || {
            if place.cancel.is_cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            op()
        })
    };
    let failed = |e: std::io::Error| {
        if process::is_busy(&e) {
            crate::i18n::t("export.file_busy").to_string()
        } else {
            crate::tr!("export.save_failed", error = e)
        }
    };
    let plain = dir.join(format!("{base}.{}", container.extension()));
    if place.replace.contains(&plain)
        && plain.is_file()
        && !crate::trash::same_file(&plain, place.source)
    {
        return match patiently(&|| std::fs::rename(tmp, &plain)) {
            Ok(()) => Ok(plain),
            Err(e) => Err(failed(e)),
        };
    }
    let mut target = output_path_base(dir, base, container, Path::exists);
    loop {
        match patiently(&|| process::rename_no_replace(tmp, &target)) {
            Ok(()) => return Ok(target),
            Err(e) if place.cancel.is_cancelled() => return Err(failed(e)),
            Err(_) if target.exists() => {
                target = output_path_base(dir, base, container, Path::exists);
            }
            Err(e) => return Err(failed(e)),
        }
    }
}

/// [`finish_file`] for the file all the work went into: when the one it
/// should replace cannot be (a player has it open), it gets a number instead
/// of being lost. The second value says so.
fn finish_main(
    tmp: &Path,
    dir: &Path,
    base: &str,
    container: Container,
    place: Place,
) -> Result<(PathBuf, Option<String>), String> {
    match finish_file(tmp, dir, base, container, place) {
        Err(why) if !place.replace.is_empty() && !place.cancel.is_cancelled() => {
            crate::applog::warn(format_args!("the old file could not be replaced: {why}"));
            let numbered = Place {
                replace: &[],
                ..place
            };
            let path = finish_file(tmp, dir, base, container, numbered)?;
            let old = format!("{base}.{}", container.extension());
            Ok((path, Some(crate::tr!("export.not_replaced", file = old))))
        }
        done => Ok((done?, None)),
    }
}

/// A file with its final name.
#[derive(Debug)]
pub struct Delivered {
    pub path: PathBuf,
    pub copies: Vec<Copied>,
    /// It should have replaced a file and could not.
    pub warning: Option<String>,
}

/// Keeps a result that is over the limit: gives it its final name and copies
/// it to the other folders. `source`: the file it was made from, by the name
/// it has now.
pub fn keep_oversized(o: &Oversized, source: &Path) -> Result<Delivered, String> {
    let never = CancelToken::new();
    let place = Place {
        replace: &o.replace,
        source,
        cancel: &never,
    };
    let (path, warning) = finish_main(&o.tmp, &o.dir, &o.base, o.container, place)?;
    let mut copies = o.failed.clone();
    copies.extend(copy_out(
        &path,
        &o.copy_to,
        &o.base,
        o.container,
        place,
        &mut |_| {},
        0.0,
    ));
    Ok(Delivered {
        path,
        copies: sorted(copies, &o.order),
        warning,
    })
}

/// Whether a file can be created in `dir`: a test file is made and removed.
pub fn check_writable(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(crate::i18n::t("export.no_folder").into());
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let probe = dir.join(format!(
        ".framecut-write-test-{}-{nanos}",
        std::process::id()
    ));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(io_reason(&e)),
    }
}

/// What a failed write or copy means, in words.
fn io_reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => crate::i18n::t("export.disk_full").into(),
        std::io::ErrorKind::PermissionDenied => crate::i18n::t("export.no_folder_access").into(),
        std::io::ErrorKind::NotFound => crate::i18n::t("export.no_folder").into(),
        _ => crate::tr!("export.write_failed", error = e),
    }
}

/// The folder the file is made in, the other writable folders, and those
/// that cannot be written to. The first folder asked for is used if it can
/// be; otherwise the next one that can.
fn targets(job: &Job) -> Result<(PathBuf, Vec<PathBuf>, Vec<Copied>), Failure> {
    let mut good = Vec::new();
    let mut failed = Vec::new();
    for dir in std::iter::once(&job.dir).chain(&job.copy_to) {
        if good.iter().any(|g: &PathBuf| g == dir) {
            continue;
        }
        match check_writable(dir) {
            Ok(()) => good.push(dir.clone()),
            Err(reason) => failed.push(Copied {
                dir: dir.clone(),
                result: Err(reason),
            }),
        }
    }
    if good.is_empty() {
        let message = match failed.as_slice() {
            [one] => crate::tr!(
                "export.save_into_failed",
                folder = one.dir.display(),
                error = one.result.clone().unwrap_err()
            ),
            _ => crate::i18n::t("export.no_folder_writable").into(),
        };
        return Err(Failure::new(message, None));
    }
    let main = good.remove(0);
    Ok((main, good, failed))
}

/// Copies the finished file into each folder, under a temporary name first
/// and its final (numbered, if taken and not to be replaced) name once
/// complete. The file is made: this is not stopped halfway.
fn copy_out(
    file: &Path,
    dirs: &[PathBuf],
    base: &str,
    container: Container,
    place: Place,
    on_progress: &mut dyn FnMut(Stage),
    start: f64,
) -> Vec<Copied> {
    let never = CancelToken::new();
    let place = Place {
        cancel: &never,
        ..place
    };
    let total = dirs.len();
    dirs.iter()
        .enumerate()
        .map(|(k, dir)| {
            on_progress(Stage::Copying {
                fraction: start + (1.0 - start) * k as f64 / total as f64,
                done: k,
                total,
            });
            let guess = output_path_base(dir, base, container, Path::exists);
            let tmp = temp_path(&guess);
            let result = match std::fs::copy(file, &tmp) {
                Ok(_) => finish_file(&tmp, dir, base, container, place),
                Err(e) => Err(io_reason(&e)),
            };
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            Copied {
                dir: dir.clone(),
                result,
            }
        })
        .collect()
}

/// The copies in the order the folders were asked for.
fn sorted(mut copies: Vec<Copied>, order: &[PathBuf]) -> Vec<Copied> {
    copies.sort_by_key(|c| order.iter().position(|d| *d == c.dir).unwrap_or(usize::MAX));
    copies
}

/// Gives the made file its final name, then copies it to the other folders.
#[allow(clippy::too_many_arguments)]
fn deliver(
    tmp: &Path,
    job: &Job,
    main: &Path,
    others: &[PathBuf],
    failed: Vec<Copied>,
    container: Container,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
) -> Result<Delivered, String> {
    on_progress(if others.is_empty() {
        Stage::Finishing
    } else {
        Stage::Copying {
            fraction: ENCODE_SHARE_WITH_COPIES,
            done: 0,
            total: others.len(),
        }
    });
    let base = job.base_name();
    let place = Place {
        replace: &job.replace,
        source: &job.info.path,
        cancel,
    };
    let (path, warning) = finish_main(tmp, main, &base, container, place)?;
    let mut copies = failed;
    copies.extend(copy_out(
        &path,
        others,
        &base,
        container,
        place,
        on_progress,
        ENCODE_SHARE_WITH_COPIES,
    ));
    Ok(Delivered {
        path,
        copies: sorted(copies, &order(job)),
        warning,
    })
}

/// Why a finished file did not get its name: stopped at the last moment, or
/// `message`. The file goes.
fn undelivered(message: String, log: Option<PathBuf>, cancel: &CancelToken, tmp: &Path) -> Failure {
    if cancel.is_cancelled() {
        Failure::cancelled().discarding(tmp)
    } else {
        Failure::new(message, log).discarding(tmp)
    }
}

fn order(job: &Job) -> Vec<PathBuf> {
    std::iter::once(job.dir.clone())
        .chain(job.copy_to.iter().cloned())
        .collect()
}

/// Squeezes encoding's progress into its share of the bar when copies follow.
fn scaled(on_progress: &mut dyn FnMut(Stage), copies: usize) -> impl FnMut(Stage) + '_ {
    move |stage| {
        if copies == 0 {
            return on_progress(stage);
        }
        let share = ENCODE_SHARE_WITH_COPIES;
        on_progress(match stage {
            Stage::Encoding {
                fraction,
                remaining,
                pass,
            } => Stage::Encoding {
                fraction: fraction * share,
                remaining: remaining.map(|r| r / share),
                pass,
            },
            Stage::Finishing => Stage::Copying {
                fraction: share,
                done: 0,
                total: copies,
            },
            other => other,
        })
    }
}

/// Deletes a result that is over the limit. False when it could not be deleted.
pub fn discard_oversized(o: &Oversized) -> bool {
    process::remove_file_patiently(&o.tmp)
}

/// Where an export's file goes: see [`targets`].
struct Dest {
    main: PathBuf,
    others: Vec<PathBuf>,
    failed: Vec<Copied>,
}

/// A folder of its own for one export's two-pass statistics, removed when
/// dropped: after success, failure and cancelling alike.
struct WorkDir(PathBuf);

/// Longest work folder an encoder is given. x264 and x265 open their
/// statistics with the old file calls, which stop at 260 characters with
/// the file's own name; ffmpeg itself and Rust have no such limit.
const WORK_DIR_MAX: usize = 200;

impl WorkDir {
    fn create(parent: &Path) -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("framecut-2pass-{}-{nanos}", std::process::id());
        let mut dir = parent.join(&name);
        if !fits_old_paths(&dir) {
            let fallback = std::env::temp_dir().join(&name);
            crate::applog::warn(format_args!(
                "work folder too long ({} characters), using {}",
                path_len(&dir),
                fallback.display()
            ));
            dir = fallback;
        }
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

/// Characters of a path, as Windows counts them.
fn path_len(path: &Path) -> usize {
    path.as_os_str().to_string_lossy().encode_utf16().count()
}

fn fits_old_paths(dir: &Path) -> bool {
    path_len(dir) <= WORK_DIR_MAX
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = process::retry_while_busy(std::time::Duration::from_secs(5), || {
            match std::fs::remove_dir_all(&self.0) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        });
    }
}

/// Why a selection cannot be exported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeProblem {
    /// Not numbers at all, or a file of no length.
    Invalid,
    /// Both brackets at one place, or the end before the start.
    Empty,
    /// The selection begins at the very end or runs past it.
    PastEnd,
}

/// A selection may end this far past the file's stated end: the streams of a
/// file seldom end exactly together.
const PAST_END_SLACK: f64 = 0.5;

/// Whether `start..end` of a file `duration` long, with frames `frame` long,
/// can be exported. The editor greys «Экспорт» out with the reason; an
/// export checks again.
pub fn check_range(start: f64, end: f64, duration: f64, frame: f64) -> Result<(), RangeProblem> {
    if !(start.is_finite() && end.is_finite() && duration.is_finite())
        || duration <= 0.0
        || start < -PAST_END_SLACK
    {
        return Err(RangeProblem::Invalid);
    }
    let frame = if frame.is_finite() && frame > 0.0 {
        frame
    } else {
        1.0 / 30.0
    };
    if end - start < frame / 2.0 {
        return Err(RangeProblem::Empty);
    }
    if start >= duration - frame / 2.0 || end > duration + PAST_END_SLACK.max(frame) {
        return Err(RangeProblem::PastEnd);
    }
    Ok(())
}

/// [`RangeProblem`] in words, with what to do about it.
pub fn explain_range(problem: RangeProblem, duration: f64) -> String {
    match problem {
        RangeProblem::Invalid => crate::i18n::t("range.invalid").into(),
        RangeProblem::Empty => crate::i18n::t("range.empty").into(),
        RangeProblem::PastEnd => crate::tr!(
            "range.past_end",
            duration = crate::timefmt::timecode(duration.max(0.0))
        ),
    }
}

/// Runs an export. The source is only read; the result is written to a temporary
/// file and renamed when complete, and the temporary file is removed on failure.
/// The journal gets what was asked for and how it ended.
pub fn run(
    tools: &FfTools,
    job: &Job,
    cancel: &CancelToken,
    on_progress: impl FnMut(Stage),
) -> Result<Done, Failure> {
    crate::applog::info(format_args!(
        "export: {} {:.3}..{:.3} s, {:?} {:?} {:?}, into {}",
        job.info.path.display(),
        job.start,
        job.end,
        job.settings.mode,
        job.settings.codec,
        job.settings.encoder,
        job.dir.display()
    ));
    let result = run_checked(tools, job, cancel, on_progress);
    match &result {
        Ok(done) => crate::applog::info(format_args!("export done: {}", done.path.display())),
        Err(f) if f.cancelled => crate::applog::info("export cancelled"),
        Err(f) => {
            let leftover = f
                .leftover
                .as_ref()
                .map(|p| format!(" (left: {})", p.display()))
                .unwrap_or_default();
            crate::applog::error(format_args!("export failed: {}{leftover}", f.message));
        }
    }
    result
}

fn run_checked(
    tools: &FfTools,
    job: &Job,
    cancel: &CancelToken,
    mut on_progress: impl FnMut(Stage),
) -> Result<Done, Failure> {
    let fail = Failure::new;
    // WebM and GIF: the processor, whatever the video card setting says.
    let cpu_only;
    let job = if job.settings.format != OutputFormat::Mp4 && job.settings.encoder != Encoder::Cpu {
        cpu_only = Job {
            settings: Settings {
                encoder: Encoder::Cpu,
                ..job.settings.clone()
            },
            ..job.clone()
        };
        &cpu_only
    } else {
        job
    };
    check_range(
        job.start,
        job.end,
        job.info.duration,
        job.info.video.frame_duration(),
    )
    .map_err(|p| fail(explain_range(p, job.info.duration), None))?;
    // Deleted, renamed, or on a drive that went away since it was opened.
    match std::fs::metadata(&job.info.path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(fail(crate::i18n::t("export.source_gone").into(), None)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(fail(crate::i18n::t("export.source_gone").into(), None));
        }
        Err(e) => {
            return Err(fail(
                crate::tr!("export.source_unreadable", error = e),
                None,
            ));
        }
    }
    on_progress(Stage::Preparing);
    let (main, others, failed) = targets(job)?;
    let mut on_progress = scaled(&mut on_progress, others.len());
    let dest = Dest {
        main,
        others,
        failed,
    };
    check_space(job, &dest)?;
    let _ = std::fs::create_dir_all(&job.log_dir);
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let log_path = job.log_dir.join(format!("export-{stamp}.log"));
    let started = Instant::now();
    if job.settings.format == OutputFormat::Gif {
        return formats::run_gif(tools, job, cancel, &mut on_progress, &log_path, dest);
    }
    if job.settings.mode == ExportMode::FitSize {
        return run_fit(tools, job, cancel, &mut on_progress, &log_path, dest);
    }

    let mut settings = job.settings.clone();
    // Only an MP4 copies the picture; a WebM is always encoded, at the
    // selection's own first frame.
    let copies = settings.format == OutputFormat::Mp4 && settings.mode == ExportMode::Fast;
    let start = if copies {
        match frames::keyframe_before(tools, &job.info, job.start, cancel) {
            Ok(k) => k,
            Err(_) if cancel.is_cancelled() => return Err(Failure::cancelled()),
            Err(e) => return Err(fail(crate::tr!("export.no_keyframes", error = e), None)),
        }
    } else {
        job.start
    };
    let margin = match settings.mode {
        ExportMode::Fast if copies && start > 0.0 => {
            let previous = match frames::keyframe_before(tools, &job.info, start - 0.001, cancel) {
                Ok(k) => Some(k),
                Err(_) if cancel.is_cancelled() => return Err(Failure::cancelled()),
                Err(_) => None,
            };
            copy_margin(tools, &job.info, start, previous, cancel)
        }
        _ => 0.0,
    };
    if cancel.is_cancelled() {
        return Err(Failure::cancelled());
    }
    let end = job.end.min(job.info.duration).max(start + 0.001);

    let container = container_for(&job.info, &settings);
    let mut fell_back = false;
    let mut failed_encoder = None;

    loop {
        let final_path = output_path_base(&dest.main, &job.base_name(), container, Path::exists);
        let tmp = temp_path(&final_path);
        let args = build_args_with(&job.info, start, margin, end, &settings, container, &tmp);
        let attempt = run_ffmpeg(
            tools,
            &args,
            end - start,
            &log_path,
            None,
            Span::whole(started),
            cancel,
            &mut on_progress,
        );
        if cancel.is_cancelled() {
            return Err(Failure::cancelled().discarding(&tmp));
        }
        let attempt = match attempt {
            Ok(a) => a,
            Err(e) => {
                let failure = fail(crate::tr!("export.ffmpeg_start", error = e), Some(log_path));
                return Err(failure.discarding(&tmp));
            }
        };
        let produced = std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0);
        if !attempt.ok || !produced {
            let hardware = settings.mode == ExportMode::Precise && settings.encoder != Encoder::Cpu;
            if hardware && settings.fallback && !fell_back && process::remove_file_patiently(&tmp) {
                // A hardware encoder that passed the check can still refuse this
                // particular video (size, profile). The CPU always works.
                failed_encoder = Some(settings.encoder);
                settings.encoder = Encoder::Cpu;
                fell_back = true;
                continue;
            }
            return Err(fail(explain(&attempt.log_text), Some(log_path)).discarding(&tmp));
        }
        let made = match deliver(
            &tmp,
            job,
            &dest.main,
            &dest.others,
            dest.failed.clone(),
            container,
            cancel,
            &mut on_progress,
        ) {
            Ok(delivered) => delivered,
            Err(message) => return Err(undelivered(message, Some(log_path), cancel, &tmp)),
        };
        let frame = job.info.video.frame_duration();
        let wrong = check_duration(tools, &made.path, end - start, frame);
        return Ok(Done {
            path: made.path,
            start,
            encoder: (settings.mode == ExportMode::Precise).then_some(settings.encoder),
            fell_back,
            failed_encoder,
            log: log_path,
            fit: None,
            copies: made.copies,
            length_ok: wrong.is_none(),
            warning: wrong.or(made.warning),
        });
    }
}

/// The arguments of one fit-to-size pass with `encoder`.
fn build_fit(
    info: &MediaInfo,
    start: f64,
    end: f64,
    settings: &Settings,
    encoder: Encoder,
    output: &Path,
    fit: &FitPass,
) -> Vec<OsString> {
    if settings.format == OutputFormat::WebM {
        return formats::webm_args(
            info,
            start,
            end,
            settings,
            formats::WebmVideo::Fit(fit),
            output,
        );
    }
    let settings = Settings {
        encoder,
        ..settings.clone()
    };
    build(
        info,
        start,
        0.0,
        end,
        &settings,
        Container::Mp4,
        output,
        Some(fit),
    )
}

/// Most times a too-big result is written again with a lower bitrate.
pub const MAX_REENCODES: u8 = 2;

/// The plan for a "fit to size" job, as [`run`] will make it.
pub fn fit_plan(
    info: &MediaInfo,
    settings: &Settings,
    start: f64,
    end: f64,
) -> Result<Plan, Refusal> {
    let end = end.min(info.duration);
    let (width, height) = info.video.display_size();
    sizefit::plan(sizefit::Input {
        duration: end - start,
        width,
        height,
        fps: info.video.fps(),
        audio_tracks: audio_outputs(info, settings),
        limit_mb: settings.size_limit_mb,
    })
}

/// Why a fragment does not fit, in words.
pub fn explain_refusal(refusal: Refusal, limit_mb: f64) -> String {
    match refusal {
        Refusal::Empty => crate::i18n::t("export.empty").into(),
        Refusal::TooLong {
            shorten_by,
            max_duration,
        } => {
            let whole = max_duration.floor();
            let length = format!("{}:{:02}", whole as u64 / 60, whole as u64 % 60);
            crate::tr!(
                "export.too_long",
                limit = format_mb(limit_mb),
                lines = sizefit::LADDER.last().map_or(360, |r| r.short_side),
                times = crate::i18n::decimal((shorten_by * 10.0).ceil() / 10.0, 1),
                length = length,
            )
        }
    }
}

/// "10", "7,5" (in English "7.5").
pub fn format_mb(mb: f64) -> String {
    if (mb - mb.round()).abs() < 1e-9 {
        format!("{}", mb.round() as i64)
    } else {
        crate::i18n::decimal(mb, 1)
    }
}

/// How a fit-to-size attempt with one encoder ended badly.
enum FitError {
    /// The encoder itself failed: the processor may do it instead.
    Encoder(Failure),
    /// Anything else: cancelled, too big, the disk.
    Other(Failure),
}

fn run_fit(
    tools: &FfTools,
    job: &Job,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
    log_path: &Path,
    dest: Dest,
) -> Result<Done, Failure> {
    let fail = Failure::new;
    let started = Instant::now();
    let settings = &job.settings;
    let start = job.start;
    let end = job.end.min(job.info.duration).max(start + 0.001);
    let plan = fit_plan(&job.info, settings, start, end)
        .map_err(|r| fail(explain_refusal(r, settings.size_limit_mb), None))?;
    let container = container_for(&job.info, settings);
    let fit = Fit {
        job,
        plan,
        start,
        end,
        log_path,
        dest: &dest,
        started,
        container,
    };

    // A video card: one pass, aiming a little lower (it has no first pass to
    // learn the picture from). So is AV1 on the processor.
    let mut failed_encoder = None;
    if settings.encoder != Encoder::Cpu {
        let first_kbps = (plan.video_kbps as f64 * (1.0 - GPU_FIT_HEADROOM)).floor() as u32;
        match fit.passes(
            tools,
            settings.encoder,
            None,
            first_kbps,
            cancel,
            on_progress,
        ) {
            Ok(done) => return Ok(done),
            // Its complaint stays in the log, before the processor's passes.
            Err(FitError::Encoder(_)) if settings.fallback && !cancel.is_cancelled() => {
                failed_encoder = Some(settings.encoder);
            }
            Err(FitError::Encoder(f) | FitError::Other(f)) => return Err(f),
        }
    }

    // AV1 on the processor: one pass like a video card, written again with
    // a lower bitrate while too big.
    if settings.codec == VideoCodec::Av1 {
        let first_kbps = (plan.video_kbps as f64 * (1.0 - GPU_FIT_HEADROOM)).floor() as u32;
        return match fit.passes(tools, Encoder::Cpu, None, first_kbps, cancel, on_progress) {
            Ok(mut done) => {
                done.fell_back = failed_encoder.is_some();
                done.failed_encoder = failed_encoder;
                Ok(done)
            }
            Err(FitError::Encoder(f) | FitError::Other(f)) => Err(f),
        };
    }

    // The processor: two passes, the first only learning the picture.
    let work = WorkDir::create(&job.work_dir)
        .map_err(|e| fail(crate::tr!("export.no_work_dir", error = e), None))?;
    let first = FitPass {
        plan,
        video_kbps: plan.video_kbps,
        pass: 1,
    };
    let args = build_fit(
        &job.info,
        start,
        end,
        settings,
        Encoder::Cpu,
        Path::new(NULL_OUTPUT),
        &first,
    );
    let span = Span {
        offset: 0.0,
        share: FIT_FIRST_SHARE,
        pass: Pass::First,
        started,
    };
    let attempt = run_ffmpeg(
        tools,
        &args,
        end - start,
        log_path,
        Some(&work.0),
        span,
        cancel,
        on_progress,
    );
    if cancel.is_cancelled() {
        return Err(Failure::cancelled());
    }
    match attempt {
        Ok(a) if a.ok => {}
        Ok(a) => return Err(fail(explain(&a.log_text), Some(log_path.to_path_buf()))),
        Err(e) => {
            return Err(fail(
                crate::tr!("export.ffmpeg_start", error = e),
                Some(log_path.to_path_buf()),
            ));
        }
    }
    match fit.passes(
        tools,
        Encoder::Cpu,
        Some(&work),
        plan.video_kbps,
        cancel,
        on_progress,
    ) {
        Ok(mut done) => {
            done.fell_back = failed_encoder.is_some();
            done.failed_encoder = failed_encoder;
            Ok(done)
        }
        Err(FitError::Encoder(f) | FitError::Other(f)) => Err(f),
    }
}

/// A video card writes a fit-to-size file this much under the plan's bitrate.
pub const GPU_FIT_HEADROOM: f64 = 0.03;

/// The bar of a fit-to-size export: the processor's first pass, then the
/// file; the last [`FIT_RETRY_SHARE`] is kept for writing it again, so a
/// retry moves the bar on instead of back.
const FIT_FIRST_SHARE: f64 = 0.45;
const FIT_RETRY_SHARE: f64 = 0.05;

/// Where one write of a fit-to-size export sits on the bar.
fn fit_span(two_pass: bool, reencodes: u8, started: Instant) -> Span {
    let writes_from = if two_pass { FIT_FIRST_SHARE } else { 0.0 };
    let retries_from = 1.0 - FIT_RETRY_SHARE;
    match reencodes {
        0 => Span {
            offset: writes_from,
            share: retries_from - writes_from,
            pass: if two_pass { Pass::Second } else { Pass::Only },
            started,
        },
        n => {
            let slice = FIT_RETRY_SHARE / f64::from(MAX_REENCODES);
            Span {
                offset: retries_from + slice * f64::from(n - 1),
                share: slice,
                pass: Pass::Retry(n),
                started,
            }
        }
    }
}

/// What every pass of one fit-to-size export shares.
struct Fit<'a> {
    job: &'a Job,
    plan: Plan,
    start: f64,
    end: f64,
    log_path: &'a Path,
    dest: &'a Dest,
    started: Instant,
    /// MP4, or WebM.
    container: Container,
}

impl Fit<'_> {
    /// Writes the file, and again with a lower bitrate while it comes out too
    /// big. `work`: the processor's statistics from its first pass; without
    /// it each write is a single pass of `encoder`.
    fn passes(
        &self,
        tools: &FfTools,
        encoder: Encoder,
        work: Option<&WorkDir>,
        first_kbps: u32,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(Stage),
    ) -> Result<Done, FitError> {
        let (job, plan, settings) = (self.job, self.plan, &self.job.settings);
        let duration = self.end - self.start;
        let fail = |message: String, log: Option<PathBuf>| Failure::new(message, log);
        let two_pass = work.is_some();
        let mut video_kbps = first_kbps;
        let mut reencodes = 0u8;
        loop {
            let final_path = output_path_base(
                &self.dest.main,
                &job.base_name(),
                self.container,
                Path::exists,
            );
            let tmp = temp_path(&final_path);
            let pass = FitPass {
                plan,
                video_kbps,
                pass: if two_pass { 2 } else { 0 },
            };
            let args = build_fit(
                &job.info, self.start, self.end, settings, encoder, &tmp, &pass,
            );
            let span = fit_span(two_pass, reencodes, self.started);
            let attempt = run_ffmpeg(
                tools,
                &args,
                duration,
                self.log_path,
                work.map(|w| w.0.as_path()),
                span,
                cancel,
                on_progress,
            );
            if cancel.is_cancelled() {
                return Err(FitError::Other(Failure::cancelled().discarding(&tmp)));
            }
            let log = Some(self.log_path.to_path_buf());
            let size = std::fs::metadata(&tmp).map_or(0, |m| m.len());
            match attempt {
                Ok(a) if a.ok && size > 0 => {}
                // A video card that gives up: the processor may still do it.
                Ok(a) if encoder != Encoder::Cpu => {
                    let failure = Failure::new(explain(&a.log_text), log).discarding(&tmp);
                    return Err(FitError::Encoder(failure));
                }
                Ok(a) if !a.ok => {
                    return Err(FitError::Other(
                        fail(explain(&a.log_text), log).discarding(&tmp),
                    ));
                }
                Ok(_) => {
                    return Err(FitError::Other(
                        fail(crate::i18n::t("export.no_output").into(), log).discarding(&tmp),
                    ));
                }
                Err(e) => {
                    return Err(FitError::Other(
                        fail(crate::tr!("export.ffmpeg_start", error = e), log).discarding(&tmp),
                    ));
                }
            }
            if size <= plan.limit_bytes {
                let made = deliver(
                    &tmp,
                    job,
                    &self.dest.main,
                    &self.dest.others,
                    self.dest.failed.clone(),
                    self.container,
                    cancel,
                    on_progress,
                )
                .map_err(|message| {
                    FitError::Other(undelivered(message, log.clone(), cancel, &tmp))
                })?;
                let frame = job.info.video.frame_duration();
                let wrong = check_duration(tools, &made.path, duration, frame);
                return Ok(Done {
                    path: made.path,
                    start: self.start,
                    encoder: Some(encoder),
                    fell_back: false,
                    failed_encoder: None,
                    log: self.log_path.to_path_buf(),
                    fit: Some(FitReport {
                        plan,
                        size,
                        video_kbps,
                        reencodes,
                    }),
                    copies: made.copies,
                    length_ok: wrong.is_none(),
                    warning: wrong.or(made.warning),
                });
            }
            // Too big. Lower the picture's bitrate by the excess, aiming 3 % under
            // the target this time, and write the file again.
            let excess_bits =
                (size as f64 - plan.target_bytes as f64 * sizefit::TARGET_SHARE) * 8.0;
            let lowered = video_kbps as f64 - excess_bits / duration / 1000.0;
            if reencodes >= MAX_REENCODES || lowered < sizefit::HARD_FLOOR_KBPS as f64 {
                let mut failure = Failure::new(
                    crate::tr!(
                        "export.still_too_big",
                        size = format_mb((size as f64 / sizefit::MB * 10.0).ceil() / 10.0),
                        limit = format_mb(settings.size_limit_mb),
                        times = reencodes,
                    ),
                    log,
                );
                failure.oversized = Some(Box::new(Oversized {
                    tmp,
                    size,
                    limit_bytes: plan.limit_bytes,
                    dir: self.dest.main.clone(),
                    base: job.base_name(),
                    copy_to: self.dest.others.clone(),
                    failed: self.dest.failed.clone(),
                    order: order(job),
                    container: self.container,
                    replace: job.replace.clone(),
                }));
                return Err(FitError::Other(failure));
            }
            if !process::remove_file_patiently(&tmp) {
                return Err(FitError::Other(
                    fail(crate::i18n::t("export.retry_delete_failed").into(), log).discarding(&tmp),
                ));
            }
            video_kbps = lowered.floor() as u32;
            reencodes += 1;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::info;

    fn settings(mode: ExportMode, audio_mode: AudioMode, tracks: &[(bool, f32)]) -> Settings {
        Settings {
            format: OutputFormat::Mp4,
            gif: GifOptions::default(),
            mode,
            codec: VideoCodec::H264,
            precise: PreciseSettings::default(),
            encoder: Encoder::Cpu,
            tuning: Tuning::default(),
            fallback: true,
            audio_mode,
            tracks: tracks
                .iter()
                .map(|&(enabled, volume)| TrackSetting { enabled, volume })
                .collect(),
            size_limit_mb: 10.0,
        }
    }

    fn args(info: &MediaInfo, s: &Settings, start: f64) -> Vec<String> {
        let c = container_for(info, s);
        build_args(info, start, start + 10.0, s, c, Path::new("out.part"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn has(args: &[String], pair: [&str; 2]) -> bool {
        args.windows(2).any(|w| w == pair)
    }

    #[test]
    fn a_run_never_goes_back() {
        // As ffmpeg 9.1 told it at the end of a 30 s cut.
        let mut furthest = 0.0;
        let told = [
            "N/A", "-21333", "15000000", "29760000", "29400000", "30000000",
        ];
        let seen: Vec<_> = told
            .iter()
            .map(|us| reached(us, 30.0, &mut furthest).map(|f| (f * 1000.0).round()))
            .collect();
        assert_eq!(
            seen,
            [
                None,
                Some(0.0),
                Some(500.0),
                Some(992.0),
                Some(992.0),
                Some(1000.0)
            ]
        );
    }

    #[test]
    fn ffmpeg_tells_its_progress_five_times_a_second() {
        let s = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        let a = args(&info(&[1]), &s, 5.0);
        assert!(has(&a, ["-progress", "pipe:1"]), "{a:?}");
        assert!(has(&a, ["-stats_period", "0.2"]), "{a:?}");
        // Options of the whole run: before the input.
        let at = |x: &str| a.iter().position(|y| y == x).unwrap();
        assert!(at("-stats_period") < at("-i"));
    }

    /// Every video encoder name the program ever uses.
    const VIDEO_ENCODERS: &[&str] = &[
        "libx264",
        "libx265",
        "libsvtav1",
        "libaom-av1",
        "h264_nvenc",
        "hevc_nvenc",
        "av1_nvenc",
        "h264_qsv",
        "hevc_qsv",
        "av1_qsv",
        "h264_amf",
        "hevc_amf",
        "av1_amf",
    ];

    /// «Быстрый» copies the video whatever the encoder settings say: the
    /// same command for every encoder, codec and tuning, never an encoder.
    #[test]
    fn the_fast_mode_copies_whatever_the_encoder_settings() {
        let mut hevc = info(&[1, 2]);
        hevc.video.codec = "hevc".into();
        let sources = [info(&[1]), info(&[1, 2]), hevc];
        let tracks = [(true, 1.0), (true, 1.0)];
        for i in &sources {
            for audio_mode in [AudioMode::Mix, AudioMode::Separate] {
                let base = settings(ExportMode::Fast, audio_mode, &tracks[..i.audio.len()]);
                let reference = args(i, &base, 12.0);
                assert!(has(&reference, ["-c:v", "copy"]), "{reference:?}");
                if i.video.codec == "hevc" {
                    assert!(has(&reference, ["-tag:v", "hvc1"]), "{reference:?}");
                }
                for x in VIDEO_ENCODERS {
                    assert!(!reference.iter().any(|a| a == x), "{x} in {reference:?}");
                }
                for codec in crate::encoders::CODECS {
                    for encoder in [Encoder::Cpu, Encoder::Nvenc, Encoder::Qsv, Encoder::Amf] {
                        for tuning in [
                            Tuning::default(),
                            Tuning {
                                nvenc_basic: true,
                                aom: true,
                                fit: true,
                                quality: crate::config::GpuQuality::Better,
                            },
                        ] {
                            let s = Settings {
                                codec,
                                encoder,
                                tuning,
                                fallback: false,
                                ..base.clone()
                            };
                            assert!(!encodes_video(&s), "nothing to ask the video card");
                            assert_eq!(args(i, &s, 12.0), reference, "{codec:?} {encoder:?}");
                        }
                    }
                }
            }
        }
        // WebM and GIF, and the other modes, do encode.
        let mut s = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.0)]);
        s.format = OutputFormat::WebM;
        assert!(encodes_video(&s));
        assert!(encodes_video(&settings(
            ExportMode::Precise,
            AudioMode::Mix,
            &[]
        )));
        assert!(encodes_video(&settings(
            ExportMode::FitSize,
            AudioMode::Mix,
            &[]
        )));
    }

    #[test]
    fn the_fast_mode_keeps_its_cut_options() {
        let i = info(&[1, 2]);
        let s = settings(
            ExportMode::Fast,
            AudioMode::Separate,
            &[(true, 1.0), (true, 1.0)],
        );
        let a = args(&i, &s, 20.0);
        // A coarse seek before the input, the fine one after it, a length.
        let first_ss = a.iter().position(|x| x == "-ss").unwrap();
        let input = a.iter().position(|x| x == "-i").unwrap();
        assert!(first_ss < input);
        assert!(a[input..].iter().any(|x| x == "-ss"), "{a:?}");
        assert!(a[input..].iter().any(|x| x == "-t"), "{a:?}");
        assert!(has(&a, ["-avoid_negative_ts", "make_zero"]));
        assert!(has(&a, ["-c:a:0", "copy"]) && has(&a, ["-c:a:1", "copy"]));
        assert!(has(&a, ["-map", "0:1"]) && has(&a, ["-map", "0:2"]));
        assert!(has(&a, ["-movflags", "+faststart"]));
        // Nothing newer than ffmpeg 6.0.
        for newer in [
            "-display_rotation",
            "-stats_enc_pre",
            "-readrate_initial_burst",
        ] {
            assert!(!a.iter().any(|x| x.starts_with(newer)), "{newer}");
        }
    }

    #[test]
    fn av1_fits_a_size_in_one_pass_on_the_processor() {
        let i = info(&[1]);
        let mut s = settings(ExportMode::FitSize, AudioMode::Mix, &[(true, 1.0)]);
        s.codec = VideoCodec::Av1;
        let plan = fit_plan(&i, &s, 0.0, 10.0).unwrap();
        let fit = FitPass {
            plan,
            video_kbps: 900,
            pass: 0,
        };
        let a: Vec<String> = fit_video_args(&s, &fit);
        assert!(has(&a, ["-c:v", "libsvtav1"]) && has(&a, ["-b:v", "900k"]));
        assert!(
            !a.iter().any(|x| x == "-pass" || x == "-x265-params"),
            "{a:?}"
        );
        s.tuning.aom = true;
        let a = fit_video_args(&s, &fit);
        assert!(has(&a, ["-c:v", "libaom-av1"]) && has(&a, ["-cpu-used", "6"]));
    }

    #[test]
    fn fast_mix_of_two_tracks_copies_video_and_encodes_audio() {
        let i = info(&[1, 2]);
        let s = settings(
            ExportMode::Fast,
            AudioMode::Mix,
            &[(true, 1.0), (true, 0.5)],
        );
        let a = args(&i, &s, 20.0);
        assert!(has(&a, ["-c:v", "copy"]));
        assert!(has(&a, ["-map", "[mix_cut]"]));
        assert!(has(&a, ["-c:a:0", "aac"]));
        assert!(has(&a, ["-avoid_negative_ts", "make_zero"]));
        let graph = &a[a.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(graph.contains("[0:1]") && graph.contains("[0:2]"));
        assert!(graph.contains("volume=0.500"));
        assert!(graph.contains("amix=inputs=2:duration=longest:normalize=0"));
        assert!(graph.contains("alimiter"), "mixing must not clip");
        let input = a.iter().position(|x| x == "-i").unwrap();
        let seeks: Vec<_> = (0..a.len()).filter(|&k| a[k] == "-ss").collect();
        assert_eq!(seeks.len(), 2);
        assert!(
            seeks[0] < input && seeks[1] > input,
            "coarse input seek, exact output seek"
        );
        let value = |k: usize| a[k + 1].parse::<f64>().unwrap();
        assert!(value(seeks[0]) <= 19.0);
        // 16 frames of reordering delay at 60 fps must fit into the margin.
        let margin = 20.0 - value(seeks[0]) - value(seeks[1]);
        assert!(margin > 16.0 / 60.0 && margin < 0.3, "{margin}");
        // The audio starts at 20 s exactly, the copy ends at 30 s.
        let from = 20.0 - value(seeks[0]);
        assert!(graph.contains(&format!("atrim=start={from:.6}")), "{graph}");
        let t = a[a.iter().position(|x| x == "-t").unwrap() + 1]
            .parse::<f64>()
            .unwrap();
        assert!((value(seeks[1]) + t - (30.0 - value(seeks[0]))).abs() < 1e-5);
    }

    fn fit_args(s: &Settings, pass: u8, output: &str) -> Vec<String> {
        let i = info(&[1, 2]);
        let plan = fit_plan(&i, s, 20.0, 50.0).unwrap();
        let fit = FitPass {
            plan,
            video_kbps: 1234,
            pass,
        };
        build(
            &i,
            20.0,
            0.0,
            50.0,
            s,
            Container::Mp4,
            Path::new(output),
            Some(&fit),
        )
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
    }

    #[test]
    fn fit_to_size_runs_two_passes_with_a_bitrate() {
        let mut s = settings(
            ExportMode::FitSize,
            AudioMode::Mix,
            &[(true, 1.0), (true, 1.0)],
        );
        s.size_limit_mb = 10.0;
        let first = fit_args(&s, 1, NULL_OUTPUT);
        assert!(has(&first, ["-c:v", "libx264"]));
        assert!(has(&first, ["-b:v", "1234k"]));
        assert!(has(&first, ["-pass", "1"]));
        assert!(has(&first, ["-passlogfile", PASS_LOG]));
        assert!(
            first.contains(&"-an".to_string()) && !first.contains(&"-filter_complex".to_string())
        );
        assert!(has(&first, ["-f", "null"]));
        assert_eq!(first.last().unwrap(), NULL_OUTPUT);
        // Exact start, like the precise mode.
        assert!(has(&first, ["-ss", "20.000000"]));

        let second = fit_args(&s, 2, "out.part");
        assert!(has(&second, ["-pass", "2"]));
        // 30 s in 10 MB: 2712 kbit/s, 128 of them for the one mixed track.
        assert!(has(&second, ["-c:a:0", "aac"]));
        assert!(has(&second, ["-b:a:0", "128k"]));
        assert!(has(&second, ["-movflags", "+faststart"]));
        assert!(has(&second, ["-f", "mp4"]));
        let vf = &second[second.iter().position(|x| x == "-vf").unwrap() + 1];
        assert!(vf.starts_with("scale=1920:1080"), "{vf}");
        assert!(
            vf.ends_with(",fps=30"),
            "2.6 Mbit/s is too little for 1080p60: {vf}"
        );

        s.codec = VideoCodec::H265;
        let h265 = fit_args(&s, 2, "out.part");
        assert!(has(&h265, ["-c:v", "libx265"]));
        assert!(has(
            &h265,
            [
                "-x265-params",
                "pass=2:stats=framecut-pass.log:log-level=error"
            ]
        ));
        assert!(has(&h265, ["-tag:v", "hvc1"]));

        s.audio_mode = AudioMode::Separate;
        let separate = fit_args(&s, 2, "out.part");
        assert!(
            has(&separate, ["-b:a:1", "96k"]),
            "two tracks of 96 kbit/s: {separate:?}"
        );
    }

    #[test]
    fn refusals_say_what_to_do() {
        let text = explain_refusal(
            Refusal::TooLong {
                shorten_by: 1.53,
                max_duration: 380.4,
            },
            10.0,
        );
        assert!(
            text.contains("10 МБ") && text.contains("в 1,6 раза") && text.contains("до 6:20"),
            "{text}"
        );
        assert_eq!(format_mb(7.5), "7,5");
    }

    #[test]
    fn unfinished_files_are_named_for_their_writer() {
        let tmp = temp_path(Path::new(r"E:\clips\клип_cut.mp4"));
        let name = tmp.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(".framecut-") && name.ends_with(".tmp"),
            "{name}"
        );
        assert_eq!(tmp.parent(), Some(Path::new(r"E:\clips")));
        assert_eq!(temp_writer(&name), Some(std::process::id()));
        assert_ne!(temp_path(Path::new("a.mp4")), temp_path(Path::new("a.mp4")));
        // Before 0.5.
        assert_eq!(temp_writer("клип_cut.framecut-1234-56789.part"), Some(1234));
        for other in [
            "клип_cut.mp4",
            ".framecut-x-1.tmp",
            ".framecut-12-ab.tmp",
            "a.part",
            ".framecut-12-3.mp4",
        ] {
            assert_eq!(temp_writer(other), None, "{other}");
        }
    }

    #[test]
    fn leftovers_of_a_program_that_is_gone_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        // No process has an id this large and odd on Windows (they are multiples of 4).
        let gone = dir.path().join(".framecut-4294967291-1.tmp");
        let old_gone = dir.path().join("клип.framecut-4294967291-2.part");
        let mine = temp_path(&dir.path().join("x.mp4"));
        let video = dir.path().join("клип.mp4");
        for f in [&gone, &old_gone, &mine, &video] {
            std::fs::write(f, b"x").unwrap();
        }
        assert_eq!(
            remove_leftovers(&[dir.path().to_path_buf(), dir.path().join("нет такой")]),
            2
        );
        assert!(!gone.exists() && !old_gone.exists());
        assert!(
            mine.exists() && video.exists(),
            "a running export and other files stay"
        );
    }

    #[test]
    fn disks_are_named_as_people_name_them() {
        assert_eq!(drive_name(Path::new(r"E:\Видео\клипы")), "E:");
        assert_eq!(drive_name(Path::new(r"d:\")), "D:");
        assert_eq!(drive_name(Path::new(r"\\?\C:\a")), "C:");
        assert_eq!(drive_name(Path::new(r"\\nas\видео\2026")), r"\\nas\видео");
    }

    #[test]
    fn running_out_of_room_is_said_plainly() {
        const GB: u64 = 1024 * 1024 * 1024;
        assert_eq!(space_needed(1000), 1100);
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert_eq!(space_shortage("E:", 2 * GB, 2 * GB), None);
            assert_eq!(
                space_shortage("E:", GB * 12 / 10, GB * 8 / 10).unwrap(),
                "На диске E: не хватает места: нужно около 1,2 ГБ, свободно 0,8 ГБ"
            );
            assert_eq!(
                space_shortage("D:", 300 * 1024 * 1024, 120 * 1024 * 1024).unwrap(),
                "На диске D: не хватает места: нужно около 300 МБ, свободно 120 МБ"
            );
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || {
            assert_eq!(
                space_shortage("E:", GB * 12 / 10, GB * 8 / 10).unwrap(),
                "Not enough room on E:: about 1.2 GB needed, 0.8 GB free"
            );
        });
    }
    #[test]
    fn templates_with_the_cuts_times_are_told_apart() {
        for with in [
            "{name}_{start}",
            "{end}",
            "{имя} {длит}",
            "{начало}-{конец}",
        ] {
            assert!(names_the_cut(with), "{with}");
        }
        for without in ["", "{name}_cut", "{имя} {номер} {дата} {время}", "start"]
        {
            assert!(!names_the_cut(without), "{without}");
        }
    }

    #[test]
    fn an_oversized_result_is_kept_or_discarded_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(".framecut-1-2.tmp");
        std::fs::write(&tmp, b"x").unwrap();
        let other = tempfile::tempdir().unwrap();
        let o = Oversized {
            tmp: tmp.clone(),
            size: 1,
            limit_bytes: 0,
            dir: dir.path().to_path_buf(),
            base: format!("клип с пробелом{CUT_SUFFIX}"),
            copy_to: vec![other.path().to_path_buf()],
            failed: Vec::new(),
            order: vec![dir.path().to_path_buf(), other.path().to_path_buf()],
            container: Container::Mp4,
            replace: Vec::new(),
        };
        let made = keep_oversized(&o, Path::new("no such source.mp4")).unwrap();
        let (kept, copies) = (made.path, made.copies);
        assert_eq!(made.warning, None);
        assert_eq!(kept, dir.path().join("клип с пробелом_cut.mp4"));
        assert!(kept.exists() && !tmp.exists());
        assert_eq!(
            copies,
            [Copied {
                dir: other.path().to_path_buf(),
                result: Ok(other.path().join("клип с пробелом_cut.mp4")),
            }]
        );
        std::fs::write(&tmp, b"x").unwrap();
        assert!(discard_oversized(&o));
        assert!(!tmp.exists());
    }

    fn job_to(dir: &Path, copy_to: Vec<PathBuf>) -> Job {
        Job {
            info: info(&[1]),
            start: 0.0,
            end: 1.0,
            settings: settings(ExportMode::Fast, AudioMode::Mix, &[]),
            dir: dir.to_path_buf(),
            log_dir: dir.to_path_buf(),
            work_dir: dir.to_path_buf(),
            suffix: CUT_SUFFIX.into(),
            name: None,
            copy_to,
            replace: Vec::new(),
        }
    }

    #[test]
    fn folders_that_cannot_be_written_are_set_aside() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        std::fs::create_dir(&b).unwrap();
        // A file where a folder should be, and a folder that is not there.
        let not_dir = root.path().join("файл");
        std::fs::write(&not_dir, b"x").unwrap();
        assert!(check_writable(&b).is_ok());
        assert!(check_writable(&a).is_err());
        assert!(
            std::fs::read_dir(&b).unwrap().next().is_none(),
            "the test file is removed"
        );

        // The first folder is missing: the next writable one gets the file.
        let (main, others, failed) =
            targets(&job_to(&a, vec![not_dir.clone(), b.clone(), b.clone()])).unwrap();
        assert_eq!(main, b);
        assert!(others.is_empty(), "the same folder twice gets one file");
        assert_eq!(
            failed.iter().map(|c| c.dir.clone()).collect::<Vec<_>>(),
            [a.clone(), not_dir]
        );
        assert!(failed.iter().all(|c| c.result.is_err()));

        let failure = targets(&job_to(&a, Vec::new())).unwrap_err();
        assert!(
            failure.message.contains("Папка не найдена"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn delivering_names_moves_and_copies() {
        let root = tempfile::tempdir().unwrap();
        let dirs: Vec<PathBuf> = ["main", "copy 1", "copy 2"]
            .iter()
            .map(|n| root.path().join(n))
            .collect();
        for d in &dirs {
            std::fs::create_dir(d).unwrap();
        }
        let gone = root.path().join("gone");
        let job = job_to(
            &dirs[0],
            vec![gone.clone(), dirs[1].clone(), dirs[2].clone()],
        );
        let (main, others, failed) = targets(&job).unwrap();
        // "copy 2" has the name taken.
        std::fs::write(dirs[2].join("игра 1_cut.mkv"), b"old").unwrap();
        let tmp = temp_path(&main.join("игра 1_cut.mkv"));
        std::fs::write(&tmp, b"new file").unwrap();
        let mut stages = Vec::new();
        let Delivered { path, copies, .. } = deliver(
            &tmp,
            &job,
            &main,
            &others,
            failed,
            Container::Mkv,
            &CancelToken::new(),
            &mut |s| stages.push(s),
        )
        .unwrap();
        assert_eq!(path, dirs[0].join("игра 1_cut.mkv"));
        assert!(!tmp.exists());
        assert_eq!(
            copies.iter().map(|c| c.dir.clone()).collect::<Vec<_>>(),
            [gone, dirs[1].clone(), dirs[2].clone()]
        );
        assert!(copies[0].result.is_err());
        assert_eq!(copies[1].result, Ok(dirs[1].join("игра 1_cut.mkv")));
        assert_eq!(copies[2].result, Ok(dirs[2].join("игра 1_cut_2.mkv")));
        assert_eq!(
            std::fs::read(dirs[2].join("игра 1_cut.mkv")).unwrap(),
            b"old"
        );
        assert_eq!(
            std::fs::read(dirs[2].join("игра 1_cut_2.mkv")).unwrap(),
            b"new file"
        );
        assert_eq!(
            stages,
            [
                Stage::Copying {
                    fraction: ENCODE_SHARE_WITH_COPIES,
                    done: 0,
                    total: 2
                },
                Stage::Copying {
                    fraction: ENCODE_SHARE_WITH_COPIES,
                    done: 0,
                    total: 2
                },
                Stage::Copying {
                    fraction: ENCODE_SHARE_WITH_COPIES + (1.0 - ENCODE_SHARE_WITH_COPIES) / 2.0,
                    done: 1,
                    total: 2
                },
            ]
        );
        for d in &dirs {
            let parts = std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "part"))
                .count();
            assert_eq!(parts, 0);
        }
    }

    #[test]
    fn encoding_takes_most_of_the_bar_when_copies_follow() {
        let mut seen = Vec::new();
        {
            let mut sink = |s| seen.push(s);
            let mut p = scaled(&mut sink, 2);
            p(Stage::Encoding {
                fraction: 1.0,
                remaining: None,
                pass: Pass::Only,
            });
            p(Stage::Finishing);
        }
        assert_eq!(
            seen,
            [
                Stage::Encoding {
                    fraction: ENCODE_SHARE_WITH_COPIES,
                    remaining: None,
                    pass: Pass::Only
                },
                Stage::Copying {
                    fraction: ENCODE_SHARE_WITH_COPIES,
                    done: 0,
                    total: 2
                },
            ]
        );
    }

    #[test]
    fn reads_framecrc_times() {
        let text = "#software: Lavf62\n#tb 0: 1/1000\n#media_type 0: video\n\
                    0,         33,        100,       16,   123456, 0x1234abcd, F=0x1\n\
                    0,         50,         67,       16,     2000, 0x00000001\n";
        assert_eq!(framecrc_times(text), Some(vec![0.1, 0.067]));
        assert_eq!(framecrc_times("#tb 0: 1/1000\n"), Some(vec![]));
        assert_eq!(framecrc_times("0, 1, 2, 3, 4, 0x0\n"), None, "no timebase");
    }

    #[test]
    fn single_unchanged_track_is_copied_without_filters() {
        let i = info(&[1, 2]);
        let s = settings(
            ExportMode::Fast,
            AudioMode::Mix,
            &[(false, 1.0), (true, 1.0)],
        );
        let a = args(&i, &s, 0.0);
        assert!(!a.contains(&"-filter_complex".to_string()));
        assert!(!a.contains(&"-ss".to_string()), "no seek at the very start");
        assert!(has(&a, ["-map", "0:2"]));
        assert!(has(&a, ["-c:a:0", "copy"]));
    }

    #[test]
    fn separate_tracks_keep_order_and_encode_only_changed_ones() {
        let i = info(&[1, 2, 3]);
        let s = settings(
            ExportMode::Fast,
            AudioMode::Separate,
            &[(true, 1.0), (false, 1.0), (true, 1.5)],
        );
        let a = args(&i, &s, 5.0);
        let maps: Vec<&String> = a
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| &w[1])
            .collect();
        assert_eq!(maps, ["0:0", "0:1", "[s2_cut]"]);
        assert!(has(&a, ["-c:a:0", "copy"]));
        assert!(has(&a, ["-c:a:1", "aac"]));
        assert!(a.iter().any(|x| x.contains("alimiter")), "boost is limited");
    }

    #[test]
    fn no_enabled_tracks_means_no_audio() {
        let i = info(&[1]);
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[(false, 1.0)]);
        assert!(args(&i, &s, 1.0).contains(&"-an".to_string()));
        let silent = info(&[]);
        let s = settings(ExportMode::Precise, AudioMode::Mix, &[]);
        assert!(args(&silent, &s, 1.0).contains(&"-an".to_string()));
    }

    #[test]
    fn precise_mode_encodes_at_exact_start() {
        let i = info(&[1]);
        let s = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        let a = args(&i, &s, 12.345);
        assert!(has(&a, ["-ss", "12.345000"]));
        assert!(has(&a, ["-c:v", "libx264"]));
        assert!(has(&a, ["-c:a:0", "aac"]), "exact audio cut");
        assert!(!a.contains(&"-avoid_negative_ts".to_string()));
        assert_eq!(a.last().unwrap(), "out.part");
        assert!(has(&a, ["-f", "mp4"]));
        // As the source: its size, frame rate and bitrates, nothing filtered.
        assert!(!a.contains(&"-vf".to_string()));
        assert!(
            has(&a, ["-b:v", "8000k"]) && has(&a, ["-b:a:0", "160k"]),
            "{a:?}"
        );
    }

    #[test]
    fn precise_settings_reach_ffmpeg() {
        let i = info(&[1, 2]);
        let mut s = settings(
            ExportMode::Precise,
            AudioMode::Separate,
            &[(true, 1.0), (true, 1.0)],
        );
        s.precise = PreciseSettings {
            short_side: Some(720),
            fps: Some(30.0),
            video_mbps: Some(2.5),
            audio: true,
            audio_kbps: Some(96),
        };
        let a = args(&i, &s, 5.0);
        assert!(
            has(&a, ["-vf", "scale=1280:720:flags=lanczos,setsar=1,fps=30"]),
            "{a:?}"
        );
        assert!(has(&a, ["-b:v", "2500k"]));
        assert!(has(&a, ["-b:a:0", "96k"]) && has(&a, ["-b:a:1", "96k"]));

        // Never above the source: 1080p60 stays as it is for 2160p and 120 fps.
        s.precise.short_side = Some(2160);
        s.precise.fps = Some(120.0);
        let out = precise_out(&i, &s);
        assert_eq!(
            (out.width, out.height, out.fps, out.scaled, out.fps_changed),
            (1920, 1080, 60.0, false, false)
        );
        assert!(!args(&i, &s, 5.0).contains(&"-vf".to_string()));
        // A frame rate typed in keeps its decimals; an upright picture scales by its width.
        s.precise.fps = Some(29.97);
        let mut upright = i.clone();
        upright.video.rotation = 90;
        s.precise.short_side = Some(720);
        let out = precise_out(&upright, &s);
        assert_eq!((out.width, out.height), (720, 1280));
        assert_eq!(
            precise_filters(&out).unwrap(),
            "scale=720:1280:flags=lanczos,setsar=1,fps=29.97"
        );

        // Sound off: no track, whatever the tracks say.
        s.precise.audio = false;
        assert!(args(&i, &s, 5.0).contains(&"-an".to_string()));
        assert_eq!(audio_outputs(&i, &s), 0);
        // The switch belongs to the precise mode only.
        let fast = Settings {
            mode: ExportMode::Fast,
            ..s.clone()
        };
        assert_eq!(audio_outputs(&i, &fast), 2);
    }

    #[test]
    fn source_bitrates_when_the_file_tells_and_when_not() {
        let mut i = info(&[1, 2]);
        let both = [TrackSetting::default(), TrackSetting::default()];
        assert_eq!(source_video_kbps(&i), Some(8000));
        assert_eq!(source_audio_kbps(&i, &both), 160);
        i.audio[1].bit_rate = Some(320_000.0);
        assert_eq!(source_audio_kbps(&i, &both), 320);
        // Only enabled tracks count.
        let first = [
            TrackSetting::default(),
            TrackSetting {
                enabled: false,
                volume: 1.0,
            },
        ];
        assert_eq!(source_audio_kbps(&i, &first), 160);
        // Nothing stated: the usual AAC bitrate; a tiny one is raised to the lowest offered.
        i.audio[0].bit_rate = None;
        assert_eq!(source_audio_kbps(&i, &first), AUDIO_KBPS);
        i.audio[0].bit_rate = Some(24_000.0);
        assert_eq!(source_audio_kbps(&i, &first), 64);
        // No bitrate and no size: twice the "fit to size" floor for 1080p60.
        i.video.bit_rate = None;
        i.bit_rate = None;
        i.size = None;
        assert_eq!(source_video_kbps(&i), None);
        let s = settings(
            ExportMode::Precise,
            AudioMode::Mix,
            &[(true, 1.0), (true, 1.0)],
        );
        assert_eq!(precise_out(&i, &s).video_kbps, 7000);
    }

    #[test]
    fn containers() {
        let mut i = info(&[1]);
        let fast = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.0)]);
        assert_eq!(container_for(&i, &fast), Container::Mp4);
        i.audio[0].codec = "pcm_s16le".into();
        assert_eq!(container_for(&i, &fast), Container::Mkv);
        // Re-encoding the audio makes it fit again.
        let louder = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.2)]);
        assert_eq!(container_for(&i, &louder), Container::Mp4);
        i.video.codec = "prores".into();
        assert_eq!(container_for(&i, &louder), Container::Mkv);
        let precise = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        assert_eq!(container_for(&i, &precise), Container::Mp4);
    }

    #[test]
    fn names_follow_the_template() {
        let now = Stamp {
            year: 2026,
            month: 3,
            day: 7,
            hour: 9,
            minute: 5,
            second: 2,
        };
        let src = Path::new(r"D:\Видео\матч 1.mkv");
        assert_eq!(
            render_name(crate::config::DEFAULT_NAME_TEMPLATE, src, 0.0, 1.0, &now),
            "матч 1_cut"
        );
        assert_eq!(
            render_name("{name} {date} {time}", src, 0.0, 1.0, &now),
            "матч 1 2026-03-07 09-05-02"
        );
        assert_eq!(
            render_name("{name}_{start}_{end}", src, 62.3, 3725.0, &now),
            "матч 1_01-02_1-02-05"
        );
        // Characters Windows refuses, and a name of nothing at all.
        assert_eq!(
            render_name("a:b/c*?{name}", src, 0.0, 1.0, &now),
            "a_b_c__матч 1"
        );
        assert_eq!(render_name(" . ", src, 0.0, 1.0, &now), "матч 1_cut");
        assert_eq!(render_name("{unknown}", src, 0.0, 1.0, &now), "{unknown}");
        let taken = [PathBuf::from(r"D:\out\x.mp4")];
        assert_eq!(
            output_path_base(Path::new(r"D:\out"), "x", Container::Mp4, |p| taken
                .iter()
                .any(|t| t == p)),
            PathBuf::from(r"D:\out\x_2.mp4")
        );
    }

    fn stamp() -> Stamp {
        Stamp {
            year: 2026,
            month: 12,
            day: 19,
            hour: 21,
            minute: 4,
            second: 9,
        }
    }

    #[test]
    fn every_field_is_filled_in_english_and_russian() {
        let now = stamp();
        let src = Path::new(r"D:\Игры\Lethal Company 2026-12-19.mkv");
        let name = |t: &str| render_name(t, src, 62.0, 75.5, &now);
        assert_eq!(name("{name}_cut"), "Lethal Company 2026-12-19_cut");
        assert_eq!(name("{имя}_cut"), "Lethal Company 2026-12-19_cut");
        assert_eq!(name("{name} {n}"), "Lethal Company 2026-12-19 1");
        assert_eq!(name("{номер}"), "1");
        assert_eq!(name("{date} {time}"), "2026-12-19 21-04-09");
        assert_eq!(name("{дата} {время}"), "2026-12-19 21-04-09");
        assert_eq!(name("{start}-{end}"), "01-02-01-15");
        assert_eq!(name("{начало}_{конец}"), "01-02_01-15");
        assert_eq!(name("{dur}"), "00-13");
        assert_eq!(name("{длит}"), "00-13");
        // A name typed without fields stays as typed.
        assert_eq!(name("Финал"), "Финал");
    }

    #[test]
    fn the_field_list_follows_the_language() {
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert!(field_list(false).starts_with("{имя}, {номер}"));
            assert!(field_list(true).starts_with("{name}, {n}"));
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || {
            assert_eq!(
                field_list(false),
                "{name}, {n}, {date}, {time}, {start}, {end}, {dur}"
            );
        });
    }

    #[test]
    fn names_lose_what_windows_does_not_allow() {
        let c = clean_name(r#"a\b/c:d*e?f"g<h>i|j"#).unwrap();
        assert_eq!(c.name, "a_b_c_d_e_f_g_h_i_j");
        assert!(c.changed);
        let plain = clean_name("клип").unwrap();
        assert!(!plain.changed);
        // Spaces and dots at the end go; one of nothing is no name.
        assert_eq!(clean_name("клип. . ").unwrap().name, "клип");
        assert_eq!(clean_name("  ...  "), None);
        assert_eq!(clean_name(""), None);
        assert_eq!(clean_name("\u{7}").unwrap().name, "_");
    }

    #[test]
    fn device_names_are_changed() {
        for raw in ["CON", "con", "Nul", "COM1", "lpt9", "aux"] {
            let c = clean_name(raw).unwrap();
            assert_eq!(c.name, format!("{raw}_"), "{raw}");
            assert!(c.changed);
        }
        assert_eq!(clean_name("con.part 2").unwrap().name, "con_.part 2");
        // Only the whole word: these are ordinary names.
        assert_eq!(clean_name("CONSOLE").unwrap().name, "CONSOLE");
        assert_eq!(clean_name("COM10").unwrap().name, "COM10");
        assert_eq!(clean_name("my con").unwrap().name, "my con");
    }

    #[test]
    fn a_typed_extension_is_dropped() {
        assert_eq!(clean_name("clip.mp4").unwrap().name, "clip");
        assert_eq!(clean_name("clip.MKV").unwrap().name, "clip");
        assert_eq!(clean_name("clip.webm").unwrap().name, "clip");
        assert_eq!(clean_name("clip.gif").unwrap().name, "clip");
        // Not every dot is an extension.
        assert_eq!(clean_name("v1.2 final").unwrap().name, "v1.2 final");
        assert_eq!(clean_name("clip.txt").unwrap().name, "clip.txt");
        assert_eq!(clean_name(".mp4"), None);
        let now = stamp();
        let src = Path::new(r"D:\a.mkv");
        assert_eq!(render_name("{name}.mp4", src, 0.0, 1.0, &now), "a");
        assert_eq!(render_name(".mp4", src, 0.0, 1.0, &now), "a_cut");
    }

    #[test]
    fn long_names_are_cut_to_fit_the_path() {
        let dir = Path::new(r"D:\Нарезки\Игры");
        let long = "я".repeat(400);
        let short = fit_length(&long, dir, Container::Mp4);
        let path = output_path_base(dir, &short, Container::Mp4, |_| false);
        assert!(path.as_os_str().to_string_lossy().chars().count() <= MAX_PATH_CHARS);
        // Room is left for a number.
        let numbered = dir.join(format!("{short}_99.mp4"));
        assert!(numbered.as_os_str().to_string_lossy().chars().count() <= MAX_PATH_CHARS);
        assert_eq!(fit_length("клип", dir, Container::Mp4), "клип");
        // A cut that ends in a space or a dot loses it.
        let spaced = format!("{} b", "a".repeat(220));
        let cut = fit_length(&spaced, dir, Container::Mp4);
        assert!(!cut.ends_with([' ', '.']), "{cut:?}");
        // A folder that leaves no room still gives a name.
        let deep = PathBuf::from(format!(r"D:\{}", "п".repeat(300)));
        assert_eq!(fit_length("клип", &deep, Container::Mp4), "к");
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = Path::new(r"D:\out");
        let taken = [dir.join("клип.mp4"), dir.join("клип_2.mp4")];
        let path = output_path_base(dir, "клип", Container::Mp4, |p| {
            taken.contains(&p.to_path_buf())
        });
        assert_eq!(path, dir.join("клип_3.mp4"));
        let path = output_path_base(dir, "клип", Container::WebM, |p| {
            taken.contains(&p.to_path_buf())
        });
        assert_eq!(path, dir.join("клип.webm"), "another format, another file");
    }

    #[test]
    fn several_fragments_are_numbered() {
        let now = stamp();
        let src = Path::new(r"D:\матч.mkv");
        let names: Vec<String> = (1..=3)
            .map(|n| render_fragment("{name}_cut", src, (0.0, 1.0), (n, 3), &now).name)
            .collect();
        assert_eq!(names, ["матч_cut_1", "матч_cut_2", "матч_cut_3"]);
        // With {n} in the template it numbers them itself.
        let names: Vec<String> = (1..=2)
            .map(|n| render_fragment("{номер} {name}", src, (0.0, 1.0), (n, 2), &now).name)
            .collect();
        assert_eq!(names, ["1 матч", "2 матч"]);
        // One fragment: no number.
        assert_eq!(
            render_fragment("{name}_cut", src, (0.0, 1.0), (1, 1), &now).name,
            "матч_cut"
        );
        assert!(has_number_field("{n}") && has_number_field("{номер}"));
        assert!(!has_number_field("{name}"));
    }

    #[test]
    fn the_old_default_template_reads_the_same() {
        let now = stamp();
        let src = Path::new(r"D:\Lethal Company 2026-12-19.mp4");
        assert_eq!(
            render_name(crate::config::DEFAULT_NAME_TEMPLATE, src, 0.0, 1.0, &now),
            "Lethal Company 2026-12-19_cut"
        );
        assert_eq!(
            render_name("{имя}_cut", src, 0.0, 1.0, &now),
            "Lethal Company 2026-12-19_cut"
        );
    }

    #[test]
    fn only_a_file_chosen_to_be_replaced_is() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("клип.mp4");
        std::fs::write(&old, b"old").unwrap();
        let tmp = dir.path().join(".framecut-a.tmp");
        let (go, stop) = (CancelToken::new(), CancelToken::new());
        stop.cancel();
        let elsewhere = Path::new("no such folder/source.mp4");
        let finish = |bytes: &[u8], replace: &[PathBuf], source: &Path, cancel: &CancelToken| {
            std::fs::write(&tmp, bytes).unwrap();
            let place = Place {
                replace,
                source,
                cancel,
            };
            finish_main(&tmp, dir.path(), "клип", Container::Mp4, place)
        };
        let chosen = [old.clone()];
        // Stopped at the last moment: nothing has moved.
        assert!(finish(b"new", &chosen, elsewhere, &stop).is_err());
        assert!(finish(b"new", &[], elsewhere, &stop).is_err());
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        assert!(tmp.exists() && !dir.path().join("клип_2.mp4").exists());

        let made = finish(b"new", &chosen, elsewhere, &go).unwrap();
        assert_eq!(made, (old.clone(), None));
        assert_eq!(std::fs::read(&old).unwrap(), b"new");
        // Not chosen, or a file of another folder was: a number.
        let other = [dir.path().join("other").join("клип.mp4")];
        for (n, replace) in [(2, &[][..]), (3, &other[..])] {
            let (path, _) = finish(b"newer", replace, elsewhere, &go).unwrap();
            assert_eq!(path, dir.path().join(format!("клип_{n}.mp4")));
        }
        // The source stays even when chosen, however its path is written.
        let source = PathBuf::from(old.to_string_lossy().to_uppercase());
        let source = if cfg!(windows) { source } else { old.clone() };
        let (path, _) = finish(b"newer", &chosen, &source, &go).unwrap();
        assert_eq!(path, dir.path().join("клип_4.mp4"));
        assert_eq!(std::fs::read(&old).unwrap(), b"new");
    }

    /// A player has the old file open: the new one is not lost, and it is
    /// said.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_replaced_stays_beside_the_new_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("клип.mp4");
        std::fs::write(&old, b"old").unwrap();
        let tmp = dir.path().join(".framecut-a.tmp");
        std::fs::write(&tmp, b"new").unwrap();
        // Others may read it, not remove it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&old)
            .unwrap();
        let replace = [old.clone()];
        let place = Place {
            replace: &replace,
            source: Path::new("no such folder/source.mp4"),
            cancel: &CancelToken::new(),
        };
        let (path, warning) = finish_main(&tmp, dir.path(), "клип", Container::Mp4, place).unwrap();
        drop(held);
        assert_eq!(path, dir.path().join("клип_2.mp4"));
        assert!(warning.unwrap().contains("клип.mp4"));
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn replacing_goes_for_every_folder_asked_about() {
        let root = tempfile::tempdir().unwrap();
        let dirs = ["main", "copy 1", "copy 2"].map(|n| root.path().join(n));
        for d in &dirs {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("игра 1_cut.mkv"), b"old").unwrap();
        }
        let mut job = job_to(&dirs[0], dirs[1..].to_vec());
        // Nobody was asked about the last one.
        job.replace = dirs[..2].iter().map(|d| d.join("игра 1_cut.mkv")).collect();
        let tmp = temp_path(&dirs[0].join("игра 1_cut.mkv"));
        std::fs::write(&tmp, b"new").unwrap();
        let made = deliver(
            &tmp,
            &job,
            &dirs[0],
            &dirs[1..],
            Vec::new(),
            Container::Mkv,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(made.path, job.replace[0]);
        assert_eq!(made.copies[0].result, Ok(job.replace[1].clone()));
        assert_eq!(made.copies[1].result, Ok(dirs[2].join("игра 1_cut_2.mkv")));
        let now = dirs.map(|d| std::fs::read(d.join("игра 1_cut.mkv")).unwrap());
        assert_eq!(now, [b"new".to_vec(), b"new".to_vec(), b"old".to_vec()]);
    }

    #[test]
    fn output_names_never_collide() {
        let dir = Path::new("D:\\Нарезки");
        let input = Path::new("E:\\Записи\\матч 1.mkv");
        let taken = [dir.join("матч 1_cut.mp4"), dir.join("матч 1_cut_2.mp4")];
        let p = output_path(dir, input, Container::Mp4, |p| taken.iter().any(|t| t == p));
        assert_eq!(p, dir.join("матч 1_cut_3.mp4"));
        let p = output_path(dir, input, Container::Mkv, |_| false);
        assert_eq!(p, dir.join("матч 1_cut.mkv"));
        let taken = [dir.join("матч 1_10MB.mp4")];
        let p = output_path_named(dir, input, &size_suffix(10.0), Container::Mp4, |p| {
            taken.iter().any(|t| t == p)
        });
        assert_eq!(p, dir.join("матч 1_10MB_2.mp4"));
        assert_eq!(size_suffix(7.5), "_7.5MB");
        let tmp = temp_path(&p);
        assert!(tmp.extension().unwrap() == "tmp" && tmp.parent() == Some(dir));
    }

    #[test]
    fn explains_errors() {
        let log = "[warning] something\n[error] Error opening output file: No space left on device";
        let message = explain(log);
        assert!(message.starts_with("На диске закончилось место."));
        assert!(message.ends_with("No space left on device"));
        assert!(explain("").starts_with("FFmpeg завершился с ошибкой"));
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            let starts = |log: &str, key: &'static str| {
                let m = explain(log);
                assert!(m.starts_with(crate::i18n::t(key)), "{key}: {m}");
            };
            // A full disk in the middle of writing: av_interleaved_write_frame.
            starts(
                "[error] av_interleaved_write_frame(): No space left on device\n[error] Error writing trailer",
                "export.disk_full",
            );
            starts("[error] out.mp4: Permission denied", "export.no_access");
            starts(
                "[error] Error while opening encoder for output stream #0:0",
                "export.encoder_failed",
            );
            starts("[error] x.mp4: moov atom not found", "probe.unfinished_mp4");
            starts(
                "[error] Decoder (codec cinepak) not found for input stream #0:0",
                "export.unknown_codec",
            );
            starts(
                "[error] x.mkv: Invalid data found when processing input",
                "export.bad_source",
            );
            starts(
                "[error] E:\\a.mkv: No such file or directory",
                "export.source_gone",
            );
        });
    }

    #[test]
    fn a_selection_must_have_a_length_inside_the_file() {
        let frame = 1.0 / 60.0;
        assert_eq!(check_range(1.0, 5.0, 10.0, frame), Ok(()));
        assert_eq!(
            check_range(0.0, 10.0, 10.0, frame),
            Ok(()),
            "the whole file"
        );
        assert_eq!(
            check_range(9.0, 10.3, 10.0, frame),
            Ok(()),
            "streams that end a little apart"
        );
        assert_eq!(
            check_range(5.0, 5.0 + frame, 10.0, frame),
            Ok(()),
            "one frame"
        );
        // Both brackets on one place, the end before the start.
        assert_eq!(check_range(5.0, 5.0, 10.0, frame), Err(RangeProblem::Empty));
        assert_eq!(check_range(5.0, 4.0, 10.0, frame), Err(RangeProblem::Empty));
        assert_eq!(
            check_range(5.0, 5.0 + frame / 3.0, 10.0, frame),
            Err(RangeProblem::Empty)
        );
        // Longer than the file, or starting at its end.
        assert_eq!(
            check_range(0.0, 12.0, 10.0, frame),
            Err(RangeProblem::PastEnd)
        );
        assert_eq!(
            check_range(10.0, 11.0, 10.0, frame),
            Err(RangeProblem::PastEnd)
        );
        // Nonsense.
        assert_eq!(
            check_range(f64::NAN, 1.0, 10.0, frame),
            Err(RangeProblem::Invalid)
        );
        assert_eq!(
            check_range(0.0, f64::INFINITY, 10.0, frame),
            Err(RangeProblem::Invalid)
        );
        assert_eq!(
            check_range(0.0, 1.0, 0.0, frame),
            Err(RangeProblem::Invalid),
            "a file of no length"
        );
        assert_eq!(
            check_range(-5.0, 1.0, 10.0, frame),
            Err(RangeProblem::Invalid)
        );
        // No frame rate known: still a sensible answer.
        assert_eq!(check_range(1.0, 2.0, 10.0, 0.0), Ok(()));
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert!(
                explain_range(RangeProblem::PastEnd, 75.5).contains("01:15"),
                "{}",
                explain_range(RangeProblem::PastEnd, 75.5)
            );
            for p in [
                RangeProblem::Invalid,
                RangeProblem::Empty,
                RangeProblem::PastEnd,
            ] {
                assert!(
                    !explain_range(p, 1.0).contains("range."),
                    "{p:?} has a text"
                );
            }
        });
    }

    /// Writing the file again never moves the bar back.
    #[test]
    fn fit_to_size_progress_only_moves_forward() {
        let now = Instant::now();
        for two_pass in [true, false] {
            let mut spans = Vec::new();
            if two_pass {
                spans.push(Span {
                    offset: 0.0,
                    share: FIT_FIRST_SHARE,
                    pass: Pass::First,
                    started: now,
                });
            }
            spans.extend((0..=MAX_REENCODES).map(|n| fit_span(two_pass, n, now)));
            let mut end = 0.0;
            for s in &spans {
                assert!(
                    s.offset >= end - 1e-9,
                    "{two_pass}: {} after {end}",
                    s.offset
                );
                assert!(s.share > 0.0);
                end = s.offset + s.share;
            }
            assert!((end - 1.0).abs() < 1e-9, "{two_pass}: ends at {end}");
            assert_eq!(
                spans.iter().filter(|s| !s.last()).count(),
                usize::from(two_pass),
                "only the first pass writes nothing"
            );
        }
        assert_eq!(fit_span(true, 0, now).pass, Pass::Second);
        assert_eq!(fit_span(false, 0, now).pass, Pass::Only);
        assert_eq!(fit_span(true, 2, now).pass, Pass::Retry(2));
    }

    #[test]
    fn a_failure_removes_the_unfinished_file_or_says_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(".framecut-1-1.tmp");
        std::fs::write(&tmp, b"half").unwrap();
        let f = Failure::new("x".into(), None).discarding(&tmp);
        assert!(!tmp.exists() && f.leftover.is_none());
        // Nothing there: nothing to report either.
        let f = Failure::new("x".into(), None).discarding(&tmp);
        assert!(f.leftover.is_none());
    }

    #[test]
    fn threads_are_limited_for_inputs_encoders_and_x265() {
        let os = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let args = os(&[
            "-y",
            "-i",
            "a.mkv",
            "-i",
            "b.wav",
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=error",
            "out.mp4",
        ]);
        let got = limit_threads(&args, 4);
        assert_eq!(
            got,
            os(&[
                "-y",
                "-threads",
                "4",
                "-i",
                "a.mkv",
                "-threads",
                "4",
                "-i",
                "b.wav",
                "-c:v",
                "libx265",
                "-x265-params",
                "log-level=error:pools=4",
                "-threads",
                "4",
                "out.mp4",
            ])
        );
        // Without x265 only -threads is added.
        let got = limit_threads(&os(&["-i", "a.mp4", "-c", "copy", "out.mp4"]), 1);
        assert_eq!(
            got,
            os(&[
                "-threads", "1", "-i", "a.mp4", "-c", "copy", "-threads", "1", "out.mp4"
            ])
        );
    }

    #[test]
    fn resolutions_up_to_the_source_can_be_chosen() {
        let allowed = |w: u32, h: u32| -> Vec<u32> {
            resolution_choices(w, h)
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(s, _)| s)
                .collect()
        };
        assert_eq!(allowed(2560, 1440), [1440, 1080, 720, 480, 360]);
        assert_eq!(allowed(1920, 1080), [1080, 720, 480, 360]);
        assert_eq!(
            allowed(1080, 1920),
            [1080, 720, 480, 360],
            "portrait: by the shorter side"
        );
        assert_eq!(allowed(3840, 2160), [2160, 1440, 1080, 720, 480, 360]);
        assert_eq!(allowed(854, 480), [480, 360]);
        // The source's own size adds no scaling filter.
        let mut i = info(&[1]);
        i.video.width = 2560;
        i.video.height = 1440;
        let mut s = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        s.precise.short_side = Some(1440);
        let out = precise_out(&i, &s);
        assert!(!out.scaled);
        assert_eq!((out.width, out.height), (2560, 1440));
        s.precise.short_side = Some(1080);
        let out = precise_out(&i, &s);
        assert!(out.scaled);
        assert_eq!((out.width, out.height), (1920, 1080));
    }
}
