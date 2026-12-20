//! Decoding pictures and sound for the preview.

use std::ffi::OsString;
use std::io::Read;
use std::process::Stdio;

use anyhow::{Context, Result};

use crate::probe::{AudioStream, MediaInfo};
use crate::process::{self, CancelToken, Priority, Proc};
use crate::tools::FfTools;

#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    /// The frame shown at the requested time. Decodes from the previous keyframe.
    Exact,
    /// The first keyframe at or after the requested time; only keyframes are
    /// decoded, so it is much faster. Ask for a keyframe's own time minus a
    /// fraction of a millisecond to get exactly that keyframe.
    Keyframe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Exact,
    KeyframeAfter,
    /// Some keyframe shortly before the time: the fallback near the end of a file.
    /// ffmpeg backs off 3/23 s before seeking in files with B-frames, so this can
    /// be one keyframe earlier than expected.
    KeyframeBefore,
}

fn even(v: f64) -> u32 {
    ((v / 2.0).round() as u32 * 2).max(2)
}

/// The largest size that fits into `max` with the picture's display aspect ratio,
/// never larger than the picture itself. Both sides are even.
pub fn fit_size(info: &MediaInfo, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = info.video.display_size();
    let (w, h) = (w as f64, h as f64);
    let scale = (max_w as f64 / w).min(max_h as f64 / h).min(1.0);
    (even(w * scale), even(h * scale))
}

fn seconds(t: f64) -> String {
    format!("{:.6}", t.max(0.0))
}

/// Decoding on the video card: Direct3D 11 on Windows (every card with a
/// driver since Windows 8), whatever ffmpeg finds elsewhere. Should the card
/// not take the file, ffmpeg goes on on the processor.
#[cfg(windows)]
pub const HWACCEL: &str = "d3d11va";
#[cfg(not(windows))]
pub const HWACCEL: &str = "auto";

/// How a preview picture is brought down to its size. Lanczos with exact
/// rounding and the colour read at every pixel (not every other one) is the
/// sharpest; bicubic and fast bilinear cost less (Settings → «Качество
/// предпросмотра»). Bilinear made the picture soft and the colour edges smeared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Scaler {
    #[default]
    Lanczos,
    Bicubic,
    FastBilinear,
}

impl Scaler {
    /// The `flags` of ffmpeg's `scale` filter.
    pub fn flags(self) -> &'static str {
        match self {
            Self::Lanczos => "lanczos+accurate_rnd+full_chroma_int",
            Self::Bicubic => "bicubic",
            Self::FastBilinear => "fast_bilinear",
        }
    }
}

/// A preview picture's size and how it is scaled to it. A bare size is
/// scaled with [`Scaler::Lanczos`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Out {
    pub size: (u32, u32),
    pub scaler: Scaler,
}

impl From<(u32, u32)> for Out {
    fn from(size: (u32, u32)) -> Self {
        Self {
            size,
            scaler: Scaler::Lanczos,
        }
    }
}

/// The preview's scaling, straight to RGBA.
fn scale_filter(out: Out) -> String {
    let (w, h) = out.size;
    // Rotation is applied by ffmpeg before this, so the size is the display size.
    format!(
        "scale={w}:{h}:flags={},setsar=1,format=rgba",
        out.scaler.flags()
    )
}

/// Arguments for one picture at `t`.
pub fn frame_args(
    info: &MediaInfo,
    t: f64,
    seek: Seek,
    out: impl Into<Out>,
    hw: bool,
) -> Vec<OsString> {
    let mode = match seek {
        Seek::Exact => Mode::Exact,
        Seek::Keyframe => Mode::KeyframeAfter,
    };
    args_for(info, t, mode, out.into(), hw)
}

fn args_for(info: &MediaInfo, t: f64, mode: Mode, out: Out, hw: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-hide_banner", "-nostdin", "-v", "error"]
        .map(OsString::from)
        .to_vec();
    if hw {
        args.extend(["-hwaccel", HWACCEL].map(OsString::from));
    }
    match mode {
        Mode::Exact => {}
        // With the default accurate seek, frames before `t` are dropped.
        Mode::KeyframeAfter => args.extend(["-skip_frame", "nokey"].map(OsString::from)),
        Mode::KeyframeBefore => {
            args.extend(["-skip_frame", "nokey", "-noaccurate_seek"].map(OsString::from));
        }
    }
    args.extend(["-ss".into(), seconds(t).into(), "-i".into()]);
    args.push(info.path.clone().into_os_string());
    args.extend(
        [
            "-map".into(),
            format!("0:{}", info.video.index),
            "-frames:v".into(),
            "1".into(),
            "-an".into(),
            "-sn".into(),
            "-dn".into(),
            "-vf".into(),
            scale_filter(out),
            "-f".into(),
            "rawvideo".into(),
            "pipe:1".into(),
        ]
        .map(OsString::from),
    );
    args
}

fn run_frame(
    tools: &FfTools,
    info: &MediaInfo,
    t: f64,
    mode: Mode,
    out: Out,
    hw: bool,
    cancel: &CancelToken,
) -> Result<Option<Picture>> {
    let size = out.size;
    let mut command = process::command(&tools.ffmpeg, Priority::Normal);
    command.args(args_for(info, t, mode, out, hw));
    let output =
        process::run(command, cancel).context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
    let expected = size.0 as usize * size.1 as usize * 4;
    Ok((output.stdout.len() >= expected).then(|| Picture {
        width: size.0,
        height: size.1,
        rgba: output.stdout[..expected].to_vec(),
    }))
}

/// One picture at `t`. Past the last frame it falls back to earlier positions.
pub fn frame(
    tools: &FfTools,
    info: &MediaInfo,
    t: f64,
    seek: Seek,
    out: impl Into<Out>,
    hw: bool,
    cancel: &CancelToken,
) -> Result<Option<Picture>> {
    let out = out.into();
    let t = t.clamp(0.0, info.duration);
    let tries: &[f64] = match seek {
        Seek::Exact => &[0.0, 0.1, 0.5, 2.0],
        Seek::Keyframe => &[0.0],
    };
    let mode = match seek {
        Seek::Exact => Mode::Exact,
        Seek::Keyframe => Mode::KeyframeAfter,
    };
    for &back in tries {
        if back > 0.0 && t < back * 0.5 {
            break;
        }
        let picture = run_frame(tools, info, (t - back).max(0.0), mode, out, hw, cancel)?;
        if picture.is_some() {
            return Ok(picture);
        }
    }
    // Past the last frame, or after the last keyframe.
    run_frame(tools, info, t, Mode::KeyframeBefore, out, hw, cancel)
}

/// Exact pictures one after another: the first is the frame [`frame`] gives
/// for `t` with [`Seek::Exact`], each next one the frame after it. Stepping
/// forward through a file this way costs a decode of one frame per step
/// instead of a new ffmpeg each time: measured 52 ms against 427 ms a step on
/// 4K HEVC, 9 ms against 78 ms on 720p H.264. The process waits on its full
/// pipe between steps; dropping this ends it.
pub struct FramePipe {
    _proc: Proc,
    stdout: std::process::ChildStdout,
    pub size: (u32, u32),
}

impl FramePipe {
    pub fn spawn(
        tools: &FfTools,
        info: &MediaInfo,
        t: f64,
        out: impl Into<Out>,
        cancel: &CancelToken,
    ) -> Result<Self> {
        let out = out.into();
        let size = out.size;
        let mut args = args_for(info, t.clamp(0.0, info.duration), Mode::Exact, out, false);
        // One picture per frame of the file, none repeated or dropped.
        let frames = args
            .iter()
            .position(|a| a == "-frames:v")
            .context("no -frames:v")?;
        args.splice(
            frames..frames + 2,
            ["-fps_mode".into(), "passthrough".into()],
        );
        let mut command = process::command(&tools.ffmpeg, Priority::Normal);
        command
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut proc = Proc::spawn(command, cancel)
            .context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
        let stdout = proc.stdout.take().context("no stdout")?;
        Ok(Self {
            _proc: proc,
            stdout,
            size,
        })
    }

    /// The next picture; `None` at the end of the file or when stopped.
    pub fn next_picture(&mut self) -> Option<Picture> {
        let mut rgba = vec![0u8; self.size.0 as usize * self.size.1 as usize * 4];
        self.stdout.read_exact(&mut rgba).ok()?;
        Some(Picture {
            width: self.size.0,
            height: self.size.1,
            rgba,
        })
    }

    /// Skips `n` pictures. False when the file ended first.
    pub fn skip(&mut self, n: usize) -> bool {
        let mut buf = vec![0u8; self.size.0 as usize * self.size.1 as usize * 4];
        (0..n).all(|_| self.stdout.read_exact(&mut buf).is_ok())
    }
}

/// Input options that skip ffmpeg's look into the first seconds of the file
/// where the container's header already describes every stream (MP4, MOV,
/// Matroska) and ffprobe has told us what is inside. Saves 30-50 ms at every
/// playback start on files with several tracks.
fn quick_open(info: &MediaInfo) -> &'static [&'static str] {
    let ext = info
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm") {
        &["-probesize", "32768", "-analyzeduration", "0"]
    } else {
        &[]
    }
}

/// A stream of pictures at a constant rate, starting at a position.
pub struct VideoPipe {
    _proc: Proc,
    stdout: std::process::ChildStdout,
    pub size: (u32, u32),
    pub fps: f64,
    pub start: f64,
    next: u64,
    /// When the first bytes of a picture came out of ffmpeg: it had opened
    /// the file, sought and decoded up to the start.
    pub first_byte: Option<std::time::Instant>,
}

impl VideoPipe {
    pub fn spawn(
        tools: &FfTools,
        info: &MediaInfo,
        start: f64,
        out: impl Into<Out>,
        fps: f64,
        hw: bool,
        cancel: &CancelToken,
    ) -> Result<Self> {
        let out = out.into();
        let size = out.size;
        let mut command = process::command(&tools.ffmpeg, Priority::Normal);
        command.args(["-hide_banner", "-nostdin", "-v", "error"]);
        if hw {
            command.args(["-hwaccel", HWACCEL]);
        }
        command.args(quick_open(info));
        command
            .arg("-ss")
            .arg(seconds(start))
            .arg("-i")
            .arg(&info.path)
            .arg("-map")
            .arg(format!("0:{}", info.video.index))
            .args(["-an", "-sn", "-dn", "-vf"])
            .arg(format!("fps={fps:.6}:start_time=0,{}", scale_filter(out)))
            .args(["-f", "rawvideo", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut proc = Proc::spawn(command, cancel)
            .context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
        let stdout = proc.stdout.take().context("no stdout")?;
        Ok(Self {
            _proc: proc,
            stdout,
            size,
            fps,
            start,
            next: 0,
            first_byte: None,
        })
    }

    /// The next picture and its time, or `None` at the end.
    pub fn next_frame(&mut self) -> Option<(f64, Picture)> {
        let mut rgba = vec![0u8; self.size.0 as usize * self.size.1 as usize * 4];
        let mut filled = 0;
        if self.first_byte.is_none() {
            filled = loop {
                match self.stdout.read(&mut rgba) {
                    Ok(0) => return None,
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return None,
                }
            };
            self.first_byte = Some(std::time::Instant::now());
        }
        self.stdout.read_exact(&mut rgba[filled..]).ok()?;
        let time = self.start + self.next as f64 / self.fps;
        self.next += 1;
        Some((
            time,
            Picture {
                width: self.size.0,
                height: self.size.1,
                rgba,
            },
        ))
    }
}

/// Filters that turn one audio track into stereo at `rate`. Gaps and a late start
/// are filled with silence so all tracks stay aligned. A mono track is copied to
/// both channels at full level; ffmpeg's own upmix would make it 3 dB quieter.
pub fn stereo_chain(track: &AudioStream, rate: u32, sample_fmt: &str) -> String {
    let upmix = if track.channels == 1 {
        "pan=stereo|c0=c0|c1=c0,"
    } else {
        ""
    };
    format!(
        "[0:{}]{upmix}aresample=async=1:first_pts=0,\
         aformat=sample_fmts={sample_fmt}:sample_rates={rate}:channel_layouts=stereo",
        track.index
    )
}

/// A filter graph that brings every audio track to stereo and merges them into one
/// stream with two channels per track, in track order.
pub fn merge_tracks_graph(info: &MediaInfo, rate: u32, sample_fmt: &str) -> Option<String> {
    let n = info.audio.len();
    if n == 0 {
        return None;
    }
    let mut graph: Vec<String> = info
        .audio
        .iter()
        .enumerate()
        .map(|(k, track)| {
            let label = if n == 1 {
                "aout".to_string()
            } else {
                format!("t{k}")
            };
            format!("{},apad[{label}]", stereo_chain(track, rate, sample_fmt))
        })
        .collect();
    if n > 1 {
        let inputs: String = (0..n).map(|k| format!("[t{k}]")).collect();
        graph.push(format!("{inputs}amerge=inputs={n}[aout]"));
    }
    Some(graph.join(";"))
}

/// [`merge_tracks_graph`] played `tempo` times as fast, at the same pitch
/// (a chain of atempo filters; 1 leaves the graph as it is).
pub fn tempo_graph(graph: String, tempo: f64) -> String {
    if (tempo - 1.0).abs() < 1e-9 {
        return graph;
    }
    let body = graph.strip_suffix("[aout]").unwrap_or(&graph);
    // One atempo takes 0.5–2: slower or faster is a chain, the pitch kept.
    let chain = crate::speed::atempo_filter(tempo);
    format!("{body}[pre];[pre]{chain}[aout]")
}

/// Interleaved 32-bit float stereo of every track (`2 * tracks` channels) from `start`.
pub struct AudioPipe {
    _proc: Proc,
    stdout: std::process::ChildStdout,
    pub tracks: usize,
    pub rate: u32,
}

impl AudioPipe {
    pub fn spawn(
        tools: &FfTools,
        info: &MediaInfo,
        start: f64,
        rate: u32,
        cancel: &CancelToken,
    ) -> Result<Option<Self>> {
        Self::spawn_at_tempo(tools, info, start, rate, 1.0, cancel)
    }

    /// [`Self::spawn`], the sound `tempo` times as fast (playback at 0.5× or 2×).
    pub fn spawn_at_tempo(
        tools: &FfTools,
        info: &MediaInfo,
        start: f64,
        rate: u32,
        tempo: f64,
        cancel: &CancelToken,
    ) -> Result<Option<Self>> {
        let Some(graph) = merge_tracks_graph(info, rate, "flt") else {
            return Ok(None);
        };
        let graph = tempo_graph(graph, tempo);
        let mut command = process::command(&tools.ffmpeg, Priority::Normal);
        command
            .args(["-hide_banner", "-nostdin", "-v", "error"])
            .args(quick_open(info))
            .arg("-ss")
            .arg(seconds(start))
            .arg("-i")
            .arg(&info.path)
            .arg("-filter_complex")
            .arg(graph)
            .args(["-map", "[aout]", "-t"])
            .arg(seconds((info.duration - start + 0.5) / tempo))
            .args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut proc = Proc::spawn(command, cancel)
            .context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
        let stdout = proc.stdout.take().context("no stdout")?;
        Ok(Some(Self {
            _proc: proc,
            stdout,
            tracks: info.audio.len(),
            rate,
        }))
    }

    /// Appends whole frames to `out`; returns false at the end of the stream.
    pub fn read_into(&mut self, out: &mut Vec<f32>, max_frames: usize) -> bool {
        let frame_bytes = self.tracks * 2 * 4;
        let mut bytes = vec![0u8; max_frames * frame_bytes];
        let mut filled = 0;
        while filled < frame_bytes || filled % frame_bytes != 0 {
            match self.stdout.read(&mut bytes[filled..]) {
                Ok(0) | Err(_) => {
                    let whole = filled - filled % frame_bytes;
                    push_f32(&bytes[..whole], out);
                    return false;
                }
                Ok(n) => filled += n,
            }
        }
        push_f32(&bytes[..filled], out);
        true
    }
}

fn push_f32(bytes: &[u8], out: &mut Vec<f32>) {
    out.extend(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b)),
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::probe::VideoStream;

    pub(crate) fn info(audio_indexes: &[usize]) -> MediaInfo {
        MediaInfo {
            path: "C:\\Видео\\игра 1.mkv".into(),
            duration: 100.0,
            start_time: 0.0,
            video: VideoStream {
                index: 0,
                codec: "h264".into(),
                pix_fmt: "yuv420p".into(),
                width: 1920,
                height: 1080,
                rotation: 0,
                sar: 1.0,
                average_fps: 60.0,
                nominal_fps: 60.0,
                reorder_delay: 2,
                bit_rate: Some(8_000_000.0),
                profile: "High".into(),
                color_transfer: String::new(),
                bits_per_raw_sample: 8,
                frame_rate: Some((60, 1)),
            },
            audio: audio_indexes
                .iter()
                .map(|&index| AudioStream {
                    index,
                    codec: "aac".into(),
                    channels: 2,
                    sample_rate: 48000,
                    title: None,
                    language: None,
                    bit_rate: Some(160_000.0),
                })
                .collect(),
            size: Some(110_000_000),
            bit_rate: Some(8_800_000.0),
            format_name: "matroska,webm".into(),
            duration_from_packets: false,
        }
    }

    #[test]
    fn fits_without_upscaling() {
        let mut i = info(&[]);
        assert_eq!(fit_size(&i, 1280, 1280), (1280, 720));
        assert_eq!(fit_size(&i, 4000, 4000), (1920, 1080));
        i.video.rotation = 90;
        assert_eq!(fit_size(&i, 1280, 720), (406, 720));
    }

    #[test]
    fn merge_graph_keeps_track_order() {
        assert_eq!(merge_tracks_graph(&info(&[]), 48000, "flt"), None);
        let one = merge_tracks_graph(&info(&[1]), 48000, "flt").unwrap();
        assert!(one.starts_with("[0:1]") && one.ends_with("[aout]") && !one.contains("amerge"));
        let mut two_tracks = info(&[1, 2]);
        two_tracks.audio[1].channels = 1;
        let two = merge_tracks_graph(&two_tracks, 44100, "s16").unwrap();
        assert!(two.contains("[0:1]aresample") && two.contains("[0:2]pan=stereo|c0=c0|c1=c0,"));
        assert!(two.contains("sample_rates=44100:channel_layouts=stereo"));
        assert!(two.ends_with("[t0][t1]amerge=inputs=2[aout]"));
        // Faster or slower: atempo after the merge, the output still [aout].
        let fast = tempo_graph(two.clone(), 2.0);
        assert!(
            fast.ends_with("amerge=inputs=2[pre];[pre]atempo=2.0000[aout]"),
            "{fast}"
        );
        assert_eq!(fast.matches("[aout]").count(), 1);
        assert_eq!(tempo_graph(two.clone(), 1.0), two);
        assert!(tempo_graph(one.clone(), 0.5).ends_with("apad[pre];[pre]atempo=0.5000[aout]"));
    }

    #[test]
    fn keyframe_seek_skips_non_key_frames() {
        let args = frame_args(&info(&[]), 5.0, Seek::Keyframe, (320, 180), false);
        let args: Vec<_> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            !args.contains(&"-noaccurate_seek".to_string()),
            "frames before 5 s are dropped"
        );
        let ss = args.iter().position(|a| a == "-ss").unwrap();
        let skip = args.iter().position(|a| a == "-skip_frame").unwrap();
        let input = args.iter().position(|a| a == "-i").unwrap();
        assert!(
            skip < ss && ss < input,
            "decoder options go before the input"
        );
        assert_eq!(args[input + 1], "C:\\Видео\\игра 1.mkv");
    }
}
