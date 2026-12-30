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

mod args;
mod audio;
mod delivery;
mod ffmpeg;
mod fit;
mod formats;
mod names;
mod precise;
mod range;

pub use args::*;
pub use audio::*;
pub use delivery::*;
pub use ffmpeg::*;
pub use fit::*;
pub use formats::{
    GIF_BYTES_PER_PIXEL, GIF_LONG_SECS, GifFit, GifPlan, estimate_gif, estimate_webm, gif_fit,
    gif_plan, gif_refusal,
};
pub use names::*;
pub use precise::*;
pub use range::*;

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
