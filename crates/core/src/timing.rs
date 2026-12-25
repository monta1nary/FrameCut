//! «Около 40 с · кодирует NVIDIA»: how long an export will take.
//!
//! Encoding takes as long as it takes to decode the source and to encode the
//! result, both counted in pixels. With no exports behind it the program goes
//! by the speeds measured below; every finished export then corrects them for
//! this computer, separately for each encoder, codec, size and mode (a
//! running average kept in the settings, [`ALPHA`]).

use std::collections::BTreeMap;

use crate::config::{ExportMode, VideoCodec};
use crate::encoders::Encoder;
use crate::{i18n, tr};

// Measured with ffmpeg 9.1 on the files of `testdata` (Ryzen 5 5600, RTX 5060):
//   libx264 -preset fast: 720p60 → 720p ×7.6, 4K60 HEVC → 4K ×0.83, 4K60 HEVC → 1080p ×2.1;
//   h264_nvenc p5: 720p60 → 720p ×10, 4K60 HEVC → 4K ×1.2, 4K60 HEVC → 1080p ×4.3;
//   copying (the fast mode) 172 MB in 1.0 s, the time to start ffmpeg included.
// Fitted to time = decoded pixels / DECODE + encoded pixels / ENCODE:

/// Pixels a second the processor decodes while it also encodes.
const DECODE_PIXELS: f64 = 2.0e9;
/// Pixels a second libx264 encodes with the export's preset: 1080p60 is about ×3.
const CPU_PIXELS: f64 = 5.0e8;
/// Pixels a second a video card encodes: NVENC 1080p60 about ×4.5. Intel and
/// AMD are taken to be as fast until their own exports say otherwise.
const GPU_PIXELS: f64 = 8.0e8;
/// The fast mode copies at about this many bytes a second.
pub const COPY_BYTES_PER_SECOND: f64 = 400.0 * 1024.0 * 1024.0;
/// The first of two passes (a size limit on the processor) takes this share
/// of the second: libx264 analyses quickly then. Measured: 720p60, 30 s, both
/// passes 1.3 times one.
const FIRST_PASS: f64 = 0.3;
/// Starting and finishing ffmpeg.
const OVERHEAD: f64 = 0.5;
/// Weight of the newest export in the running average.
pub const ALPHA: f64 = 0.3;

/// What an estimate is made from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Job {
    pub mode: ExportMode,
    pub encoder: Encoder,
    pub codec: VideoCodec,
    /// Seconds of the cut.
    pub seconds: f64,
    /// The source's picture and frame rate.
    pub source: (u32, u32, f64),
    /// The result's picture and frame rate.
    pub output: (u32, u32, f64),
    /// Bytes the fast mode copies.
    pub bytes: u64,
    /// The file is encoded twice (a size limit on the processor).
    pub two_pass: bool,
}

/// An estimate and how it was got.
#[derive(Debug, Clone, PartialEq)]
pub struct Estimate {
    pub seconds: f64,
    /// Under which name finished exports correct it; `None` for copying.
    pub key: Option<String>,
    /// What the speeds alone give, before the correction.
    pub model: f64,
}

/// "nvenc/h264/1080p/precise": the settings' key of a kind of export.
pub fn key(job: &Job) -> String {
    let short = job.output.0.min(job.output.1);
    let bucket = [360, 480, 720, 1080, 1440, 2160]
        .into_iter()
        .find(|b| short <= *b + *b / 10)
        .unwrap_or(4320);
    let encoder = match job.encoder {
        Encoder::Cpu => "cpu",
        Encoder::Nvenc => "nvenc",
        Encoder::Qsv => "qsv",
        Encoder::Amf => "amf",
    };
    let codec = match job.codec {
        VideoCodec::H264 => "h264",
        VideoCodec::H265 => "h265",
        VideoCodec::Av1 => "av1",
    };
    let mode = match job.mode {
        ExportMode::Fast => "fast",
        ExportMode::Precise => "precise",
        ExportMode::FitSize => "fit",
    };
    format!("{encoder}/{codec}/{bucket}p/{mode}")
}

/// Seconds the measured speeds give for `job`.
fn model_seconds(job: &Job) -> f64 {
    let pixels = |(w, h, fps): (u32, u32, f64)| w as f64 * h as f64 * fps.max(1.0) * job.seconds;
    let encode = if job.encoder == Encoder::Cpu {
        CPU_PIXELS
    } else {
        GPU_PIXELS
    };
    // HEVC's 10 bits and H.265 out take longer; the corrections learn by how much.
    let codec = match (job.codec, job.encoder) {
        (VideoCodec::H265, _) => 1.6,
        // SVT-AV1 on the processor takes clearly longer than x264.
        (VideoCodec::Av1, Encoder::Cpu) => 3.0,
        (VideoCodec::Av1, _) => 1.2,
        (VideoCodec::H264, _) => 1.0,
    };
    let pass = pixels(job.source) / DECODE_PIXELS + pixels(job.output) * codec / encode;
    pass * if job.two_pass { 1.0 + FIRST_PASS } else { 1.0 }
}

/// How long `job` will take. `corrections`: from the settings, see [`learn`].
pub fn estimate(job: &Job, corrections: &BTreeMap<String, f64>) -> Option<Estimate> {
    if job.seconds <= 0.0 {
        return None;
    }
    if job.mode == ExportMode::Fast {
        let seconds = (job.bytes as f64 / COPY_BYTES_PER_SECOND).max(1.0);
        return Some(Estimate {
            seconds,
            key: None,
            model: seconds,
        });
    }
    let model = model_seconds(job);
    let key = key(job);
    let factor = corrections
        .get(&key)
        .copied()
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1.0);
    Some(Estimate {
        seconds: model * factor + OVERHEAD,
        key: Some(key),
        model,
    })
}

/// After an export: how long it really took corrects the next estimates of
/// its kind (`factor` = real time / the speeds' time, averaged).
pub fn learn(corrections: &mut BTreeMap<String, f64>, estimate: &Estimate, actual: f64) {
    let Some(key) = &estimate.key else { return };
    if estimate.model <= 0.0 || actual <= 0.0 {
        return;
    }
    let measured = ((actual - OVERHEAD).max(0.05) / estimate.model).clamp(0.05, 50.0);
    let next = match corrections.get(key) {
        Some(old) if old.is_finite() && *old > 0.0 => old * (1.0 - ALPHA) + measured * ALPHA,
        _ => measured,
    };
    corrections.insert(key.clone(), next);
}

/// Seconds left of an export under way: its share done tells, once there is
/// enough of it; before that, the estimate less the time gone.
pub fn remaining(estimate: Option<f64>, elapsed: f64, fraction: f64) -> Option<f64> {
    let from_progress = (fraction > 0.05).then_some(elapsed * (1.0 - fraction) / fraction);
    let from_estimate = estimate.map(|e| (e - elapsed).max(1.0));
    match (from_progress, from_estimate) {
        // Moving from the guess to what the progress shows.
        (Some(p), Some(e)) if fraction < 0.3 => {
            let w = ((fraction - 0.05) / 0.25).clamp(0.0, 1.0);
            Some(e * (1.0 - w) + p * w)
        }
        (Some(p), _) => Some(p),
        (None, e) => e,
    }
}

/// "5 с", "40 с", "3 мин", "1 ч 05 мин".
pub fn duration_text(seconds: f64) -> String {
    let s = seconds.max(1.0);
    if s < 10.0 {
        tr!("unit.s", value = s.round() as u64)
    } else if s < 57.5 {
        tr!("unit.s", value = ((s / 5.0).round() * 5.0) as u64)
    } else if s < 3570.0 {
        tr!("timing.min", value = (s / 60.0).round().max(1.0) as u64)
    } else {
        let m = (s / 60.0).round() as u64;
        tr!(
            "timing.hours",
            hours = m / 60,
            minutes = format!("{:02}", m % 60)
        )
    }
}

/// «кодирует NVIDIA», «кодирует процессор», «без перекодирования».
pub fn who(mode: ExportMode, encoder: Encoder) -> String {
    if mode == ExportMode::Fast {
        return i18n::t("timing.copy").into();
    }
    let name = match encoder {
        Encoder::Nvenc => "NVIDIA",
        Encoder::Qsv => "Intel",
        Encoder::Amf => "AMD",
        Encoder::Cpu => i18n::t("timing.cpu"),
    };
    tr!("timing.encodes", name = name)
}

/// «Около 40 с · кодирует NVIDIA».
pub fn line(estimate: &Estimate, mode: ExportMode, encoder: Encoder) -> String {
    tr!(
        "timing.line",
        time = duration_text(estimate.seconds),
        who = who(mode, encoder)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    fn job(mode: ExportMode, encoder: Encoder, size: (u32, u32), fps: f64, seconds: f64) -> Job {
        Job {
            mode,
            encoder,
            codec: VideoCodec::H264,
            seconds,
            source: (size.0, size.1, fps),
            output: (size.0, size.1, fps),
            bytes: 0,
            two_pass: false,
        }
    }

    #[test]
    fn times_read_as_people_say_them() {
        i18n::scoped(Lang::Ru, || {
            assert_eq!(duration_text(0.2), "1 с");
            assert_eq!(duration_text(4.6), "5 с");
            assert_eq!(duration_text(41.0), "40 с");
            assert_eq!(duration_text(58.0), "1 мин");
            assert_eq!(duration_text(181.0), "3 мин");
            assert_eq!(duration_text(3900.0), "1 ч 05 мин");
        });
        i18n::scoped(Lang::En, || {
            assert_eq!(duration_text(41.0), "40 s");
            assert_eq!(duration_text(181.0), "3 min");
            assert_eq!(duration_text(3900.0), "1 h 05 min");
        });
    }

    #[test]
    fn the_line_names_who_encodes() {
        i18n::scoped(Lang::Ru, || {
            let e = Estimate {
                seconds: 41.0,
                key: None,
                model: 41.0,
            };
            assert_eq!(
                line(&e, ExportMode::Precise, Encoder::Nvenc),
                "Около 40 с · кодирует NVIDIA"
            );
            assert_eq!(
                line(&e, ExportMode::Precise, Encoder::Cpu),
                "Около 40 с · кодирует процессор"
            );
            assert_eq!(
                line(&e, ExportMode::Fast, Encoder::Cpu),
                "Около 40 с · без перекодирования"
            );
        });
    }

    #[test]
    fn the_defaults_match_the_measurements() {
        let none = BTreeMap::new();
        let speed = |j: &Job| j.seconds / (estimate(j, &none).unwrap().seconds - OVERHEAD);
        // 1080p60 → 1080p: the processor about ×3, a video card about ×4.5.
        let cpu = speed(&job(
            ExportMode::Precise,
            Encoder::Cpu,
            (1920, 1080),
            60.0,
            60.0,
        ));
        let gpu = speed(&job(
            ExportMode::Precise,
            Encoder::Nvenc,
            (1920, 1080),
            60.0,
            60.0,
        ));
        assert!((2.5..4.0).contains(&cpu), "{cpu}");
        assert!((4.0..5.5).contains(&gpu), "{gpu}");
        // As measured: 720p60 ×7.6 on the processor, 4K60 ×0.83.
        let small = speed(&job(
            ExportMode::Precise,
            Encoder::Cpu,
            (1280, 720),
            60.0,
            30.0,
        ));
        let big = speed(&job(
            ExportMode::Precise,
            Encoder::Cpu,
            (3840, 2160),
            60.0,
            20.0,
        ));
        assert!((6.0..9.0).contains(&small), "{small}");
        assert!((0.7..1.0).contains(&big), "{big}");
        // Two passes: the second as long as one, the first quicker.
        let one = estimate(
            &job(ExportMode::FitSize, Encoder::Cpu, (1920, 1080), 60.0, 60.0),
            &none,
        )
        .unwrap();
        let two = estimate(
            &Job {
                two_pass: true,
                ..job(ExportMode::FitSize, Encoder::Cpu, (1920, 1080), 60.0, 60.0)
            },
            &none,
        )
        .unwrap();
        assert!((two.model / one.model - 1.3).abs() < 1e-9);
    }

    #[test]
    fn the_fast_mode_goes_by_the_bytes() {
        let none = BTreeMap::new();
        let mut j = job(ExportMode::Fast, Encoder::Cpu, (1920, 1080), 60.0, 30.0);
        j.bytes = 2 * 1024 * 1024 * 1024;
        let e = estimate(&j, &none).unwrap();
        assert!((e.seconds - 5.12).abs() < 0.01, "{}", e.seconds);
        assert_eq!(e.key, None);
        j.bytes = 10 * 1024 * 1024;
        assert_eq!(
            estimate(&j, &none).unwrap().seconds,
            1.0,
            "at least a second"
        );
        assert!(
            estimate(&Job { seconds: 0.0, ..j }, &none).is_none(),
            "nothing to estimate"
        );
    }

    #[test]
    fn finished_exports_correct_the_next_estimates() {
        let mut corrections = BTreeMap::new();
        let j = job(
            ExportMode::Precise,
            Encoder::Nvenc,
            (1920, 1080),
            60.0,
            60.0,
        );
        let first = estimate(&j, &corrections).unwrap();
        assert_eq!(first.key.as_deref(), Some("nvenc/h264/1080p/precise"));
        // Twice as slow as thought: the first export is taken as it is.
        learn(
            &mut corrections,
            &first,
            (first.seconds - OVERHEAD) * 2.0 + OVERHEAD,
        );
        assert!((corrections["nvenc/h264/1080p/precise"] - 2.0).abs() < 1e-9);
        let second = estimate(&j, &corrections).unwrap();
        assert!((second.seconds - OVERHEAD - 2.0 * first.model).abs() < 1e-6);
        // Then a running average: one fast export moves it by ALPHA.
        learn(&mut corrections, &second, first.model + OVERHEAD);
        assert!((corrections["nvenc/h264/1080p/precise"] - (2.0 * 0.7 + 1.0 * 0.3)).abs() < 1e-9);
        // Another kind of export is not touched.
        let cpu = estimate(
            &job(ExportMode::Precise, Encoder::Cpu, (1920, 1080), 60.0, 60.0),
            &corrections,
        )
        .unwrap();
        assert!((cpu.seconds - OVERHEAD - cpu.model).abs() < 1e-9);
        // Copying learns nothing.
        let fast = estimate(
            &Job {
                bytes: 1 << 30,
                ..job(ExportMode::Fast, Encoder::Cpu, (1920, 1080), 60.0, 60.0)
            },
            &corrections,
        )
        .unwrap();
        learn(&mut corrections, &fast, 99.0);
        assert_eq!(corrections.len(), 1);
    }

    #[test]
    fn sizes_fall_into_buckets() {
        let k = |w, h| key(&job(ExportMode::Precise, Encoder::Cpu, (w, h), 30.0, 1.0));
        assert_eq!(k(1920, 1080), "cpu/h264/1080p/precise");
        assert_eq!(
            k(1080, 1920),
            "cpu/h264/1080p/precise",
            "upright phone video"
        );
        assert_eq!(k(1280, 720), "cpu/h264/720p/precise");
        assert_eq!(k(3840, 2160), "cpu/h264/2160p/precise");
        assert_eq!(k(2560, 1080), "cpu/h264/1080p/precise");
    }

    #[test]
    fn time_left_moves_from_the_guess_to_the_progress() {
        assert_eq!(remaining(Some(40.0), 2.0, 0.0), Some(38.0));
        assert_eq!(remaining(None, 2.0, 0.0), None);
        // Half done in 10 s: 10 s more.
        assert_eq!(remaining(Some(100.0), 10.0, 0.5), Some(10.0));
        let early = remaining(Some(40.0), 3.0, 0.1).unwrap();
        assert!(early > 27.0 && early < 37.0, "{early}");
    }
}
