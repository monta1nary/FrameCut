//! Reading file information with `ffprobe`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::process::{self, CancelToken, Priority};
use crate::tools::FfTools;

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub path: PathBuf,
    /// Seconds.
    pub duration: f64,
    /// Timestamp of the beginning of the file. All times used by the application
    /// are relative to it, which is also how `ffmpeg -ss` counts.
    pub start_time: f64,
    pub video: VideoStream,
    pub audio: Vec<AudioStream>,
    /// Bytes of the whole file, when ffprobe reports it.
    pub size: Option<u64>,
    /// Average bitrate of the whole file, bit/s.
    pub bit_rate: Option<f64>,
    /// ffprobe's `format_name`: `matroska,webm`, `mov,mp4,m4a,3gp,3g2,mj2`, `avi`.
    pub format_name: String,
    /// The file states no length (an unfinished recording): `duration` was
    /// read from its packets, and the user is told.
    pub duration_from_packets: bool,
}

/// The container as people name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Mov,
    Mkv,
    WebM,
    Avi,
    Other,
}

impl Container {
    /// Names are not translated.
    pub fn label(self) -> &'static str {
        match self {
            Container::Mp4 => "MP4",
            Container::Mov => "MOV",
            Container::Mkv => "MKV",
            Container::WebM => "WebM",
            Container::Avi => "AVI",
            Container::Other => "",
        }
    }
}

/// How bright the picture is meant to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicRange {
    Sdr,
    /// `smpte2084`.
    HdrPq,
    /// `arib-std-b67`.
    HdrHlg,
}

/// Whether frames come at a steady rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    Constant,
    Variable,
}

impl MediaInfo {
    /// MP4, MKV and so on, from ffprobe's format and, where one format covers
    /// several (`mov,mp4,…`, `matroska,webm`), the file's extension.
    pub fn container(&self) -> Container {
        let ext = self
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let name = self.format_name.to_ascii_lowercase();
        if name.contains("matroska") || name.contains("webm") {
            if ext == "webm" {
                Container::WebM
            } else {
                Container::Mkv
            }
        } else if name.contains("mp4") || name.contains("mov") {
            if ext == "mov" || ext == "qt" {
                Container::Mov
            } else {
                Container::Mp4
            }
        } else if name == "avi" {
            Container::Avi
        } else {
            match ext.as_str() {
                "mp4" | "m4v" => Container::Mp4,
                "mov" => Container::Mov,
                "mkv" => Container::Mkv,
                "webm" => Container::WebM,
                "avi" => Container::Avi,
                _ => Container::Other,
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoStream {
    /// Absolute stream index inside the file.
    pub index: usize,
    pub codec: String,
    pub pix_fmt: String,
    pub width: u32,
    pub height: u32,
    /// Rotation applied on display, normalised to 0, 90, 180 or 270.
    pub rotation: u32,
    /// Sample (pixel) aspect ratio.
    pub sar: f64,
    pub average_fps: f64,
    pub nominal_fps: f64,
    /// Frames of reordering delay (B-frames): decoding times run this many
    /// frames ahead of presentation times.
    pub reorder_delay: u32,
    /// Average bitrate, bit/s, when the file states it (MP4 does, MKV often not).
    pub bit_rate: Option<f64>,
    /// `High`, `Main 10`; empty when not stated.
    pub profile: String,
    /// `bt709`, `smpte2084`, `arib-std-b67`; empty when not stated.
    pub color_transfer: String,
    /// Bits per sample as the stream states them, 0 when it does not.
    pub bits_per_raw_sample: u32,
    /// The frame rate as a fraction (30000/1001), the average one ffprobe
    /// states, else the nominal one; `None` when it states neither.
    pub frame_rate: Option<crate::timefmt::Rate>,
}

#[derive(Debug, Clone)]
pub struct AudioStream {
    pub index: usize,
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
    pub title: Option<String>,
    pub language: Option<String>,
    /// Average bitrate, bit/s, when the file states it.
    pub bit_rate: Option<f64>,
}

impl VideoStream {
    /// Size of the picture as it is shown: pixel aspect and rotation applied.
    pub fn display_size(&self) -> (u32, u32) {
        let width = (self.width as f64 * self.sar).round().max(1.0) as u32;
        if self.rotation % 180 == 90 {
            (self.height, width)
        } else {
            (width, self.height)
        }
    }

    pub fn fps(&self) -> f64 {
        if self.average_fps > 0.0 {
            self.average_fps
        } else if self.nominal_fps > 0.0 {
            self.nominal_fps
        } else {
            30.0
        }
    }

    pub fn frame_duration(&self) -> f64 {
        1.0 / self.fps()
    }

    /// The rate positions are counted in frames by: `None` for a variable
    /// frame rate (or none stated), which is shown in milliseconds.
    pub fn frame_grid(&self) -> Option<crate::timefmt::Rate> {
        self.frame_rate.filter(|_| !self.is_variable_fps())
    }

    pub fn is_variable_fps(&self) -> bool {
        self.average_fps > 0.0
            && self.nominal_fps > 0.0
            && (self.average_fps - self.nominal_fps).abs() / self.nominal_fps > 0.01
    }

    pub fn is_high_bit_depth(&self) -> bool {
        self.bit_depth() > 8
    }

    /// Bits per colour sample: from the pixel format (`yuv420p10le` is 10),
    /// else as the stream states it, else 8.
    pub fn bit_depth(&self) -> u32 {
        bit_depth_of(&self.pix_fmt)
            .or((self.bits_per_raw_sample > 0).then_some(self.bits_per_raw_sample))
            .unwrap_or(8)
    }

    /// SDR, or HDR by its transfer function.
    pub fn dynamic_range(&self) -> DynamicRange {
        match self.color_transfer.as_str() {
            "smpte2084" => DynamicRange::HdrPq,
            "arib-std-b67" => DynamicRange::HdrHlg,
            _ => DynamicRange::Sdr,
        }
    }

    /// Variable when the stated rate and the average differ by over 1 %;
    /// `None` when they agree: then only the frames themselves can tell
    /// (see [`pacing_of`]).
    pub fn stated_pacing(&self) -> Option<Pacing> {
        self.is_variable_fps().then_some(Pacing::Variable)
    }
}

/// The bits of a pixel format's samples: `yuv420p10le` 10, `p010le` 10,
/// `yuv444p12le` 12, `gray16le` 16, `rgb48le` 16, `yuv420p` 8. `None` for an
/// empty or unknown name.
pub fn bit_depth_of(pix_fmt: &str) -> Option<u32> {
    let f = pix_fmt.to_ascii_lowercase();
    if f.is_empty() {
        return None;
    }
    if f.starts_with("p010")
        || f.starts_with("p210")
        || f.starts_with("p410")
        || f.starts_with("y210")
        || f.starts_with("x2rgb10")
        || f.starts_with("x2bgr10")
    {
        return Some(10);
    }
    if f.starts_with("p012") || f.starts_with("y212") || f.starts_with("xv36") {
        return Some(12);
    }
    if f.starts_with("p016")
        || f.starts_with("p216")
        || f.starts_with("p416")
        || f.starts_with("rgb48")
        || f.starts_with("bgr48")
        || f.starts_with("rgba64")
        || f.starts_with("bgra64")
    {
        return Some(16);
    }
    // The number after the layout: yuv420p10le, gbrp12le, gray16be, yuva444p9le.
    let rest = f.trim_end_matches("le").trim_end_matches("be");
    let digits: String = rest
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let layout = &rest[..rest.len() - digits.len()];
    if !digits.is_empty() && (layout.ends_with('p') || layout.starts_with("gray")) {
        return digits.parse().ok().filter(|d| (8..=16).contains(d));
    }
    Some(8)
}

/// Whether frames at these presentation times (seconds, any order) come at a
/// steady rate. Timestamps rounded to a millisecond (MKV) still count as
/// steady; the rate is variable when over 5 % of the gaps between frames
/// stray from the usual gap by more than 5 % of it (at least 1.5 ms).
/// `None` with fewer than 10 frames.
pub fn pacing_of(times: &[f64]) -> Option<Pacing> {
    let mut sorted: Vec<f64> = times.iter().copied().filter(|t| t.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    sorted.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    if sorted.len() < 10 {
        return None;
    }
    let gaps: Vec<f64> = sorted.windows(2).map(|w| w[1] - w[0]).collect();
    let mut ordered = gaps.clone();
    ordered.sort_by(f64::total_cmp);
    let usual = ordered[ordered.len() / 2];
    if usual <= 0.0 {
        return None;
    }
    let slack = (usual * 0.05).max(0.0015);
    let off = gaps.iter().filter(|g| (**g - usual).abs() > slack).count();
    Some(if off as f64 > gaps.len() as f64 * 0.05 {
        Pacing::Variable
    } else {
        Pacing::Constant
    })
}

impl AudioStream {
    /// Name shown to the user; `ordinal` counts audio tracks from zero.
    pub fn label(&self, ordinal: usize) -> String {
        match (&self.title, &self.language) {
            (Some(title), _) => title.clone(),
            (None, Some(lang)) => crate::tr!("probe.track_lang", n = ordinal + 1, lang = lang),
            (None, None) => crate::tr!("probe.track", n = ordinal + 1),
        }
    }
}

#[derive(Deserialize, Default)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    #[serde(default)]
    format: RawFormat,
}

#[derive(Deserialize, Default)]
struct RawFormat {
    duration: Option<String>,
    start_time: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
    format_name: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawStream {
    index: usize,
    codec_type: Option<String>,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    sample_aspect_ratio: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    has_b_frames: Option<u32>,
    channels: Option<u32>,
    sample_rate: Option<String>,
    bit_rate: Option<String>,
    profile: Option<String>,
    color_transfer: Option<String>,
    bits_per_raw_sample: Option<String>,
    #[serde(default)]
    disposition: HashMap<String, i64>,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<RawSideData>,
}

#[derive(Deserialize)]
struct RawSideData {
    rotation: Option<f64>,
}

fn number(value: &Option<String>) -> Option<f64> {
    value
        .as_deref()?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

/// Parses `30000/1001` and `4:3` style fractions.
fn ratio(value: &Option<String>) -> Option<f64> {
    let (num, den) = value.as_deref()?.split_once(['/', ':'])?;
    let (num, den): (f64, f64) = (num.parse().ok()?, den.parse().ok()?);
    (num > 0.0 && den > 0.0).then_some(num / den)
}

fn tag<'a>(stream: &'a RawStream, name: &str) -> Option<&'a str> {
    stream
        .tags
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

/// Track names live in `title` (MKV), `name` (NVIDIA's recordings) or
/// `handler_name` (MP4), but muxers fill the latter with boilerplate such as
/// "SoundHandler" or NVIDIA's "SoundHandle".
fn track_title(stream: &RawStream) -> Option<String> {
    let generic = |name: &str| {
        let lower = name.to_ascii_lowercase();
        lower.contains("handle")
            || lower.contains("gpac")
            || lower == "und"
            || lower.starts_with("l-smash")
            || lower.starts_with("core media")
    };
    tag(stream, "title")
        .or_else(|| tag(stream, "name").filter(|name| !generic(name)))
        .or_else(|| tag(stream, "handler_name").filter(|name| !generic(name)))
        .map(str::to_owned)
}

/// The stream's own bitrate, or the one MKV muxers write into the `BPS` tag.
fn bit_rate(stream: &RawStream) -> Option<f64> {
    number(&stream.bit_rate)
        .or_else(|| tag(stream, "BPS")?.parse().ok())
        .or_else(|| tag(stream, "BPS-eng")?.parse().ok())
        .filter(|b: &f64| *b > 0.0)
}

fn rotation(stream: &RawStream) -> u32 {
    let degrees = stream
        .side_data_list
        .iter()
        .find_map(|side| side.rotation)
        .or_else(|| tag(stream, "rotate")?.parse().ok())
        .unwrap_or(0.0);
    ((degrees / 90.0).round() as i64 * 90).rem_euclid(360) as u32
}

/// The file states no length; see [`duration_from_packets`].
#[derive(Debug)]
struct NoDuration;

impl std::fmt::Display for NoDuration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::t("probe.no_duration"))
    }
}

impl std::error::Error for NoDuration {}

fn missing_duration(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NoDuration>().is_some()
}

/// Why ffprobe could not read a file, in words: an MP4 whose recording never
/// finished has no index at all and cannot be opened.
fn unreadable(stderr: &str) -> String {
    if stderr.to_ascii_lowercase().contains("moov atom not found") {
        crate::i18n::t("probe.unfinished_mp4").to_string()
    } else {
        crate::tr!("probe.unreadable", details = stderr.trim())
    }
}

/// Seconds from the first packet to the end of the last one, from ffprobe's
/// `pts_time,duration_time` lines (`N/A` where a value is unknown).
pub fn packets_span(csv: &str) -> Option<f64> {
    let (mut first, mut last) = (f64::INFINITY, f64::NEG_INFINITY);
    for line in csv.lines() {
        let mut fields = line
            .split(',')
            .map(|f| f.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
        let Some(Some(t)) = fields.next() else {
            continue;
        };
        let length = fields.next().flatten().unwrap_or(0.0).max(0.0);
        first = first.min(t);
        last = last.max(t + length);
    }
    (last > first).then_some(last - first)
}

/// The length of a file that states none, from the video packets' times:
/// every packet is read, so it takes a moment on a long recording.
fn duration_from_packets(tools: &FfTools, path: &Path, cancel: &CancelToken) -> Result<f64> {
    let mut command = process::command(&tools.ffprobe, Priority::Normal);
    command
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,duration_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path);
    let output =
        process::run(command, cancel).context(crate::tr!("error.start_tool", tool = "ffprobe"))?;
    packets_span(&String::from_utf8_lossy(&output.stdout))
        .context(crate::i18n::t("probe.no_duration"))
}

pub fn parse(json: &[u8], path: &Path) -> Result<MediaInfo> {
    parse_inner(json, path, None)
}

/// [`parse`] for a file that states no length: `duration` stands in.
fn parse_with_duration(json: &[u8], path: &Path, duration: f64) -> Result<MediaInfo> {
    parse_inner(json, path, Some(duration))
}

fn parse_inner(json: &[u8], path: &Path, fallback: Option<f64>) -> Result<MediaInfo> {
    let raw: RawProbe = serde_json::from_slice(json).context(crate::i18n::t("probe.bad_answer"))?;

    let video = raw.streams.iter().find(|s| {
        s.codec_type.as_deref() == Some("video")
            && s.disposition.get("attached_pic").copied().unwrap_or(0) == 0
    });
    let Some(video) = video else {
        bail!(crate::i18n::t("probe.no_video"));
    };
    let (Some(width @ 1..), Some(height @ 1..)) = (video.width, video.height) else {
        bail!(crate::i18n::t("probe.no_size"));
    };

    let duration = number(&raw.format.duration)
        .or_else(|| number(&video.duration))
        .filter(|d| *d > 0.0)
        .or(fallback)
        .ok_or(NoDuration)?;

    let audio = raw
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        // A stream ffmpeg cannot decode has no channel count.
        .filter(|s| s.channels.unwrap_or(0) > 0)
        .map(|s| AudioStream {
            index: s.index,
            codec: s.codec_name.clone().unwrap_or_default(),
            channels: s.channels.unwrap_or(2),
            sample_rate: number(&s.sample_rate).unwrap_or(48_000.0) as u32,
            title: track_title(s),
            language: tag(s, "language")
                .filter(|l| *l != "und")
                .map(str::to_owned),
            bit_rate: bit_rate(s),
        })
        .collect();

    Ok(MediaInfo {
        path: path.to_path_buf(),
        duration,
        start_time: number(&raw.format.start_time).unwrap_or(0.0),
        video: VideoStream {
            index: video.index,
            codec: video.codec_name.clone().unwrap_or_default(),
            pix_fmt: video.pix_fmt.clone().unwrap_or_default(),
            width,
            height,
            rotation: rotation(video),
            sar: ratio(&video.sample_aspect_ratio).unwrap_or(1.0),
            average_fps: ratio(&video.avg_frame_rate).unwrap_or(0.0),
            nominal_fps: ratio(&video.r_frame_rate).unwrap_or(0.0),
            reorder_delay: video.has_b_frames.unwrap_or(0),
            bit_rate: bit_rate(video),
            profile: video
                .profile
                .clone()
                .filter(|p| !p.is_empty())
                .unwrap_or_default(),
            color_transfer: video
                .color_transfer
                .clone()
                .filter(|c| c != "unknown")
                .unwrap_or_default(),
            bits_per_raw_sample: video
                .bits_per_raw_sample
                .as_deref()
                .and_then(|b| b.parse().ok())
                .unwrap_or(0),
            frame_rate: video
                .avg_frame_rate
                .as_deref()
                .and_then(crate::timefmt::rate_of)
                .or_else(|| {
                    video
                        .r_frame_rate
                        .as_deref()
                        .and_then(crate::timefmt::rate_of)
                }),
        },
        audio,
        size: number(&raw.format.size)
            .filter(|s| *s > 0.0)
            .map(|s| s as u64),
        bit_rate: number(&raw.format.bit_rate).filter(|b| *b > 0.0),
        format_name: raw.format.format_name.clone().unwrap_or_default(),
        duration_from_packets: false,
    })
}

/// What ffprobe is asked: the streams and the container as JSON, from the
/// first few megabytes and seconds of the file. Nothing that reads the whole
/// file (counting frames, listing packets or frames): that is done in the
/// background after the file is open, and only when the length is missing.
pub fn probe_args(path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = [
        "-v",
        "error",
        "-probesize",
        PROBE_BYTES,
        "-analyzeduration",
        PROBE_MICROSECONDS,
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]
    .map(Into::into)
    .to_vec();
    args.push(path.into());
    args
}

/// How much of the file ffprobe reads to tell its streams: 5 MB and 5 s,
/// ffmpeg's own defaults, written out so that they stay so.
const PROBE_BYTES: &str = "5000000";
const PROBE_MICROSECONDS: &str = "5000000";

pub fn probe(tools: &FfTools, path: &Path, cancel: &CancelToken) -> Result<MediaInfo> {
    let mut command = process::command(&tools.ffprobe, Priority::Normal);
    command.args(probe_args(path));
    crate::applog::info(format_args!("ffprobe: {}", process::describe(&command)));
    let output =
        process::run(command, cancel).context(crate::tr!("error.start_tool", tool = "ffprobe"))?;
    crate::applog::info(format_args!(
        "ffprobe: exit code {}",
        output.status.code().map_or("-".into(), |c| c.to_string())
    ));
    if !output.status.success() {
        bail!(unreadable(&output.stderr));
    }
    let info = match parse(&output.stdout, path) {
        Err(e) if missing_duration(&e) => {
            // An unfinished recording (OBS stopped by a crash, a full disk):
            // the container states no length. The packets still tell it.
            let duration = duration_from_packets(tools, path, cancel)?;
            crate::applog::warn(format_args!(
                "{}: no duration in the file, {duration:.3} s from its packets",
                path.display()
            ));
            let mut info = parse_with_duration(&output.stdout, path, duration)?;
            info.duration_from_packets = true;
            info
        }
        other => other?,
    };
    // A codec ffmpeg does not know has no name: nothing could show or cut it.
    if matches!(info.video.codec.as_str(), "" | "none" | "unknown") {
        bail!(crate::i18n::t("probe.unknown_codec"));
    }
    crate::applog::info(format_args!(
        "opened {}: {} {}x{} {:.3} s, {} audio track(s), {}",
        path.display(),
        info.video.codec,
        info.video.width,
        info.video.height,
        info.duration,
        info.audio.len(),
        info.format_name
    ));
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffprobe_is_asked_nothing_that_reads_the_whole_file() {
        let args: Vec<String> = probe_args(Path::new("a.mkv"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for wanted in ["-show_streams", "-show_format", "json"] {
            assert!(args.iter().any(|a| a == wanted), "{wanted}: {args:?}");
        }
        for slow in [
            "-count_frames",
            "-count_packets",
            "-show_frames",
            "-show_packets",
        ] {
            assert!(!args.iter().any(|a| a == slow), "{slow}: {args:?}");
        }
        let value = |flag: &str| {
            let at = args.iter().position(|a| a == flag).unwrap();
            args[at + 1].parse::<u64>().unwrap()
        };
        assert!(value("-probesize") <= 10_000_000);
        assert!(value("-analyzeduration") <= 10_000_000);
        assert_eq!(args.last().map(String::as_str), Some("a.mkv"));
    }

    const SAMPLE: &str = r#"{
      "streams": [
        {"index":0,"codec_type":"video","codec_name":"png","width":100,"height":100,
         "disposition":{"attached_pic":1}},
        {"index":1,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,
         "pix_fmt":"yuv420p10le",
         "sample_aspect_ratio":"1:1","avg_frame_rate":"30000/1001","r_frame_rate":"60/1",
         "side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]},
        {"index":2,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000",
         "bit_rate":"160000","tags":{"handler_name":"Игра"}},
        {"index":3,"codec_type":"audio","codec_name":"aac","channels":1,"sample_rate":"44100",
         "tags":{"handler_name":"SoundHandler","language":"und","BPS":"96000"}}
      ],
      "format": {"duration":"12.500000","start_time":"1.400000","size":"5000000","bit_rate":"3200000"}
    }"#;

    #[test]
    fn parses_streams_rotation_and_titles() {
        let info = parse(SAMPLE.as_bytes(), Path::new("x.mp4")).unwrap();
        assert_eq!(info.video.index, 1, "cover art must be skipped");
        assert_eq!(info.video.rotation, 270);
        assert_eq!(info.video.display_size(), (1080, 1920));
        assert!(info.video.is_variable_fps());
        assert!(info.video.is_high_bit_depth());
        assert!((info.start_time - 1.4).abs() < 1e-9);
        assert_eq!(info.audio.len(), 2);
        assert_eq!(info.audio[0].label(0), "Игра");
        assert_eq!(info.audio[1].label(1), "Дорожка 2");
        assert_eq!(info.audio[0].bit_rate, Some(160_000.0));
        assert_eq!(info.audio[1].bit_rate, Some(96_000.0), "MKV's BPS tag");
        assert_eq!(info.video.bit_rate, None);
        assert_eq!(
            (info.size, info.bit_rate),
            (Some(5_000_000), Some(3_200_000.0))
        );
    }

    /// NVIDIA App (ShadowPlay) recordings: the names are in `name`.
    #[test]
    fn reads_nvidia_track_names() {
        let json = r#"{"streams":[
            {"index":0,"codec_type":"video","width":1920,"height":1080,
             "tags":{"handler_name":"VideoHandle"}},
            {"index":1,"codec_type":"audio","channels":2,
             "tags":{"handler_name":"SoundHandle","name":"System sounds"}},
            {"index":2,"codec_type":"audio","channels":2,
             "tags":{"handler_name":"SoundHandle","name":"Microphone"}},
            {"index":3,"codec_type":"audio","channels":2,
             "tags":{"handler_name":"SoundHandle"}}],
            "format":{"duration":"70.34"}}"#;
        let info = parse(json.as_bytes(), Path::new("x.mp4")).unwrap();
        let labels: Vec<String> = info
            .audio
            .iter()
            .enumerate()
            .map(|(k, a)| a.label(k))
            .collect();
        assert_eq!(labels, ["System sounds", "Microphone", "Дорожка 3"]);
    }

    fn video_with(pix_fmt: &str, transfer: &str, raw_bits: &str) -> MediaInfo {
        let json = format!(
            r#"{{"streams":[{{"index":0,"codec_type":"video","codec_name":"hevc","profile":"Main 10",
               "width":3840,"height":2160,"pix_fmt":"{pix_fmt}","color_transfer":"{transfer}",
               "bits_per_raw_sample":"{raw_bits}","avg_frame_rate":"60/1","r_frame_rate":"60/1"}}],
               "format":{{"duration":"5.0","format_name":"matroska,webm"}}}}"#
        );
        parse(json.as_bytes(), Path::new("x.mkv")).unwrap()
    }

    #[test]
    fn hdr_and_bit_depth_come_from_the_metadata() {
        let pq = video_with("yuv420p10le", "smpte2084", "");
        assert_eq!(pq.video.dynamic_range(), DynamicRange::HdrPq);
        assert_eq!(pq.video.bit_depth(), 10);
        assert!(pq.video.is_high_bit_depth());
        assert_eq!(pq.video.profile, "Main 10");
        assert_eq!(pq.container(), Container::Mkv);
        let hlg = video_with("yuv420p10le", "arib-std-b67", "10");
        assert_eq!(hlg.video.dynamic_range(), DynamicRange::HdrHlg);
        let sdr = video_with("yuv420p", "bt709", "8");
        assert_eq!(sdr.video.dynamic_range(), DynamicRange::Sdr);
        assert_eq!(sdr.video.bit_depth(), 8);
        assert!(!sdr.video.is_high_bit_depth());
        // A pixel format ffprobe could not name: the stream's own figure.
        assert_eq!(video_with("", "", "12").video.bit_depth(), 12);
        for (fmt, bits) in [
            ("yuv420p", 8),
            ("nv12", 8),
            ("yuvj420p", 8),
            ("p010le", 10),
            ("yuv422p10be", 10),
            ("yuv444p12le", 12),
            ("gbrp10le", 10),
            ("gray16le", 16),
            ("rgb48le", 16),
            ("rgb24", 8),
        ] {
            assert_eq!(bit_depth_of(fmt), Some(bits), "{fmt}");
        }
        assert_eq!(bit_depth_of(""), None);
    }

    #[test]
    fn containers_are_named_by_format_and_extension() {
        let named = |format: &str, file: &str| {
            let json = format!(
                r#"{{"streams":[{{"index":0,"codec_type":"video","width":2,"height":2}}],
                   "format":{{"duration":"1","format_name":"{format}"}}}}"#
            );
            parse(json.as_bytes(), Path::new(file)).unwrap().container()
        };
        assert_eq!(named("mov,mp4,m4a,3gp,3g2,mj2", "a.mp4"), Container::Mp4);
        assert_eq!(named("mov,mp4,m4a,3gp,3g2,mj2", "a.MOV"), Container::Mov);
        assert_eq!(named("matroska,webm", "a.mkv"), Container::Mkv);
        assert_eq!(named("matroska,webm", "a.webm"), Container::WebM);
        assert_eq!(named("avi", "a.avi"), Container::Avi);
    }

    #[test]
    fn steady_and_unsteady_frames() {
        // 60 frames a second, in decoding order (B-frames move them about).
        let mut steady: Vec<f64> = (0..500).map(|k| k as f64 / 60.0).collect();
        steady.swap(3, 5);
        assert_eq!(pacing_of(&steady), Some(Pacing::Constant));
        // 23.976 fps in MKV's milliseconds: 41 and 42 ms in turn.
        let mkv: Vec<f64> = (0..500)
            .map(|k| (k as f64 * 1001.0 / 24000.0 * 1000.0).round() / 1000.0)
            .collect();
        assert_eq!(pacing_of(&mkv), Some(Pacing::Constant));
        // A phone's recording: the gaps wander between 28 and 40 ms.
        let mut t = 0.0;
        let phone: Vec<f64> = (0..500)
            .map(|k| {
                t += [0.028, 0.034, 0.040, 0.031, 0.036][k % 5];
                t
            })
            .collect();
        assert_eq!(pacing_of(&phone), Some(Pacing::Variable));
        // A screen recording that drops to half the rate when nothing moves.
        let mut t = 0.0;
        let screen: Vec<f64> = (0..500)
            .map(|k| {
                t += if (100..200).contains(&k) {
                    1.0 / 30.0
                } else {
                    1.0 / 60.0
                };
                t
            })
            .collect();
        assert_eq!(pacing_of(&screen), Some(Pacing::Variable));
        assert_eq!(pacing_of(&[0.0, 0.1, 0.2]), None, "too few to tell");
    }

    #[test]
    fn stated_rates_that_disagree_mean_variable() {
        let info = parse(SAMPLE.as_bytes(), Path::new("x.mp4")).unwrap();
        assert_eq!(info.video.stated_pacing(), Some(Pacing::Variable));
        let even = video_with("yuv420p", "", "");
        assert_eq!(
            even.video.stated_pacing(),
            None,
            "agreeing rates: the frames decide"
        );
    }

    #[test]
    fn rejects_audio_only_files() {
        let json = r#"{"streams":[{"index":0,"codec_type":"audio","channels":2}],
                       "format":{"duration":"1.0"}}"#;
        assert!(parse(json.as_bytes(), Path::new("x.mp3")).is_err());
    }

    /// VFR: a phone states 120 fps as its nominal rate and 29.97 on average.
    /// The average is what the timeline steps by.
    #[test]
    fn variable_frame_rate_steps_by_the_average() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,
            "avg_frame_rate":"30000/1001","r_frame_rate":"120/1"}],"format":{"duration":"10"}}"#;
        let info = parse(json.as_bytes(), Path::new("phone.mp4")).unwrap();
        assert!(
            (info.video.fps() - 29.97).abs() < 0.01,
            "{}",
            info.video.fps()
        );
        assert!(info.video.is_variable_fps());
        assert!((info.video.frame_duration() - 1001.0 / 30000.0).abs() < 1e-6);
        // Its rate is kept as a fraction, but there is no frame grid: such a
        // file is shown in milliseconds.
        assert_eq!(info.video.frame_rate, Some((30000, 1001)));
        assert_eq!(info.video.frame_grid(), None);
        // A constant 59.94: counted in frames of 60000/1001.
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,
            "avg_frame_rate":"60000/1001","r_frame_rate":"60000/1001"}],"format":{"duration":"10"}}"#;
        let info = parse(json.as_bytes(), Path::new("game.mp4")).unwrap();
        assert_eq!(info.video.frame_grid(), Some((60000, 1001)));
        // Neither rate known: 30, never a division by zero.
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":2,"height":2,
            "avg_frame_rate":"0/0","r_frame_rate":"0/0"}],"format":{"duration":"1"}}"#;
        let info = parse(json.as_bytes(), Path::new("x.mp4")).unwrap();
        assert!(info.video.fps() > 0.0 && info.video.frame_duration().is_finite());
        assert_eq!(info.video.frame_grid(), None);
    }

    #[test]
    fn none_one_or_three_audio_tracks() {
        let with = |tracks: usize| {
            let audio: String = (0..tracks)
                .map(|k| {
                    format!(
                        r#",{{"index":{},"codec_type":"audio","codec_name":"aac","channels":2}}"#,
                        k + 1
                    )
                })
                .collect();
            let json = format!(
                r#"{{"streams":[{{"index":0,"codec_type":"video","codec_name":"h264","width":2,"height":2}}{audio}],
                   "format":{{"duration":"1"}}}}"#
            );
            parse(json.as_bytes(), Path::new("x.mkv")).unwrap()
        };
        for n in [0, 1, 3] {
            let info = with(n);
            assert_eq!(info.audio.len(), n);
            let labels: Vec<String> = info
                .audio
                .iter()
                .enumerate()
                .map(|(k, a)| a.label(k))
                .collect();
            assert_eq!(labels.len(), n);
            assert!(info.audio.iter().map(|a| a.index).eq(1..=n), "{n}");
        }
        // A track ffmpeg cannot decode (no channels) is left out, not fatal.
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":2,"height":2},
            {"index":1,"codec_type":"audio","codec_name":"none"}],"format":{"duration":"1"}}"#;
        assert!(
            parse(json.as_bytes(), Path::new("x.mkv"))
                .unwrap()
                .audio
                .is_empty()
        );
    }

    /// An OBS recording cut short: no duration anywhere. The packets tell it.
    #[test]
    fn a_file_without_a_duration_is_measured_by_its_packets() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":2,"height":2}],
            "format":{"format_name":"matroska,webm"}}"#;
        let e = parse(json.as_bytes(), Path::new("obs.mkv")).unwrap_err();
        assert!(missing_duration(&e), "{e}");
        let info = parse_with_duration(json.as_bytes(), Path::new("obs.mkv"), 42.5).unwrap();
        assert_eq!(info.duration, 42.5);
        // Other errors are not mistaken for it.
        assert!(!missing_duration(
            &parse(b"{}", Path::new("x")).unwrap_err()
        ));

        // Decoding order, unknown durations, junk lines.
        let csv =
            "1.000000,0.033333\n0.966667,0.033333\n\n2.000000,N/A\nN/A,N/A\n1.966667,0.033333,\n";
        let span = packets_span(csv).unwrap();
        assert!((span - (2.0 - 0.966667)).abs() < 1e-6, "{span}");
        assert_eq!(packets_span(""), None);
        assert_eq!(packets_span("N/A,N/A\n"), None);
        assert_eq!(
            packets_span("5.0,N/A\n"),
            None,
            "one frame of unknown length is no duration"
        );
    }

    #[test]
    fn an_unfinished_mp4_is_named_so() {
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            let mp4 = unreadable(
                "[mov,mp4,m4a,3gp,3g2,mj2 @ 0000] moov atom not found\nx.mp4: Invalid data found when processing input",
            );
            assert_eq!(mp4, crate::i18n::t("probe.unfinished_mp4"));
            assert!(mp4.contains("MP4"), "{mp4}");
            let other = unreadable("x: Invalid data found when processing input");
            assert!(other.contains("Invalid data"), "{other}");
        });
    }
}
