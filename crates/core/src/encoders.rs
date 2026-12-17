//! Video encoders for the precise and fit-to-size modes, checking which ones
//! really work, and remembering it: the check runs once per ffmpeg build (and
//! again on request), and an encoder that failed an export is not picked by
//! «Авто» again.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{EncoderChoice, GpuQuality, VideoCodec};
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

    pub fn ffmpeg_name(self, codec: VideoCodec) -> &'static str {
        use Encoder::*;
        use VideoCodec::*;
        match (self, codec) {
            (Cpu, H264) => "libx264",
            (Cpu, H265) => "libx265",
            (Nvenc, H264) => "h264_nvenc",
            (Nvenc, H265) => "hevc_nvenc",
            (Qsv, H264) => "h264_qsv",
            (Qsv, H265) => "hevc_qsv",
            (Amf, H264) => "h264_amf",
            (Amf, H265) => "hevc_amf",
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

/// How an encoder is driven, beyond codec and bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tuning {
    /// Speed against quality of a video card encoder.
    pub quality: GpuQuality,
    /// One pass aiming at a file size: a slower preset than in the precise mode
    /// (it has no second pass to spread the bits), and peaks kept closer.
    pub fit: bool,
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
    let mut args: Vec<String> = vec!["-c:v".into(), encoder.ffmpeg_name(codec).into()];
    let mut extra: Vec<&str> = match encoder {
        Encoder::Cpu => vec!["-preset", "fast"],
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
    // 10-bit H.264 plays almost nowhere; 10-bit HEVC is fine.
    let pix_fmt = if codec == VideoCodec::H265 && high_bit_depth {
        "yuv420p10le"
    } else {
        "yuv420p"
    };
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
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command
        .args(["-hide_banner", "-nostdin", "-v", "error", "-f", "lavfi"])
        .args(["-i", "color=c=gray:s=640x360:r=30:d=1", "-frames:v", "5"])
        .args(video_args(encoder, codec, 2000, false, Tuning::default()))
        .args(["-f", "null", "-"]);
    match process::run(command, cancel) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(out.stderr),
        Err(e) => Err(e.to_string()),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Detection {
    pub working: Vec<(VideoCodec, Encoder)>,
    /// Problems worth telling the user about, such as an outdated GPU driver.
    pub notes: Vec<String>,
}

impl Detection {
    pub fn best(&self, codec: VideoCodec) -> Option<Encoder> {
        Encoder::HARDWARE
            .into_iter()
            .find(|e| self.working.contains(&(codec, *e)))
    }

    pub fn has(&self, codec: VideoCodec, encoder: Encoder) -> bool {
        encoder == Encoder::Cpu || self.working.contains(&(codec, encoder))
    }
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

/// All working hardware encoders, checked in parallel.
pub fn detect(tools: &FfTools, cancel: &CancelToken) -> Detection {
    let results: Vec<_> = std::thread::scope(|scope| {
        let checks: Vec<_> = Encoder::HARDWARE
            .iter()
            .flat_map(|e| [(VideoCodec::H264, *e), (VideoCodec::H265, *e)])
            .map(|(codec, encoder)| {
                scope.spawn(move || (codec, encoder, works(tools, encoder, codec, cancel)))
            })
            .collect();
        checks.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let mut detection = Detection::default();
    for (codec, encoder, result) in results {
        match result {
            Ok(()) => detection.working.push((codec, encoder)),
            Err(log) => {
                if let Some(note) = driver_note(encoder, &log)
                    && !detection.notes.contains(&note)
                {
                    detection.notes.push(note);
                }
            }
        }
    }
    detection.working.sort_by_key(|(c, e)| (*c as u8, *e as u8));
    detection
}

/// What is known about the encoders of one ffmpeg build.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// Which ffmpeg this is about: [`tool_key`].
    pub key: String,
    /// ffmpeg's own words for its version, to show.
    pub version: String,
    pub detection: Detection,
    /// Encoders that passed the check but failed an export since: «Авто»
    /// leaves them out until the next check.
    pub failed: Vec<(VideoCodec, Encoder)>,
}

/// The file the encoders are remembered in, in the cache folder; the number
/// is that of its format.
pub const KNOWN_FILE: &str = "encoders-v1.toml";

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
    let key = tool_key(tools);
    if !again && let Some(known) = path.and_then(|p| load_known(p, &key)) {
        crate::report::set_ffmpeg(&known.version);
        return known;
    }
    let known = Known {
        version: ffmpeg_version(tools, cancel),
        detection: detect(tools, cancel),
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
        };
        let a = video_args(Encoder::Nvenc, VideoCodec::H264, 1000, false, fit);
        assert!(has(&a, ["-preset", "p6"]) && has(&a, ["-maxrate", "1250k"]));
        let q = |quality, fit| nvenc_preset(Tuning { quality, fit });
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
                fit: false,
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
                notes: Vec::new(),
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
    fn what_is_known_is_kept_per_ffmpeg_build() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(KNOWN_FILE);
        let k = known(
            &[(VideoCodec::H265, Encoder::Qsv)],
            &[(VideoCodec::H265, Encoder::Qsv)],
        );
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
    }
}
