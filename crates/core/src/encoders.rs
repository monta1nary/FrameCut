//! Video encoders for the precise and fit-to-size modes, checking which ones
//! really work, and remembering it: the check runs once per ffmpeg build and
//! NVIDIA driver (and again on request), and an encoder that failed an
//! export is not picked by «Авто» again.
//!
//! What the ffmpeg build has comes from `ffmpeg -encoders` and `-hwaccels`;
//! whether a video card encoder works, from encoding a few frames with it
//! (NVENC: first with the full set of options, then with the basic one).
//! AV1 on the processor is SVT-AV1, else libaom (very slow).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{EncoderChoice, GpuQuality, VideoCodec};
use crate::nvidia::{self, Complaint, DriverInfo, ProblemKind};
use crate::process::{self, CancelToken, Priority};
use crate::tools::FfTools;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Encoder {
    Cpu,
    Nvenc,
    Qsv,
    Amf,
}

impl Encoder {
    pub const HARDWARE: [Encoder; 3] = [Encoder::Nvenc, Encoder::Qsv, Encoder::Amf];

    /// The encoder's name in ffmpeg. AV1 on the processor: SVT-AV1 (see
    /// [`CPU_AV1_FALLBACK`] for the other one).
    pub fn ffmpeg_name(self, codec: VideoCodec) -> &'static str {
        use Encoder::*;
        use VideoCodec::*;
        match (self, codec) {
            (Cpu, H264) => "libx264",
            (Cpu, H265) => "libx265",
            (Cpu, Av1) => CPU_AV1,
            (Nvenc, H264) => "h264_nvenc",
            (Nvenc, H265) => "hevc_nvenc",
            (Nvenc, Av1) => "av1_nvenc",
            (Qsv, H264) => "h264_qsv",
            (Qsv, H265) => "hevc_qsv",
            (Qsv, Av1) => "av1_qsv",
            (Amf, H264) => "h264_amf",
            (Amf, H265) => "hevc_amf",
            (Amf, Av1) => "av1_amf",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Encoder::Cpu => "CPU",
            Encoder::Nvenc => "NVIDIA NVENC",
            Encoder::Qsv => "Intel Quick Sync",
            Encoder::Amf => "AMD AMF",
        }
    }

    /// The encoder a choice names; `None` for «Авто».
    pub fn of(choice: EncoderChoice) -> Option<Encoder> {
        match choice {
            EncoderChoice::Auto => None,
            EncoderChoice::Cpu => Some(Encoder::Cpu),
            EncoderChoice::Nvidia => Some(Encoder::Nvenc),
            EncoderChoice::Intel => Some(Encoder::Qsv),
            EncoderChoice::Amd => Some(Encoder::Amf),
        }
    }
}

/// AV1 on the processor: SVT-AV1, fast enough to use.
pub const CPU_AV1: &str = "libsvtav1";
/// ...and when the build has no SVT-AV1: libaom, very slow.
pub const CPU_AV1_FALLBACK: &str = "libaom-av1";

/// The codecs, in the order they are offered.
pub const CODECS: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::H265, VideoCodec::Av1];

/// How an encoder is driven, beyond codec and bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tuning {
    /// Speed against quality of a video card encoder, and of SVT-AV1.
    pub quality: GpuQuality,
    /// One pass aiming at a file size: a slower preset than in the precise mode
    /// (it has no second pass to spread the bits), and peaks kept closer.
    pub fit: bool,
    /// AV1 on the processor with libaom (the build has no SVT-AV1).
    pub aom: bool,
    /// NVENC with the basic options only: the full set failed its check.
    pub nvenc_basic: bool,
}

impl Tuning {
    /// How `encoder` is driven for `codec`, as the check found it to work.
    pub fn for_encoder(
        quality: GpuQuality,
        known: Option<&Known>,
        codec: VideoCodec,
        encoder: Encoder,
    ) -> Self {
        Self {
            quality,
            fit: false,
            // Also for a video card: should it fail, the processor takes over.
            aom: codec == VideoCodec::Av1
                && known.and_then(Known::cpu_av1) == Some(CPU_AV1_FALLBACK),
            nvenc_basic: known.is_some_and(|k| k.detection.basic.contains(&(codec, encoder))),
        }
    }
}

/// The SVT-AV1 preset: 0 slowest … 13 fastest. «Быстро», «Баланс»,
/// «Качество»: 10, 8, 6.
pub fn svt_preset(quality: GpuQuality) -> &'static str {
    match quality {
        GpuQuality::Faster => "10",
        GpuQuality::Balanced => "8",
        GpuQuality::Better => "6",
    }
}

/// Peaks may reach this many times the average bitrate...
const MAXRATE_FACTOR: f64 = 1.5;
/// ...or this many when the file must stay under a size.
const MAXRATE_FACTOR_FIT: f64 = 1.25;
/// ...over a buffer of this many times the average (one second of it = 1).
const BUFSIZE_FACTOR: f64 = 2.0;
/// NVENC looks this many frames ahead to place its bits.
const LOOKAHEAD: &str = "20";

/// The NVENC preset: p1 fastest, p7 best. The precise mode: p4, p5, p7; one
/// pass to a size: p5, p6, p7.
pub fn nvenc_preset(tuning: Tuning) -> &'static str {
    match (tuning.quality, tuning.fit) {
        (GpuQuality::Faster, false) => "p4",
        (GpuQuality::Balanced, false) => "p5",
        (GpuQuality::Faster, true) => "p5",
        (GpuQuality::Balanced, true) => "p6",
        (GpuQuality::Better, _) => "p7",
    }
}

/// Codec, bitrate and pixel format arguments: an average of `video_kbps`
/// with peaks kept in check, so the size follows the bitrate.
pub fn video_args(
    encoder: Encoder,
    codec: VideoCodec,
    video_kbps: u32,
    high_bit_depth: bool,
    tuning: Tuning,
) -> Vec<String> {
    let kbps = video_kbps.max(1) as f64;
    let peaks = if tuning.fit {
        MAXRATE_FACTOR_FIT
    } else {
        MAXRATE_FACTOR
    };
    let bitrate = format!("{}k", kbps.round());
    let maxrate = format!("{}k", (kbps * peaks).round());
    let bufsize = format!("{}k", (kbps * BUFSIZE_FACTOR).round());
    let rate = [
        "-b:v",
        bitrate.as_str(),
        "-maxrate",
        maxrate.as_str(),
        "-bufsize",
        bufsize.as_str(),
    ];
    let name = if encoder == Encoder::Cpu && codec == VideoCodec::Av1 && tuning.aom {
        CPU_AV1_FALLBACK
    } else {
        encoder.ffmpeg_name(codec)
    };
    let mut args: Vec<String> = vec!["-c:v".into(), name.into()];
    // 10-bit H.264 plays almost nowhere; 10-bit HEVC and AV1 are fine.
    let pix_fmt = if codec != VideoCodec::H264 && high_bit_depth {
        "yuv420p10le"
    } else {
        "yuv420p"
    };
    // AV1 on the processor: an average bitrate only. SVT-AV1 takes a peak
    // limit only with a quality target (capped CRF), libaom does not need one.
    if encoder == Encoder::Cpu && codec == VideoCodec::Av1 {
        let speed: [&str; 4] = if tuning.aom {
            ["-cpu-used", "6", "-row-mt", "1"]
        } else {
            ["-preset", svt_preset(tuning.quality), "", ""]
        };
        args.extend(
            speed
                .into_iter()
                .filter(|a| !a.is_empty())
                .map(String::from),
        );
        args.extend([
            "-b:v".into(),
            bitrate.clone(),
            "-pix_fmt".into(),
            pix_fmt.into(),
        ]);
        return args;
    }
    let mut extra: Vec<&str> = match encoder {
        Encoder::Cpu => vec!["-preset", "fast"],
        // The basic set: what every NVENC API has.
        Encoder::Nvenc if tuning.nvenc_basic => vec!["-rc", "vbr"],
        Encoder::Nvenc => vec![
            "-preset",
            nvenc_preset(tuning),
            "-tune",
            "hq",
            "-rc",
            "vbr",
            "-rc-lookahead",
            LOOKAHEAD,
            "-spatial-aq",
            "1",
        ],
        Encoder::Qsv => vec![
            "-preset",
            match tuning.quality {
                GpuQuality::Faster => "veryfast",
                GpuQuality::Balanced => "medium",
                GpuQuality::Better => "slower",
            },
        ],
        Encoder::Amf => vec![
            "-quality",
            match tuning.quality {
                GpuQuality::Faster => "speed",
                GpuQuality::Balanced => "balanced",
                GpuQuality::Better => "quality",
            },
            "-rc",
            "vbr_peak",
        ],
    };
    extra.extend(rate);
    if encoder == Encoder::Cpu && codec == VideoCodec::H265 {
        extra.extend(["-x265-params", "log-level=error"]);
    }
    args.extend(extra.into_iter().map(String::from));
    args.extend(["-pix_fmt".into(), pix_fmt.into()]);
    if codec == VideoCodec::H265 {
        args.extend(["-tag:v".into(), "hvc1".into()]);
    }
    args
}

/// Encodes a few frames of a test picture. A listed encoder may still fail
/// without the right hardware or driver, which is what this finds out.
/// On failure returns ffmpeg's complaint.
pub fn works(
    tools: &FfTools,
    encoder: Encoder,
    codec: VideoCodec,
    cancel: &CancelToken,
) -> Result<(), String> {
    works_with(tools, encoder, codec, Tuning::default(), cancel)
}

/// The test of [`works`]: a black 256×256 picture for 0.1 s into nothing.
pub fn test_args(encoder: Encoder, codec: VideoCodec, tuning: Tuning) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error", "-f", "lavfi"]
        .map(String::from)
        .to_vec();
    args.extend(["-i", "color=c=black:s=256x256:d=0.1"].map(String::from));
    args.extend(video_args(encoder, codec, 2000, false, tuning));
    args.extend(["-f", "null", "-"].map(String::from));
    args
}

fn works_with(
    tools: &FfTools,
    encoder: Encoder,
    codec: VideoCodec,
    tuning: Tuning,
    cancel: &CancelToken,
) -> Result<(), String> {
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command.args(test_args(encoder, codec, tuning));
    match process::run(command, cancel) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(out.stderr),
        Err(e) => Err(e.to_string()),
    }
}

/// Why a video card encoder is not used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub codec: VideoCodec,
    pub encoder: Encoder,
    pub complaint: Complaint,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detection {
    pub working: Vec<(VideoCodec, Encoder)>,
    /// Of `working`: NVENC that works with the basic options only.
    pub basic: Vec<(VideoCodec, Encoder)>,
    /// Problems worth telling the user about, such as an outdated GPU driver.
    pub notes: Vec<String>,
    /// Why each video card encoder of the build that is not working is not.
    pub problems: Vec<Problem>,
    /// The NVIDIA driver, as it was at the check.
    pub nvidia: DriverInfo,
    /// The encoders of the build (`ffmpeg -encoders`); empty: not known.
    pub available: Vec<String>,
    /// Its hardware decoders (`ffmpeg -hwaccels`).
    pub hwaccels: Vec<String>,
}

impl Detection {
    pub fn best(&self, codec: VideoCodec) -> Option<Encoder> {
        Encoder::HARDWARE
            .into_iter()
            .find(|e| self.working.contains(&(codec, *e)))
    }

    pub fn has(&self, codec: VideoCodec, encoder: Encoder) -> bool {
        if encoder == Encoder::Cpu {
            return codec != VideoCodec::Av1 || self.cpu_av1().is_some();
        }
        self.working.contains(&(codec, encoder))
    }

    /// Whether the build has the encoder `name`; when its list is not
    /// known, it is taken to.
    pub fn in_build(&self, name: &str) -> bool {
        self.available.is_empty() || self.available.iter().any(|a| a == name)
    }

    /// AV1 on the processor: SVT-AV1, else libaom, else none.
    pub fn cpu_av1(&self) -> Option<&'static str> {
        [CPU_AV1, CPU_AV1_FALLBACK]
            .into_iter()
            .find(|name| self.in_build(name))
    }

    /// Why `encoder` does not do `codec`, if the check said.
    pub fn problem(&self, codec: VideoCodec, encoder: Encoder) -> Option<&Complaint> {
        self.problems
            .iter()
            .find(|p| p.codec == codec && p.encoder == encoder)
            .map(|p| &p.complaint)
    }
}

/// The encoder names of `ffmpeg -encoders`: the second word of each line
/// below the «------» one.
pub fn parse_encoders(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut started = false;
    for line in text.lines() {
        let line = line.trim();
        if !started {
            started = line.starts_with("------");
            continue;
        }
        let mut words = line.split_whitespace();
        if let (Some(flags), Some(name)) = (words.next(), words.next())
            && flags.len() == 6
            && flags.starts_with(['V', 'A', 'S'])
        {
            names.push(name.to_string());
        }
    }
    names
}

/// The names of `ffmpeg -hwaccels`: every line after «Hardware acceleration methods:».
pub fn parse_hwaccels(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| !l.to_lowercase().contains("hardware acceleration methods"))
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// `ffmpeg -hide_banner <flag>`'s standard output.
fn ffmpeg_list(tools: &FfTools, flag: &str, cancel: &CancelToken) -> String {
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command.args(["-hide_banner", flag]);
    process::run(command, cancel)
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

/// The part of an encoder's complaint that tells the user what to do.
fn driver_note(encoder: Encoder, log: &str) -> Option<String> {
    // NVENC prints the required version last, which is the useful part.
    let line = log
        .lines()
        .rev()
        .map(|l| l.rsplit("] ").next().unwrap_or(l).trim())
        .find(|l| l.to_lowercase().contains("driver"))?;
    Some(format!("{}: {line}", encoder.label()))
}

/// How one video card encoder did in the check.
enum Outcome {
    Works {
        basic: bool,
    },
    Fails(Complaint),
    /// Skipped: known not to work without running ffmpeg.
    Skipped(Complaint),
}

fn complaint(kind: ProblemKind) -> Complaint {
    Complaint {
        kind,
        required: None,
        found: None,
        min_driver: None,
    }
}

/// What the check does for one encoder: NVENC is first looked at through
/// the driver; a full set of options that fails is tried again basic.
fn check_one(
    tools: &FfTools,
    encoder: Encoder,
    codec: VideoCodec,
    detection_available: &[String],
    driver: &DriverInfo,
    cancel: &CancelToken,
) -> (Outcome, Option<String>) {
    let name = encoder.ffmpeg_name(codec);
    if !detection_available.is_empty() && !detection_available.iter().any(|a| a == name) {
        return (Outcome::Skipped(complaint(ProblemKind::NotInBuild)), None);
    }
    if encoder == Encoder::Nvenc {
        if !driver.present() {
            return (Outcome::Skipped(complaint(ProblemKind::NoDriver)), None);
        }
        if !driver.new_enough() {
            let mut c = complaint(ProblemKind::DriverTooOld);
            c.required = Some(nvidia::api_text(crate::ffmpeg_pin::MIN_NVENC_API));
            c.found = driver.api.map(nvidia::api_text);
            c.min_driver = Some(crate::ffmpeg_pin::MIN_NVIDIA_DRIVER.into());
            return (Outcome::Skipped(c), None);
        }
    }
    let full = Tuning::default();
    let log = match works_with(tools, encoder, codec, full, cancel) {
        Ok(()) => return (Outcome::Works { basic: false }, None),
        Err(log) => log,
    };
    if encoder == Encoder::Nvenc {
        let first = nvidia::classify(&log);
        // A driver or card problem stays one with fewer options.
        if first.kind == ProblemKind::Other {
            let basic = Tuning {
                nvenc_basic: true,
                ..full
            };
            if works_with(tools, encoder, codec, basic, cancel).is_ok() {
                crate::applog::warn(format_args!(
                    "{name}: the full set of options failed, the basic one works\n{}",
                    crate::applog::tail(&log, crate::report::STDERR_LINES)
                ));
                return (Outcome::Works { basic: true }, None);
            }
        }
        crate::applog::warn(format_args!(
            "{name}: check failed\n{}",
            crate::applog::tail(&log, crate::report::STDERR_LINES)
        ));
        return (Outcome::Fails(first), driver_note(encoder, &log));
    }
    (
        Outcome::Fails(complaint(ProblemKind::Other)),
        driver_note(encoder, &log),
    )
}

/// All working hardware encoders, checked in parallel.
pub fn detect(tools: &FfTools, cancel: &CancelToken) -> Detection {
    detect_with(tools, &nvidia::driver_info(), cancel)
}

/// [`detect`] with the NVIDIA driver already looked at.
pub fn detect_with(tools: &FfTools, driver: &DriverInfo, cancel: &CancelToken) -> Detection {
    let available = parse_encoders(&ffmpeg_list(tools, "-encoders", cancel));
    let hwaccels = parse_hwaccels(&ffmpeg_list(tools, "-hwaccels", cancel));
    let results: Vec<_> = std::thread::scope(|scope| {
        let checks: Vec<_> = Encoder::HARDWARE
            .iter()
            .flat_map(|e| CODECS.map(|c| (c, *e)))
            .map(|(codec, encoder)| {
                let available = &available;
                scope.spawn(move || {
                    let (outcome, note) =
                        check_one(tools, encoder, codec, available, driver, cancel);
                    (codec, encoder, outcome, note)
                })
            })
            .collect();
        checks.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let mut detection = Detection {
        nvidia: driver.clone(),
        available,
        hwaccels,
        ..Detection::default()
    };
    for (codec, encoder, outcome, note) in results {
        match outcome {
            Outcome::Works { basic } => {
                detection.working.push((codec, encoder));
                if basic {
                    detection.basic.push((codec, encoder));
                }
            }
            Outcome::Fails(complaint) | Outcome::Skipped(complaint) => {
                detection.problems.push(Problem {
                    codec,
                    encoder,
                    complaint,
                });
            }
        }
        if let Some(note) = note
            && !detection.notes.contains(&note)
        {
            detection.notes.push(note);
        }
    }
    detection.working.sort_by_key(|(c, e)| (*c as u8, *e as u8));
    detection.basic.sort_by_key(|(c, e)| (*c as u8, *e as u8));
    detection
        .problems
        .sort_by_key(|p| (p.encoder as u8, p.codec as u8));
    detection
}

/// What is known about the encoders of one ffmpeg build.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// Which ffmpeg and NVIDIA driver this is about: [`tool_key`] and
    /// [`DriverInfo::key`].
    pub key: String,
    /// ffmpeg's own words for its version, to show.
    pub version: String,
    pub detection: Detection,
    /// Encoders that passed the check but failed an export since: «Авто»
    /// leaves them out until the next check.
    pub failed: Vec<(VideoCodec, Encoder)>,
}

impl Known {
    /// AV1 on the processor: SVT-AV1, else libaom, else none.
    pub fn cpu_av1(&self) -> Option<&'static str> {
        self.detection.cpu_av1()
    }
}

/// The file the encoders are remembered in, in the cache folder; the number
/// is that of its format.
pub const KNOWN_FILE: &str = "encoders-v2.toml";

/// Stands for the ffmpeg build: its path, size and time. Another build or an
/// update of the same one gives another key, and a new check.
pub fn tool_key(tools: &FfTools) -> String {
    let meta = std::fs::metadata(&tools.ffmpeg).ok();
    crate::cache::key_of(
        &tools.ffmpeg,
        meta.as_ref().map_or(0, |m| m.len()),
        meta.and_then(|m| m.modified().ok()),
    )
}

/// The key of what is known: the ffmpeg build and the NVIDIA driver.
pub fn known_key(tools: &FfTools, driver: &DriverInfo) -> String {
    format!("{}|{}", tool_key(tools), driver.key())
}

/// The first line of `ffmpeg -version`: "ffmpeg version 8.0-full_build-…".
pub fn ffmpeg_version(tools: &FfTools, cancel: &CancelToken) -> String {
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command.args(["-hide_banner", "-version"]);
    match process::run(command, cancel) {
        Ok(out) => String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string(),
        Err(_) => String::new(),
    }
}

/// What was remembered about this ffmpeg build, if anything.
pub fn load_known(path: &Path, key: &str) -> Option<Known> {
    let known: Known = toml::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (known.key == key).then_some(known)
}

pub fn save_known(path: &Path, known: &Known) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = toml::to_string(known).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The remembered encoders of this ffmpeg build, or a new check (written
/// down for next time) when there are none or `again` is asked.
pub fn known(tools: &FfTools, path: Option<&Path>, again: bool, cancel: &CancelToken) -> Known {
    // Looking at the driver is quick (a DLL); a new driver means a new check.
    let driver = nvidia::driver_info();
    let key = known_key(tools, &driver);
    if !again && let Some(known) = path.and_then(|p| load_known(p, &key)) {
        crate::report::set_ffmpeg(&known.version);
        return known;
    }
    let known = Known {
        version: ffmpeg_version(tools, cancel),
        detection: detect_with(tools, &driver, cancel),
        failed: Vec::new(),
        key,
    };
    crate::report::set_ffmpeg(&known.version);
    if !cancel.is_cancelled()
        && let Some(path) = path
    {
        let _ = save_known(path, &known);
    }
    known
}

/// The encoder an export uses, and why not the one asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub encoder: Encoder,
    /// The video card encoder that was chosen and is not there (or the check
    /// is still running): the processor works instead.
    pub missing: Option<Encoder>,
}

impl Resolved {
    /// The processor, nothing missing.
    pub const CPU: Resolved = Resolved {
        encoder: Encoder::Cpu,
        missing: None,
    };
}

/// Whether `codec` can be encoded at all: AV1 needs a video card that does
/// it or an AV1 encoder for the processor. While the check runs, it is taken
/// to.
pub fn codec_available(codec: VideoCodec, known: Option<&Known>) -> bool {
    codec != VideoCodec::Av1
        || known.is_none_or(|k| k.cpu_av1().is_some() || k.detection.best(codec).is_some())
}

/// Why NVENC is not used here, when it is the driver: what to tell the user.
pub fn nvidia_driver_problem(known: Option<&Known>) -> Option<&DriverInfo> {
    let k = known?;
    let d = &k.detection;
    let too_old = !d.nvidia.new_enough() && d.nvidia.present()
        || d.problems
            .iter()
            .any(|p| p.encoder == Encoder::Nvenc && p.complaint.kind == ProblemKind::DriverTooOld);
    too_old.then_some(&d.nvidia)
}

/// Picks the encoder for `choice`. «Авто»: the first video card encoder that
/// passed the check and has not failed an export since, else the processor.
/// A named one: itself if it passed the check, else the processor. While the
/// check is running (`known` is `None`) it is the processor.
pub fn resolve(choice: EncoderChoice, codec: VideoCodec, known: Option<&Known>) -> Resolved {
    let cpu = |missing| Resolved {
        encoder: Encoder::Cpu,
        missing,
    };
    match Encoder::of(choice) {
        None => {
            let best = known.and_then(|k| {
                Encoder::HARDWARE.into_iter().find(|e| {
                    k.detection.working.contains(&(codec, *e)) && !k.failed.contains(&(codec, *e))
                })
            });
            best.map_or(cpu(None), |encoder| Resolved {
                encoder,
                missing: None,
            })
        }
        Some(Encoder::Cpu) => cpu(None),
        Some(asked) if known.is_some_and(|k| k.detection.has(codec, asked)) => Resolved {
            encoder: asked,
            missing: None,
        },
        Some(asked) => cpu(Some(asked)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_per_encoder() {
        let has = |a: &[String], pair: [&str; 2]| a.windows(2).any(|w| w == pair);
        let precise = Tuning::default();
        let a = video_args(Encoder::Cpu, VideoCodec::H264, 4000, true, precise);
        assert_eq!(a[..2], ["-c:v", "libx264"]);
        assert!(
            has(&a, ["-b:v", "4000k"])
                && has(&a, ["-maxrate", "6000k"])
                && has(&a, ["-bufsize", "8000k"])
        );
        assert!(has(&a, ["-pix_fmt", "yuv420p"]), "no 10-bit H.264");

        let a = video_args(Encoder::Nvenc, VideoCodec::H265, 2500, true, precise);
        assert_eq!(a[1], "hevc_nvenc");
        assert!(has(&a, ["-rc", "vbr"]) && has(&a, ["-b:v", "2500k"]));
        assert!(has(&a, ["-preset", "p5"]) && has(&a, ["-tune", "hq"]));
        assert!(has(&a, ["-rc-lookahead", "20"]) && has(&a, ["-spatial-aq", "1"]));
        assert!(has(&a, ["-pix_fmt", "yuv420p10le"]));
        assert!(has(&a, ["-tag:v", "hvc1"]));

        let a = video_args(Encoder::Amf, VideoCodec::H264, 800, false, precise);
        assert!(has(&a, ["-rc", "vbr_peak"]) && has(&a, ["-maxrate", "1200k"]));
        assert!(has(&a, ["-quality", "balanced"]));
        let a = video_args(Encoder::Cpu, VideoCodec::H265, 800, false, precise);
        assert!(has(&a, ["-x265-params", "log-level=error"]));

        // One pass to a size: peaks closer to the average, a slower preset.
        let fit = Tuning {
            quality: GpuQuality::Balanced,
            fit: true,
            ..Tuning::default()
        };
        let a = video_args(Encoder::Nvenc, VideoCodec::H264, 1000, false, fit);
        assert!(has(&a, ["-preset", "p6"]) && has(&a, ["-maxrate", "1250k"]));
        let q = |quality, fit| {
            nvenc_preset(Tuning {
                quality,
                fit,
                ..Tuning::default()
            })
        };
        assert_eq!(
            [
                q(GpuQuality::Faster, false),
                q(GpuQuality::Balanced, false),
                q(GpuQuality::Better, false)
            ],
            ["p4", "p5", "p7"]
        );
        assert_eq!(q(GpuQuality::Faster, true), "p5");
        let a = video_args(
            Encoder::Qsv,
            VideoCodec::H264,
            1000,
            false,
            Tuning {
                quality: GpuQuality::Better,
                ..Tuning::default()
            },
        );
        assert!(has(&a, ["-preset", "slower"]));
    }

    #[test]
    fn driver_problems_are_reported() {
        let log = "[h264_nvenc @ 01] Driver does not support the required nvenc API version.\n\
                   [h264_nvenc @ 01] The minimum required Nvidia driver for nvenc is 610.00 or newer\n";
        let note = driver_note(Encoder::Nvenc, log).unwrap();
        assert_eq!(
            note,
            "NVIDIA NVENC: The minimum required Nvidia driver for nvenc is 610.00 or newer"
        );
        assert_eq!(
            driver_note(Encoder::Qsv, "[h264_qsv] Error creating a MFX session"),
            None
        );
    }

    fn known(working: &[(VideoCodec, Encoder)], failed: &[(VideoCodec, Encoder)]) -> Known {
        Known {
            key: "k".into(),
            version: "ffmpeg version test".into(),
            detection: Detection {
                working: working.to_vec(),
                ..Detection::default()
            },
            failed: failed.to_vec(),
        }
    }

    #[test]
    fn auto_falls_back_to_the_processor() {
        use VideoCodec::*;
        let r = |choice, codec, k: Option<&Known>| resolve(choice, codec, k);
        let cpu = Resolved {
            encoder: Encoder::Cpu,
            missing: None,
        };
        // No video card encoder, or the check still running.
        assert_eq!(r(EncoderChoice::Auto, H264, Some(&known(&[], &[]))), cpu);
        assert_eq!(r(EncoderChoice::Auto, H264, None), cpu);
        // NVENC for H.264 only.
        let nv = known(&[(H264, Encoder::Nvenc)], &[]);
        assert_eq!(
            r(EncoderChoice::Auto, H264, Some(&nv)).encoder,
            Encoder::Nvenc
        );
        assert_eq!(r(EncoderChoice::Auto, H265, Some(&nv)), cpu);
        // It failed an export: «Авто» leaves it, the next one or the processor.
        let failed = known(
            &[(H264, Encoder::Nvenc), (H264, Encoder::Qsv)],
            &[(H264, Encoder::Nvenc)],
        );
        assert_eq!(
            r(EncoderChoice::Auto, H264, Some(&failed)).encoder,
            Encoder::Qsv
        );
        let failed = known(&[(H264, Encoder::Nvenc)], &[(H264, Encoder::Nvenc)]);
        assert_eq!(r(EncoderChoice::Auto, H264, Some(&failed)), cpu);
        // Named: itself, even after a failure (the export falls back if need be)...
        assert_eq!(
            r(EncoderChoice::Nvidia, H264, Some(&failed)).encoder,
            Encoder::Nvenc
        );
        // ...the processor, saying so, when it is not there.
        let amd = r(EncoderChoice::Amd, H264, Some(&nv));
        assert_eq!(
            amd,
            Resolved {
                encoder: Encoder::Cpu,
                missing: Some(Encoder::Amf)
            }
        );
        assert_eq!(
            r(EncoderChoice::Intel, H264, None).missing,
            Some(Encoder::Qsv)
        );
        assert_eq!(r(EncoderChoice::Cpu, H264, Some(&nv)), cpu);
    }

    #[test]
    fn av1_args_per_encoder() {
        let has = |a: &[String], pair: [&str; 2]| a.windows(2).any(|w| w == pair);
        let tuning = Tuning::default();
        // SVT-AV1: the preset of the speed setting, an average bitrate, no peaks.
        let a = video_args(Encoder::Cpu, VideoCodec::Av1, 3000, false, tuning);
        assert_eq!(a[..2], ["-c:v", "libsvtav1"]);
        assert!(has(&a, ["-preset", "8"]) && has(&a, ["-b:v", "3000k"]));
        assert!(has(&a, ["-pix_fmt", "yuv420p"]));
        assert!(!a.iter().any(|x| x == "-maxrate" || x == "-tag:v"));
        let speeds: Vec<&str> = GpuQuality::ALL.into_iter().map(svt_preset).collect();
        assert_eq!(speeds, ["10", "8", "6"]);
        let a = video_args(Encoder::Cpu, VideoCodec::Av1, 3000, true, tuning);
        assert!(has(&a, ["-pix_fmt", "yuv420p10le"]), "10-bit AV1 is fine");
        // libaom: slow, made faster.
        let aom = Tuning {
            aom: true,
            ..tuning
        };
        let a = video_args(Encoder::Cpu, VideoCodec::Av1, 3000, false, aom);
        assert_eq!(a[1], "libaom-av1");
        assert!(has(&a, ["-cpu-used", "6"]) && has(&a, ["-row-mt", "1"]));
        assert!(has(&a, ["-b:v", "3000k"]));
        // libaom changes nothing for the other codecs.
        assert_eq!(
            video_args(Encoder::Cpu, VideoCodec::H264, 3000, false, aom),
            video_args(Encoder::Cpu, VideoCodec::H264, 3000, false, tuning)
        );
        // AV1 on NVENC: the NVENC options, as for H.264 and HEVC.
        let a = video_args(Encoder::Nvenc, VideoCodec::Av1, 3000, false, tuning);
        assert_eq!(a[1], "av1_nvenc");
        assert!(has(&a, ["-preset", "p5"]) && has(&a, ["-tune", "hq"]));
        assert!(has(&a, ["-rc", "vbr"]) && has(&a, ["-maxrate", "4500k"]));
        assert_eq!(Encoder::Qsv.ffmpeg_name(VideoCodec::Av1), "av1_qsv");
        assert_eq!(Encoder::Amf.ffmpeg_name(VideoCodec::Av1), "av1_amf");
    }

    #[test]
    fn the_basic_nvenc_set_has_only_rate_control() {
        let basic = Tuning {
            nvenc_basic: true,
            ..Tuning::default()
        };
        for codec in CODECS {
            let a = video_args(Encoder::Nvenc, codec, 2000, false, basic);
            let has = |pair: [&str; 2]| a.windows(2).any(|w| w == pair);
            assert!(has(["-rc", "vbr"]) && has(["-b:v", "2000k"]));
            assert!(has(["-maxrate", "3000k"]) && has(["-bufsize", "4000k"]));
            for gone in ["-preset", "-tune", "-rc-lookahead", "-spatial-aq"] {
                assert!(!a.iter().any(|x| x == gone), "{codec:?}: {gone} in {a:?}");
            }
        }
        // The other video cards do not care.
        assert_eq!(
            video_args(Encoder::Qsv, VideoCodec::H264, 2000, false, basic),
            video_args(
                Encoder::Qsv,
                VideoCodec::H264,
                2000,
                false,
                Tuning::default()
            )
        );
    }

    #[test]
    fn the_check_encodes_a_small_black_picture_into_nothing() {
        let a = test_args(Encoder::Nvenc, VideoCodec::Av1, Tuning::default());
        let has = |pair: [&str; 2]| a.windows(2).any(|w| w == pair);
        assert!(has(["-i", "color=c=black:s=256x256:d=0.1"]));
        assert!(has(["-c:v", "av1_nvenc"]));
        assert_eq!(a[a.len() - 3..], ["-f", "null", "-"]);
    }

    #[test]
    fn the_encoders_of_the_build_are_read() {
        let text = "Encoders:\n V..... = Video\n A..... = Audio\n ------\n                     V....D libx264              libx264 H.264 / AVC\n                     V....D libsvtav1            SVT-AV1(Scalable Video Technology for AV1) encoder (codec av1)\n                     V....D av1_nvenc            NVIDIA NVENC av1 encoder (codec av1)\n                     A....D aac                  AAC (Advanced Audio Coding)\n                     S..... srt                  SubRip subtitle\n";
        let names = parse_encoders(text);
        assert_eq!(names, ["libx264", "libsvtav1", "av1_nvenc", "aac", "srt"]);
        assert!(parse_encoders("no list here").is_empty());
        let accels =
            parse_hwaccels("Hardware acceleration methods:\ncuda\ndxva2\nqsv\nd3d11va\n\n");
        assert_eq!(accels, ["cuda", "dxva2", "qsv", "d3d11va"]);
        let d = Detection {
            available: names,
            ..Detection::default()
        };
        assert!(d.in_build("av1_nvenc") && !d.in_build("av1_amf"));
        assert_eq!(d.cpu_av1(), Some("libsvtav1"));
        // Not known yet: taken to be there.
        assert!(Detection::default().in_build("av1_amf"));
    }

    #[test]
    fn av1_on_the_processor_is_svt_then_aom_then_none() {
        let with = |names: &[&str]| Known {
            detection: Detection {
                available: names.iter().map(|n| n.to_string()).collect(),
                ..Detection::default()
            },
            ..Known::default()
        };
        let svt = with(&["libsvtav1", "libaom-av1", "libx264"]);
        let aom = with(&["libaom-av1", "libx264"]);
        let none = with(&["libx264"]);
        assert_eq!(svt.cpu_av1(), Some("libsvtav1"));
        assert_eq!(aom.cpu_av1(), Some("libaom-av1"));
        assert_eq!(none.cpu_av1(), None);
        let q = GpuQuality::Balanced;
        let t = |k: &Known| Tuning::for_encoder(q, Some(k), VideoCodec::Av1, Encoder::Cpu);
        assert!(!t(&svt).aom && t(&aom).aom);
        assert!(codec_available(VideoCodec::Av1, Some(&svt)));
        assert!(codec_available(VideoCodec::Av1, Some(&aom)));
        assert!(
            !codec_available(VideoCodec::Av1, Some(&none)),
            "AV1 is not there"
        );
        assert!(codec_available(VideoCodec::H264, Some(&none)));
        assert!(codec_available(VideoCodec::Av1, None), "still checking");
        // No processor AV1, but a video card that does it.
        let mut card = none.clone();
        card.detection
            .working
            .push((VideoCodec::Av1, Encoder::Nvenc));
        assert!(codec_available(VideoCodec::Av1, Some(&card)));
    }

    /// Every combination: NVENC works; it does not; it does not do AV1; no
    /// video card at all. «Авто» falls back to the processor, never stops.
    #[test]
    fn encoders_are_picked_for_every_codec_and_card() {
        use VideoCodec::*;
        let all = |e: Encoder| CODECS.map(|c| (c, e)).to_vec();
        let nv_works = known(&all(Encoder::Nvenc), &[]);
        let nv_no_av1 = known(&[(H264, Encoder::Nvenc), (H265, Encoder::Nvenc)], &[]);
        let nv_broken = known(&[], &[]);
        let no_card = known(&[], &[]);
        for codec in CODECS {
            assert_eq!(
                resolve(EncoderChoice::Auto, codec, Some(&nv_works)).encoder,
                Encoder::Nvenc,
                "{codec:?}"
            );
            for k in [&nv_broken, &no_card] {
                assert_eq!(resolve(EncoderChoice::Auto, codec, Some(k)), Resolved::CPU);
                // Asked for by name: the processor, saying NVENC is missing.
                assert_eq!(
                    resolve(EncoderChoice::Nvidia, codec, Some(k)),
                    Resolved {
                        encoder: Encoder::Cpu,
                        missing: Some(Encoder::Nvenc)
                    }
                );
            }
        }
        // A card without AV1: H.264 and HEVC on it, AV1 on the processor.
        assert_eq!(
            resolve(EncoderChoice::Auto, H265, Some(&nv_no_av1)).encoder,
            Encoder::Nvenc
        );
        assert_eq!(
            resolve(EncoderChoice::Auto, Av1, Some(&nv_no_av1)),
            Resolved::CPU
        );
        assert_eq!(
            resolve(EncoderChoice::Nvidia, Av1, Some(&nv_no_av1)).missing,
            Some(Encoder::Nvenc)
        );
        // AV1 on Intel when NVIDIA cannot: the order is NVENC, QSV, AMF.
        let mut mixed = nv_no_av1.clone();
        mixed.detection.working.push((Av1, Encoder::Qsv));
        mixed.detection.working.push((Av1, Encoder::Amf));
        assert_eq!(
            resolve(EncoderChoice::Auto, Av1, Some(&mixed)).encoder,
            Encoder::Qsv
        );
    }

    #[test]
    fn an_old_nvidia_driver_is_told() {
        let mut k = known(&[], &[]);
        assert_eq!(nvidia_driver_problem(Some(&k)), None, "no NVIDIA at all");
        k.detection.nvidia = DriverInfo {
            api: Some(0xB1),
            version: Some("516.94".into()),
        };
        assert_eq!(
            nvidia_driver_problem(Some(&k)).and_then(|d| d.version.as_deref()),
            Some("516.94")
        );
        k.detection.nvidia.api = Some(0xC2);
        assert_eq!(nvidia_driver_problem(Some(&k)), None);
        // ffmpeg said so even though the driver looked new enough.
        k.detection.problems.push(Problem {
            codec: VideoCodec::H264,
            encoder: Encoder::Nvenc,
            complaint: complaint(ProblemKind::DriverTooOld),
        });
        assert!(nvidia_driver_problem(Some(&k)).is_some());
        assert_eq!(
            k.detection
                .problem(VideoCodec::H264, Encoder::Nvenc)
                .map(|c| c.kind),
            Some(ProblemKind::DriverTooOld)
        );
        assert_eq!(nvidia_driver_problem(None), None);
    }

    #[test]
    fn the_basic_set_is_used_where_the_check_found_it() {
        let mut k = known(&[(VideoCodec::H264, Encoder::Nvenc)], &[]);
        k.detection.basic.push((VideoCodec::H264, Encoder::Nvenc));
        let q = GpuQuality::Balanced;
        assert!(Tuning::for_encoder(q, Some(&k), VideoCodec::H264, Encoder::Nvenc).nvenc_basic);
        assert!(!Tuning::for_encoder(q, Some(&k), VideoCodec::H265, Encoder::Nvenc).nvenc_basic);
        assert!(!Tuning::for_encoder(q, None, VideoCodec::H264, Encoder::Nvenc).nvenc_basic);
    }

    #[test]
    fn what_is_known_is_kept_per_ffmpeg_build() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(KNOWN_FILE);
        let mut k = known(
            &[(VideoCodec::H265, Encoder::Qsv)],
            &[(VideoCodec::H265, Encoder::Qsv)],
        );
        // Everything the check finds survives the file.
        k.detection.basic.push((VideoCodec::Av1, Encoder::Nvenc));
        k.detection.nvidia = DriverInfo {
            api: Some(0xC2),
            version: Some("566.36".into()),
        };
        k.detection.available = vec!["libsvtav1".into()];
        k.detection.hwaccels = vec!["d3d11va".into()];
        k.detection.problems.push(Problem {
            codec: VideoCodec::Av1,
            encoder: Encoder::Nvenc,
            complaint: Complaint {
                kind: ProblemKind::DriverTooOld,
                required: Some("12.0".into()),
                found: Some("11.1".into()),
                min_driver: None,
            },
        });
        save_known(&path, &k).unwrap();
        assert_eq!(load_known(&path, "k"), Some(k));
        // Another ffmpeg: nothing known.
        assert_eq!(load_known(&path, "other"), None);
        std::fs::write(&path, "not toml [").unwrap();
        assert_eq!(load_known(&path, "k"), None);
        // The key follows the file.
        let exe = dir.path().join("ffmpeg.exe");
        std::fs::write(&exe, b"1").unwrap();
        let tools = FfTools {
            ffmpeg: exe.clone(),
            ffprobe: exe.clone(),
        };
        let first = tool_key(&tools);
        assert_eq!(first, tool_key(&tools));
        std::fs::write(&exe, b"22").unwrap();
        assert_ne!(first, tool_key(&tools));
        // Another NVIDIA driver: another key, a new check.
        let old = DriverInfo {
            api: Some(0xB1),
            version: Some("516.94".into()),
        };
        let new = DriverInfo {
            api: Some(0xC0),
            version: Some("522.25".into()),
        };
        assert_ne!(known_key(&tools, &old), known_key(&tools, &new));
    }
}
