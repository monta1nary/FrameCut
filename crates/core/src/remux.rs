//! «Конвертировать в MP4»: the same video and sound put into an MP4 without
//! encoding the picture again. Seconds, even for an hour of video.
//!
//! The video is copied as it is (HEVC gets the `hvc1` tag that Apple's players
//! and browsers look for), and so is every audio track MP4 players handle. A
//! track they do not (Opus, FLAC, PCM…) is encoded to AAC when the setting
//! asks for it, the picture still untouched. Subtitles and attachments stay
//! behind: MP4 does not carry Matroska's.
//!
//! The file is written under a temporary name next to the source and renamed
//! when complete, never over an existing file: `clip.mp4`, else `clip_1.mp4`…

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use crate::export::{self, Span, Stage};
use crate::probe::MediaInfo;
use crate::process::{self, CancelToken};
use crate::tools::FfTools;

/// Bitrate of the AAC that replaces an incompatible track, kbit/s.
pub const AAC_KBPS: u32 = 192;

/// Sound every MP4 player plays as it is.
const PLAYABLE_AUDIO: &[&str] = &["aac", "mp3"];

/// What a conversion does with each stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The video stream's index in the source.
    pub video: usize,
    /// HEVC: tagged `hvc1`.
    pub hevc: bool,
    /// Each audio track's index in the source, and whether it is encoded to AAC.
    pub audio: Vec<(usize, bool)>,
}

impl Plan {
    /// Some track is encoded to AAC.
    pub fn converts_audio(&self) -> bool {
        self.audio.iter().any(|(_, aac)| *aac)
    }
}

/// Why a file cannot be put into an MP4 as it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// MP4 cannot hold this video codec: only encoding helps («Точный»).
    Video(String),
    /// A track MP4 cannot hold, and the setting says not to encode it.
    Audio(String),
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Refusal::Video(codec) => {
                crate::tr!("remux.video_unsupported", codec = codec_label(codec))
            }
            Refusal::Audio(codec) => {
                crate::tr!("remux.audio_unsupported", codec = codec_label(codec))
            }
        }
    }
}

/// `h264` → `H.264`: codec names as people write them. Never translated.
pub fn codec_label(codec: &str) -> String {
    match codec {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "av1" => "AV1".into(),
        "vp9" => "VP9".into(),
        "vp8" => "VP8".into(),
        "mpeg4" => "MPEG-4".into(),
        "mpeg2video" => "MPEG-2".into(),
        "prores" => "ProRes".into(),
        "aac" => "AAC".into(),
        "mp3" => "MP3".into(),
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "flac" => "FLAC".into(),
        "alac" => "ALAC".into(),
        "ac3" => "AC-3".into(),
        "eac3" => "E-AC-3".into(),
        "dts" => "DTS".into(),
        "truehd" => "TrueHD".into(),
        c if c.starts_with("pcm_") => "PCM".into(),
        "" => "?".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// What converting `info` does. `to_aac`: a track MP4 players do not play is
/// encoded to AAC (otherwise copied, when MP4 can hold it at all).
pub fn plan(info: &MediaInfo, to_aac: bool) -> Result<Plan, Refusal> {
    let video = &info.video;
    if !export::MP4_VIDEO.contains(&video.codec.as_str()) {
        return Err(Refusal::Video(video.codec.clone()));
    }
    let mut audio = Vec::with_capacity(info.audio.len());
    for track in &info.audio {
        let codec = track.codec.as_str();
        let aac = if PLAYABLE_AUDIO.contains(&codec) {
            false
        } else if to_aac {
            true
        } else if export::MP4_AUDIO.contains(&codec) {
            false
        } else {
            return Err(Refusal::Audio(track.codec.clone()));
        };
        audio.push((track.index, aac));
    }
    Ok(Plan {
        video: video.index,
        hevc: video.codec == "hevc",
        audio,
    })
}

/// The ffmpeg arguments that write `plan` of `input` to `output`.
pub fn args(input: &Path, plan: &Plan, output: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    push(&[
        "-hide_banner",
        "-nostdin",
        "-n",
        "-loglevel",
        "level+warning",
    ]);
    push(&crate::export::PROGRESS_ARGS);
    push(&["-i"]);
    a.push(input.as_os_str().to_owned());
    let mut push = |items: &[String]| a.extend(items.iter().map(OsString::from));
    // Only the picture and the sound: no subtitles, attachments or data.
    push(&["-map".into(), format!("0:{}", plan.video)]);
    for (index, _) in &plan.audio {
        push(&["-map".into(), format!("0:{index}")]);
    }
    push(&["-c".into(), "copy".into()]);
    for (k, (_, aac)) in plan.audio.iter().enumerate() {
        if *aac {
            push(&[
                format!("-c:a:{k}"),
                "aac".into(),
                format!("-b:a:{k}"),
                format!("{AAC_KBPS}k"),
            ]);
        }
    }
    if plan.hevc {
        push(&["-tag:v".into(), "hvc1".into()]);
    }
    push(&[
        "-movflags".into(),
        "+faststart".into(),
        "-f".into(),
        "mp4".into(),
    ]);
    a.push(output.as_os_str().to_owned());
    a
}

/// `clip.mp4` next to the source, else `clip_1.mp4`, `clip_2.mp4`…: never a
/// file that exists.
pub fn target(source: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let dir = source.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into());
    (0..)
        .map(|n| {
            let suffix = if n == 0 {
                String::new()
            } else {
                format!("_{n}")
            };
            dir.join(format!("{stem}{suffix}.mp4"))
        })
        .find(|p| !exists(p))
        .expect("an unused name always exists")
}

/// A finished conversion.
#[derive(Debug, Clone)]
pub struct Done {
    pub path: PathBuf,
    pub size: u64,
    /// How long it took.
    pub seconds: f64,
    /// Some track was encoded to AAC.
    pub audio_converted: bool,
    pub log: PathBuf,
    /// The result is not as long as the source (see `export::check_duration`).
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub message: String,
    pub log: Option<PathBuf>,
    pub cancelled: bool,
    /// Only encoding helps: the window offers «Точный».
    pub needs_encoding: bool,
}

impl Failure {
    fn new(message: String, log: Option<PathBuf>) -> Self {
        Self {
            message,
            log,
            cancelled: false,
            needs_encoding: false,
        }
    }

    fn cancelled() -> Self {
        Self {
            message: crate::i18n::t("export.cancelled").into(),
            log: None,
            cancelled: true,
            needs_encoding: false,
        }
    }
}

/// What ffmpeg says when the container cannot hold a stream.
fn container_refused(log: &str) -> bool {
    let lower = log.to_lowercase();
    [
        "not currently supported in container",
        "could not find tag for codec",
        "codec not currently supported",
    ]
    .iter()
    .any(|n| lower.contains(n))
}

/// Converts `info`'s file, reporting the share done. On failure or
/// cancelling the unfinished file is removed.
pub fn run(
    tools: &FfTools,
    info: &MediaInfo,
    to_aac: bool,
    log_dir: &Path,
    cancel: &CancelToken,
    mut on_progress: impl FnMut(f64),
) -> Result<Done, Failure> {
    let started = Instant::now();
    let plan = plan(info, to_aac).map_err(|r| Failure {
        needs_encoding: matches!(r, Refusal::Video(_)),
        ..Failure::new(r.message(), None)
    })?;
    let source = &info.path;
    let dir = source.parent().map(Path::to_path_buf).unwrap_or_default();
    if let Err(reason) = export::check_writable(&dir) {
        return Err(Failure::new(
            crate::tr!(
                "export.save_into_failed",
                folder = dir.display(),
                error = reason
            ),
            None,
        ));
    }
    let size = std::fs::metadata(source).map_or(0, |m| m.len());
    if let Some(message) = process::free_space(&dir).and_then(|free| {
        export::space_shortage(&export::drive_name(&dir), export::space_needed(size), free)
    }) {
        return Err(Failure::new(message, None));
    }
    let _ = std::fs::create_dir_all(log_dir);
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let log = log_dir.join(format!("remux-{stamp}.log"));
    let tmp = export::temp_path(&target(source, Path::exists));
    let discard = |failure: Failure| {
        process::remove_file_patiently(&tmp);
        failure
    };
    let mut progress = |stage: Stage| match stage {
        Stage::Encoding { fraction, .. } => on_progress(fraction),
        Stage::Finishing => on_progress(1.0),
        _ => {}
    };
    let attempt = export::run_ffmpeg(
        tools,
        &args(source, &plan, &tmp),
        info.duration,
        &log,
        None,
        Span::whole(started),
        cancel,
        &mut progress,
    );
    if cancel.is_cancelled() {
        return Err(discard(Failure::cancelled()));
    }
    let attempt = match attempt {
        Ok(a) => a,
        Err(e) => {
            return Err(discard(Failure::new(
                crate::tr!("export.ffmpeg_start", error = e),
                Some(log),
            )));
        }
    };
    let produced = std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0);
    if !attempt.ok || !produced {
        // The table let it through, the muxer did not: say so, and what helps.
        if container_refused(&attempt.log_text) {
            return Err(discard(Failure {
                needs_encoding: true,
                ..Failure::new(
                    crate::tr!(
                        "remux.video_unsupported",
                        codec = codec_label(&info.video.codec)
                    ),
                    Some(log),
                )
            }));
        }
        return Err(discard(Failure::new(
            export::explain(&attempt.log_text),
            Some(log),
        )));
    }
    // Renamed when complete; someone may have taken the name meanwhile.
    let mut path = target(source, Path::exists);
    loop {
        match process::retry_while_busy(export::RELEASE_PATIENCE, || {
            process::rename_no_replace(&tmp, &path)
        }) {
            Ok(()) => break,
            Err(_) if path.exists() => path = target(source, Path::exists),
            Err(e) if process::is_busy(&e) => {
                return Err(discard(Failure::new(
                    crate::i18n::t("export.file_busy").into(),
                    Some(log),
                )));
            }
            Err(e) => {
                return Err(discard(Failure::new(
                    crate::tr!("export.save_failed", error = e),
                    Some(log),
                )));
            }
        }
    }
    let warning = export::check_duration(tools, &path, info.duration, info.video.frame_duration());
    Ok(Done {
        size: std::fs::metadata(&path).map_or(0, |m| m.len()),
        path,
        seconds: started.elapsed().as_secs_f64(),
        audio_converted: plan.converts_audio(),
        log,
        warning,
    })
}

/// Files the program offers to convert: video containers that are not MP4.
pub fn offered_for(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    REMUX_EXTENSIONS.contains(&ext.as_str())
}

/// The types whose Explorer menu has «Конвертировать в MP4».
pub const REMUX_EXTENSIONS: [&str; 4] = ["mkv", "mov", "webm", "avi"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::info;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn has(args: &[String], pair: [&str; 2]) -> bool {
        args.windows(2).any(|w| w[0] == pair[0] && w[1] == pair[1])
    }

    #[test]
    fn opus_and_flac_become_aac_and_aac_is_copied() {
        let mut i = info(&[1, 2, 3]);
        i.audio[0].codec = "aac".into();
        i.audio[1].codec = "opus".into();
        i.audio[2].codec = "flac".into();
        let p = plan(&i, true).unwrap();
        assert_eq!(p.audio, vec![(1, false), (2, true), (3, true)]);
        assert!(p.converts_audio());
        let a = strings(&args(Path::new("in.mkv"), &p, Path::new("out.tmp")));
        assert!(has(&a, ["-c", "copy"]), "{a:?}");
        // Copying the video: never a video encoder.
        assert!(
            !a.iter().any(|x| x.contains("264")
                || x.contains("265")
                || x.contains("nvenc")
                || x.contains("av1")
                || x == "-c:v"),
            "{a:?}"
        );
        assert!(
            has(&a, ["-c:a:1", "aac"]) && has(&a, ["-b:a:1", "192k"]),
            "{a:?}"
        );
        assert!(has(&a, ["-c:a:2", "aac"]), "{a:?}");
        assert!(
            !a.iter().any(|x| x == "-c:a:0"),
            "AAC stays as it is: {a:?}"
        );
        // Every track is its own stream, in order.
        let maps: Vec<&String> = a
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| &w[1])
            .collect();
        assert_eq!(maps, ["0:0", "0:1", "0:2", "0:3"]);
    }

    #[test]
    fn without_the_setting_compatible_tracks_are_copied_and_others_refused() {
        let mut i = info(&[1, 2]);
        i.audio[0].codec = "opus".into();
        i.audio[1].codec = "mp3".into();
        let p = plan(&i, false).unwrap();
        assert!(!p.converts_audio());
        i.audio[1].codec = "pcm_s16le".into();
        assert_eq!(plan(&i, false), Err(Refusal::Audio("pcm_s16le".into())));
        assert!(plan(&i, true).unwrap().converts_audio());
    }

    #[test]
    fn hevc_is_tagged_hvc1() {
        let mut i = info(&[1]);
        i.video.codec = "hevc".into();
        let a = strings(&args(
            Path::new("in.mkv"),
            &plan(&i, true).unwrap(),
            Path::new("o"),
        ));
        assert!(has(&a, ["-tag:v", "hvc1"]), "{a:?}");
        i.video.codec = "h264".into();
        let a = strings(&args(
            Path::new("in.mkv"),
            &plan(&i, true).unwrap(),
            Path::new("o"),
        ));
        assert!(!a.iter().any(|x| x == "hvc1"));
    }

    #[test]
    fn no_subtitles_attachments_or_data_and_a_quick_start() {
        let i = info(&[1]);
        let a = strings(&args(
            Path::new("in.mkv"),
            &plan(&i, true).unwrap(),
            Path::new("o"),
        ));
        // Streams are named one by one: nothing is mapped wholesale.
        assert!(
            !a.iter()
                .any(|x| x == "0" || x == "0:s" || x == "0:t" || x == "0:d" || x == "0:s?"),
            "{a:?}"
        );
        assert!(has(&a, ["-movflags", "+faststart"]) && has(&a, ["-f", "mp4"]));
        assert_eq!(a.last().map(String::as_str), Some("o"));
        assert!(a.iter().any(|x| x == "-n"), "never overwrite");
    }

    #[test]
    fn video_mp4_cannot_hold_needs_encoding() {
        let mut i = info(&[1]);
        i.video.codec = "prores".into();
        let refusal = plan(&i, true).unwrap_err();
        assert_eq!(refusal, Refusal::Video("prores".into()));
        assert!(refusal.message().contains("ProRes"));
        for ok in ["h264", "hevc", "av1", "vp9"] {
            i.video.codec = ok.into();
            assert!(plan(&i, true).is_ok(), "{ok}");
        }
        assert!(container_refused(
            "[mp4 @ 0] Could not find tag for codec vp8 in stream #0"
        ));
        assert!(!container_refused(
            "Invalid data found when processing input"
        ));
    }

    #[test]
    fn names_never_take_an_existing_file() {
        let src = Path::new(r"D:\Видео\клип.mkv");
        assert_eq!(target(src, |_| false), Path::new(r"D:\Видео\клип.mp4"));
        let taken = [
            PathBuf::from(r"D:\Видео\клип.mp4"),
            PathBuf::from(r"D:\Видео\клип_1.mp4"),
        ];
        assert_eq!(
            target(src, |p| taken.iter().any(|t| t == p)),
            Path::new(r"D:\Видео\клип_2.mp4")
        );
        assert!(offered_for(Path::new("a.MKV")) && offered_for(Path::new("b.webm")));
        assert!(!offered_for(Path::new("a.mp4")));
    }
}
