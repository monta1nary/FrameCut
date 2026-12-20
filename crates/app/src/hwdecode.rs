//! Decoding the picture on the video card while playing (Settings →
//! «Аппаратное декодирование превью»).
//!
//! «Авто» decodes on the processor until the card has been measured for the
//! file's kind of video. That happens once per kind and run of the program,
//! in the background, after a playback's first picture is decoded: the time
//! to the first picture is taken once on the processor and once on the card.
//! From then on «Авто» uses the card for that kind only where it gave a
//! picture no later than the processor and within [`SLOW_MS`]. A card that
//! gives no picture at all is not tried again for that kind, whatever the
//! setting.

use std::sync::Mutex;
use std::time::Instant;

use framecut_core::config::HwDecode;
use framecut_core::decode::VideoPipe;
use framecut_core::process::lock;
use framecut_core::{CancelToken, FfTools, MediaInfo};

use crate::trace::trace;

/// Slower than this to the first picture, the card is not used by «Авто».
pub const SLOW_MS: f64 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Measuring,
    Measured {
        card_ms: f64,
        cpu_ms: Option<f64>,
    },
    /// The card gave no picture.
    Broken,
}

/// What is known per kind of video, for this run of the program.
static VERDICTS: Mutex<Vec<(String, Verdict)>> = Mutex::new(Vec::new());

fn get(kind: &str) -> Option<Verdict> {
    lock(&VERDICTS)
        .iter()
        .find(|(k, _)| k == kind)
        .map(|(_, v)| *v)
}

fn set(kind: &str, verdict: Verdict) {
    let mut all = lock(&VERDICTS);
    match all.iter_mut().find(|(k, _)| k == kind) {
        Some((_, v)) => *v = verdict,
        None => all.push((kind.to_string(), verdict)),
    }
}

/// What the card is measured for: the codec and the pixel format (8 or 10
/// bit, 4:2:0 or 4:4:4 decode differently on a card).
pub fn kind(info: &MediaInfo) -> String {
    format!("{} {}", info.video.codec, info.video.pix_fmt)
}

/// Whether «Авто» decodes on the card, given the time each took to the
/// first picture (`None`: it gave none).
pub fn auto_uses_card(card_ms: Option<f64>, cpu_ms: Option<f64>) -> bool {
    match (card_ms, cpu_ms) {
        (Some(card), Some(cpu)) => card <= SLOW_MS && card <= cpu,
        // Only the card decodes it.
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Whether a playback of `kind` decodes on the card with the setting `mode`.
pub fn wanted(mode: HwDecode, kind: &str) -> bool {
    let verdict = get(kind);
    match mode {
        HwDecode::Off => false,
        HwDecode::On => verdict != Some(Verdict::Broken),
        HwDecode::Auto => {
            matches!(verdict, Some(Verdict::Measured { card_ms, cpu_ms }) if auto_uses_card(Some(card_ms), cpu_ms))
        }
    }
}

/// The card gave no picture for `kind`: it is not tried again in this run.
pub fn failed(kind: &str) {
    trace!("hwdecode: no picture from the video card for {kind}");
    set(kind, Verdict::Broken);
}

/// How much longer than the processor the card took to the first picture of
/// `kind`, as measured; `None` before it was.
pub fn extra_ms(kind: &str) -> Option<f64> {
    match get(kind) {
        Some(Verdict::Measured { card_ms, cpu_ms }) => {
            Some(cpu_ms.map_or(card_ms, |cpu| (card_ms - cpu).max(0.0)))
        }
        _ => None,
    }
}

/// With `mode` not Off and `kind` not measured yet: measures it in the
/// background, at `t` and at the playback's `size` and `fps`.
pub fn measure_once(
    mode: HwDecode,
    tools: &FfTools,
    info: &std::sync::Arc<MediaInfo>,
    t: f64,
    out: framecut_core::decode::Out,
    fps: f64,
) {
    if mode == HwDecode::Off {
        return;
    }
    let kind = kind(info);
    {
        let mut all = lock(&VERDICTS);
        if all.iter().any(|(k, _)| *k == kind) {
            return;
        }
        all.push((kind.clone(), Verdict::Measuring));
    }
    let (tools, info) = (tools.clone(), info.clone());
    let _ = std::thread::Builder::new().name("hwdecode measure".into()).spawn(move || {
        let first_picture = |card: bool| {
            let started = Instant::now();
            let cancel = CancelToken::new();
            let mut pipe = VideoPipe::spawn(&tools, &info, t, out, fps, card, &cancel).ok()?;
            pipe.next_frame()?;
            Some(started.elapsed().as_secs_f64() * 1000.0)
        };
        let cpu_ms = first_picture(false);
        let card_ms = first_picture(true);
        let verdict = match card_ms {
            Some(card_ms) => Verdict::Measured { card_ms, cpu_ms },
            None => Verdict::Broken,
        };
        // A failure seen meanwhile by a playback stands.
        if get(&kind) == Some(Verdict::Measuring) {
            set(&kind, verdict);
        }
        let ms = |v: Option<f64>| v.map_or("no picture".to_string(), |v| format!("{v:.0} ms"));
        crate::perf::log(format_args!(
            "hwaccel measured for {kind}: card {}, processor {}, hwaccel_init_ms={} -> Auto uses the {}",
            ms(card_ms),
            ms(cpu_ms),
            extra_ms(&kind).map_or("n/a".to_string(), |v| format!("{v:.0}")),
            if auto_uses_card(card_ms, cpu_ms) { "card" } else { "processor" },
        ));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_takes_the_card_only_when_it_starts_fast() {
        // As fast as the processor or faster, and quick: the card.
        assert!(auto_uses_card(Some(120.0), Some(150.0)));
        assert!(auto_uses_card(Some(150.0), Some(150.0)));
        // Slower than the processor, or slow in itself: the processor.
        assert!(!auto_uses_card(Some(180.0), Some(150.0)));
        assert!(!auto_uses_card(Some(450.0), Some(900.0)));
        // No picture from the card: the processor; only from the card: the card.
        assert!(!auto_uses_card(None, Some(150.0)));
        assert!(auto_uses_card(Some(900.0), None));
    }

    #[test]
    fn the_setting_and_what_was_measured_decide() {
        let (fast, slow, broken, unknown) = (
            "test-fast yuv420p",
            "test-slow yuv420p",
            "test-broken yuv420p",
            "test-unknown yuv420p",
        );
        set(
            fast,
            Verdict::Measured {
                card_ms: 90.0,
                cpu_ms: Some(200.0),
            },
        );
        set(
            slow,
            Verdict::Measured {
                card_ms: 520.0,
                cpu_ms: Some(200.0),
            },
        );
        failed(broken);
        // Auto: the card only where it was measured fast; not before it was.
        assert!(wanted(HwDecode::Auto, fast));
        assert!(!wanted(HwDecode::Auto, slow));
        assert!(!wanted(HwDecode::Auto, broken));
        assert!(!wanted(HwDecode::Auto, unknown));
        // On: always, unless the card gave nothing; Off: never.
        assert!(wanted(HwDecode::On, slow) && wanted(HwDecode::On, unknown));
        assert!(!wanted(HwDecode::On, broken));
        assert!(!wanted(HwDecode::Off, fast));
        assert_eq!(extra_ms(slow), Some(320.0));
        assert_eq!(extra_ms(fast), Some(0.0));
        assert_eq!(extra_ms(unknown), None);
    }
}
