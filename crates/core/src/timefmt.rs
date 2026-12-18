//! Time formatting: positions in frames (`мм:сс:кк`) or in milliseconds
//! (`мм:сс.ммм`), as Settings → Playback → «Формат времени» says.
//!
//! A file with a constant frame rate is counted in frames: the rate is kept
//! as ffprobe gives it (30000/1001, not 29.97), a frame's number is exact and
//! so is its time. The seconds are real ones, and the frames are counted
//! within each second, from 0 to the rate rounded up less one (no drop-frame
//! numbering: 29.97 fps counts 0–29, and now and then a second has 29 frames
//! instead of 30). A variable frame rate has no frame grid: such a file is
//! always shown in milliseconds.

use std::cell::Cell;

/// «Формат времени».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Style {
    /// `мм:сс:кк`.
    #[default]
    Frames,
    /// `мм:сс.ммм`.
    Millis,
}

impl From<String> for Style {
    /// An unknown word reads as the default.
    fn from(s: String) -> Self {
        if s == "millis" {
            Self::Millis
        } else {
            Self::Frames
        }
    }
}

impl From<Style> for String {
    fn from(s: Style) -> Self {
        match s {
            Style::Frames => "frames",
            Style::Millis => "millis",
        }
        .into()
    }
}

/// A frame rate as a fraction: 30000/1001, 60/1.
pub type Rate = (u32, u32);

/// How positions are written: the open file's frame rate (`None`: variable,
/// or no file), the style chosen, and whether hours are shown (the file is
/// an hour long or longer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Clock {
    pub rate: Option<Rate>,
    pub style: Style,
    pub hours: bool,
}

impl Clock {
    /// The frame rate positions are counted in, or `None` for milliseconds.
    pub fn frames(self) -> Option<Rate> {
        self.rate.filter(|_| self.style == Style::Frames)
    }
}

thread_local! {
    static CLOCK: Cell<Clock> = const {
        Cell::new(Clock {
            rate: None,
            style: Style::Frames,
            hours: false,
        })
    };
}

/// The clock the interface writes positions with (on this thread; others
/// write milliseconds).
pub fn clock() -> Clock {
    CLOCK.with(Cell::get)
}

/// Sets [`clock`] for the open file: done by the window every frame.
pub fn set_clock(clock: Clock) {
    CLOCK.with(|c| c.set(clock));
}

/// `f` with positions written by `clock`, then the clock as it was.
pub fn with_clock<R>(clock: Clock, f: impl FnOnce() -> R) -> R {
    let before = self::clock();
    set_clock(clock);
    let out = f();
    set_clock(before);
    out
}

/// A fraction of a frame rate, from ffprobe's `30000/1001`; `None` for
/// `0/0` or anything unreadable.
pub fn rate_of(text: &str) -> Option<Rate> {
    let (num, den) = text.trim().split_once(['/', ':'])?;
    let (num, den): (u64, u64) = (num.trim().parse().ok()?, den.trim().parse().ok()?);
    if num == 0 || den == 0 {
        return None;
    }
    // 2997/100 and 30000/1001 are kept; huge ones are brought down.
    let g = gcd(num, den);
    let (num, den) = (num / g, den / g);
    (num <= u64::from(u32::MAX) && den <= u64::from(u32::MAX)).then_some((num as u32, den as u32))
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Frames counted in a second: the rate rounded (30 for 29.97).
pub fn base(rate: Rate) -> i64 {
    (f64::from(rate.0) / f64::from(rate.1)).round().max(1.0) as i64
}

/// The number of the frame at `seconds` (the nearest one).
pub fn frame_of(seconds: f64, rate: Rate) -> i64 {
    (seconds.max(0.0) * f64::from(rate.0) / f64::from(rate.1)).round() as i64
}

/// The time of frame `n`, exact to the rate.
pub fn time_of(n: i64, rate: Rate) -> f64 {
    n.max(0) as f64 * f64::from(rate.1) / f64::from(rate.0)
}

/// The second frame `n` is shown in.
fn second_of(n: i64, rate: Rate) -> i64 {
    n * i64::from(rate.1) / i64::from(rate.0)
}

/// The first frame shown in second `s`.
fn first_of(s: i64, rate: Rate) -> i64 {
    let (num, den) = (i64::from(rate.0), i64::from(rate.1));
    (s * num + den - 1) / den
}

/// Frame `n` as (whole seconds, frame within that second).
pub fn split(n: i64, rate: Rate) -> (i64, i64) {
    let s = second_of(n.max(0), rate);
    (s, n.max(0) - first_of(s, rate))
}

/// The digits a frame within a second takes: 2 up to 100 fps, 3 above.
fn frame_digits(rate: Rate) -> usize {
    if base(rate) > 100 { 3 } else { 2 }
}

/// `мм:сс` or `ч:мм:сс` of whole seconds.
fn clock_text(s: i64, hours: bool) -> String {
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 || hours {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// A position as the [`clock`] writes it: `02:03:17` (frames) or
/// `02:03.456` (milliseconds); hours in front when the file has them or
/// the position is past one.
pub fn timecode(seconds: f64) -> String {
    timecode_with(seconds, clock())
}

/// [`timecode`] by a given clock.
pub fn timecode_with(seconds: f64, clock: Clock) -> String {
    if let Some(rate) = clock.frames() {
        let (s, f) = split(frame_of(seconds, rate), rate);
        let digits = frame_digits(rate);
        return format!("{}:{f:0digits$}", clock_text(s, clock.hours));
    }
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let (s, ms) = ((ms / 1000) as i64, ms % 1000);
    format!("{}.{ms:03}", clock_text(s, clock.hours))
}

/// A short label for ruler ticks: `мм:сс` at steps of a second or more.
/// Below that, counted in frames: `:12`, `:24` between the seconds, `мм:сс`
/// on them; in milliseconds: tenths (`мм:сс.д`) at steps from 0.1 s,
/// milliseconds below that.
pub fn tick_label(seconds: f64, step: f64) -> String {
    let c = clock();
    // A little under the step: 0.1 made of sums is 0.09999…
    if step >= 1.0 - 1e-9 {
        let s = (seconds.max(0.0) + 0.0005).floor() as i64;
        return clock_text(s, c.hours);
    }
    if let Some(rate) = c.frames() {
        let (s, f) = split(frame_of(seconds, rate), rate);
        if f == 0 {
            return clock_text(s, c.hours);
        }
        let digits = frame_digits(rate);
        return format!(":{f:0digits$}");
    }
    let full = timecode_with(seconds, c);
    if step >= 0.1 - 1e-9 {
        full[..full.len() - 2].to_string()
    } else {
        full
    }
}

/// The widest label of [`tick_label`] at `step`, to keep labels apart.
pub fn widest_tick_label(step: f64) -> String {
    let c = clock();
    let last = if c.hours { 35999.999 } else { 3599.999 };
    if step < 1.0 - 1e-9 && c.frames().is_some() {
        // The whole seconds are written in full there.
        return clock_text(last as i64, c.hours);
    }
    tick_label(last, step)
}

/// The ruler's steps, in seconds. Counted in frames: below a second whole
/// numbers of frames that go evenly into a second (12 and 6 at 24 fps), then
/// 1, 2 and 5 × 10ⁿ seconds; in milliseconds 1, 2 and 5 × 10ⁿ from a
/// millisecond up.
pub fn ruler_steps() -> impl Iterator<Item = f64> {
    let frames: Vec<f64> = match clock().frames() {
        Some(rate) => {
            let b = base(rate);
            (1..b)
                .filter(|k| b % k == 0)
                .map(|k| time_of(k, rate))
                .collect()
        }
        None => Vec::new(),
    };
    let from = if frames.is_empty() { -3 } else { 0 };
    frames
        .into_iter()
        .chain((from..=6).flat_map(|n| [1.0, 2.0, 5.0].map(|k| k * 10f64.powi(n))))
}

/// Short ticks between two labelled ones at `step`: five, or at a step of
/// frames as many as go into it evenly (a step of 12 frames has 4 of 3).
pub fn minor_per_major(step: f64) -> i64 {
    match clock().frames() {
        Some(rate) if step < 1.0 - 1e-9 => {
            let k = frame_of(step, rate).max(1);
            [5, 4, 3, 2, 1]
                .into_iter()
                .find(|d| k % d == 0)
                .unwrap_or(1)
        }
        _ => 5,
    }
}

/// A position typed by hand, in seconds: `мм:сс:кк` (or `ч:мм:сс:кк`) when
/// counted in frames, `мм:сс.ммм`, `ч:мм:сс.ммм`, `мм:сс`, plain seconds
/// (`75`, `75,5`), or a frame number (`2218f`, also with the Russian letter
/// for «кадр»). `None` for anything else, and a frame past its second.
pub fn parse(text: &str) -> Option<f64> {
    parse_with(text, clock())
}

/// [`parse`] by a given clock.
pub fn parse_with(text: &str, clock: Clock) -> Option<f64> {
    let t: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    if t.is_empty() {
        return None;
    }
    let number = |s: &str| -> Option<f64> {
        let v: f64 = s.replace(',', ".").parse().ok()?;
        (v.is_finite() && v >= 0.0).then_some(v)
    };
    let whole = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    // A frame number: «2218f», or the Cyrillic «к».
    if let Some(n) = t.strip_suffix(['f', '\u{43a}']) {
        let rate = clock.rate?;
        return Some(time_of(whole(n)?, rate));
    }
    if !t.contains(':') {
        return number(&t);
    }
    let parts: Vec<&str> = t.split(':').collect();
    let last = *parts.last()?;
    if last.contains(['.', ',']) || clock.frames().is_none() || parts.len() == 2 {
        // Clock time: [ч:]мм:сс[.ммм].
        let (h, m, s) = match parts.as_slice() {
            [m, s] => (0, whole(m)?, number(s)?),
            [h, m, s] => (whole(h)?, whole(m)?, number(s)?),
            _ => return None,
        };
        if s >= 60.0 || (parts.len() == 3 && m >= 60) {
            return None;
        }
        return Some((h * 3600 + m * 60) as f64 + s);
    }
    // Frames: [ч:]мм:сс:кк.
    let rate = clock.frames()?;
    let (h, m, s, f) = match parts.as_slice() {
        [m, s, f] => (0, whole(m)?, whole(s)?, whole(f)?),
        [h, m, s, f] => (whole(h)?, whole(m)?, whole(s)?, whole(f)?),
        _ => return None,
    };
    if s >= 60 || (parts.len() == 4 && m >= 60) {
        return None;
    }
    let second = h * 3600 + m * 60 + s;
    let n = first_of(second, rate) + f;
    // A frame number past the frames of that second is a typing slip.
    if split(n, rate).0 != second {
        return None;
    }
    Some(time_of(n, rate))
}

/// The length of a selection: «12,3 с (295 кадров)» counted in frames,
/// «12,3 с» in milliseconds.
pub fn length_text(seconds: f64) -> String {
    let text = crate::i18n::seconds(seconds);
    match clock().frames() {
        Some(rate) => {
            let n = frame_of(seconds, rate);
            crate::tr!(
                "time.length_frames",
                seconds = text,
                frames = crate::trn!("time.frames", n)
            )
        }
        None => text,
    }
}

/// The ruler's step at `pixels_per_second`: the shortest of [`ruler_steps`]
/// whose ticks are at least `min_gap` apart and leave room for their labels,
/// `room(step)` wide each (the widest label at that step and a gap), so no
/// two labels ever touch.
pub fn ruler_step(pixels_per_second: f64, min_gap: f64, room: impl Fn(f64) -> f64) -> f64 {
    let mut last = 1.0;
    for step in ruler_steps() {
        last = step;
        let gap = step * pixels_per_second;
        if gap >= min_gap && gap >= room(step) {
            return step;
        }
    }
    last
}
/// A rough duration for "time left" labels.
pub fn rough(seconds: f64) -> String {
    let s = seconds.max(0.0).ceil() as u64;
    if s >= 3600 {
        crate::tr!(
            "time.rough_h",
            h = s / 3600,
            m = format!("{:02}", s / 60 % 60)
        )
    } else if s >= 60 {
        crate::tr!("time.rough_m", m = s / 60, s = format!("{:02}", s % 60))
    } else {
        crate::tr!("time.rough_s", s = s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(timecode(0.0), "00:00.000");
        assert_eq!(timecode(62.5), "01:02.500");
        assert_eq!(timecode(3723.456), "1:02:03.456");
        assert_eq!(timecode(59.9999), "01:00.000");
        assert_eq!(tick_label(62.0, 2.0), "01:02");
        assert_eq!(tick_label(62.0, 1.0), "01:02");
        assert_eq!(tick_label(62.5, 0.5), "01:02.5");
        assert_eq!(tick_label(62.3, 0.1), "01:02.3");
        assert_eq!(tick_label(62.35, 0.05), "01:02.350");
        assert_eq!(tick_label(3723.0, 10.0), "1:02:03");
        assert_eq!(tick_label(3723.2, 0.2), "1:02:03.2");
        assert_eq!(tick_label(0.001, 0.001), "00:00.001");
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert_eq!(rough(75.2), "1 мин 16 с")
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || {
            assert_eq!(rough(75.2), "1 min 16 s")
        });
    }

    /// The step is 1, 2 or 5 × 10ⁿ, the shortest that keeps the labels 80
    /// pixels apart and clear of each other, at every zoom.
    #[test]
    fn the_ruler_step_keeps_labels_apart() {
        // A label is about 7 pixels a character, drawn 4 right of its tick, and
        // needs 8 more before the next one.
        let room = |step: f64| widest_tick_label(step).chars().count() as f64 * 7.0 + 12.0;
        let steps: Vec<f64> = ruler_steps().collect();
        let mut pps = 0.0004;
        while pps < 2_000_000.0 {
            let step = ruler_step(pps, 80.0, room);
            let gap = step * pps;
            if step < *steps.last().unwrap() {
                assert!(gap >= 80.0 && gap >= room(step), "{pps}: {step}");
            }
            let mantissa = step / 10f64.powf(step.log10().floor());
            assert!(
                [1.0, 2.0, 5.0].iter().any(|m| (m - mantissa).abs() < 1e-6),
                "{step}"
            );
            // The shortest: the step before it would crowd the labels.
            if let Some(k) = steps
                .iter()
                .position(|s| (*s - step).abs() < 1e-12)
                .filter(|k| *k > 0)
            {
                let before = steps[k - 1];
                assert!(
                    before * pps < 80.0 || before * pps < room(before),
                    "{pps}: {before} would do"
                );
            }
            // Labels one after another never overlap.
            let width = room(step) - 12.0;
            for i in 0..20 {
                let x = i as f64 * gap;
                assert!(x + 4.0 + width < x + gap, "{pps}: {step}");
            }
            pps *= 1.37;
        }
    }

    fn frames(num: u32, den: u32) -> Clock {
        Clock {
            rate: Some((num, den)),
            style: Style::Frames,
            hours: false,
        }
    }

    #[test]
    fn positions_in_frames_at_common_rates() {
        // 24 fps: frame 2218 is 92 s and 10 frames.
        let c24 = frames(24, 1);
        assert_eq!(timecode_with(time_of(2218, (24, 1)), c24), "01:32:10");
        assert_eq!(timecode_with(0.0, c24), "00:00:00");
        assert_eq!(timecode_with(time_of(23, (24, 1)), c24), "00:00:23");
        assert_eq!(timecode_with(1.0, c24), "00:01:00");
        // 30 and 60 fps.
        assert_eq!(timecode_with(62.5, frames(30, 1)), "01:02:15");
        assert_eq!(timecode_with(62.5, frames(60, 1)), "01:02:30");
        assert_eq!(
            timecode_with(time_of(59, (60, 1)), frames(60, 1)),
            "00:00:59"
        );
        // 59.94: counted 0–59 within real seconds, no drop-frame.
        let ntsc = (60000, 1001);
        let c = frames(ntsc.0, ntsc.1);
        assert_eq!(timecode_with(time_of(59, ntsc), c), "00:00:59");
        assert_eq!(timecode_with(time_of(60, ntsc), c), "00:01:00");
        for n in 0..200_000 {
            let (s, f) = split(n, ntsc);
            assert!((0..60).contains(&f), "{n}: {f}");
            assert_eq!(s, time_of(n, ntsc).floor() as i64, "{n}");
        }
        // An hour long file: hours always in front; a long position too.
        let long = Clock { hours: true, ..c24 };
        assert_eq!(timecode_with(62.0, long), "0:01:02:00");
        assert_eq!(timecode_with(3723.5, c24), "1:02:03:12");
        // Variable rate or the millisecond style: as before.
        let millis = Clock {
            style: Style::Millis,
            ..c24
        };
        assert_eq!(timecode_with(62.5, millis), "01:02.500");
        let vfr = Clock { rate: None, ..c24 };
        assert_eq!(timecode_with(62.5, vfr), "01:02.500");
        assert_eq!(
            timecode_with(62.5, Clock { hours: true, ..vfr }),
            "0:01:02.500"
        );
    }

    #[test]
    fn typed_positions() {
        let c24 = frames(24, 1);
        let at = |t: &str| parse_with(t, c24);
        assert_eq!(at("01:32:10"), Some(time_of(2218, (24, 1))));
        assert_eq!(at("2218f"), Some(time_of(2218, (24, 1))));
        assert_eq!(at("2218F"), Some(time_of(2218, (24, 1))));
        assert_eq!(at("2218\u{43a}"), Some(time_of(2218, (24, 1))));
        assert_eq!(at("01:32.5"), Some(92.5));
        assert_eq!(at("01:32,5"), Some(92.5));
        assert_eq!(at("1:01:32.250"), Some(3692.25));
        assert_eq!(at("01:32"), Some(92.0));
        assert_eq!(at("92"), Some(92.0));
        assert_eq!(at("92,5"), Some(92.5));
        assert_eq!(at("1:00:00:00"), Some(3600.0));
        assert_eq!(at("00:00:24"), None, "24 fps has frames 0–23");
        assert_eq!(at("00:61:00"), None);
        assert_eq!(at("abc"), None);
        assert_eq!(at(""), None);
        assert_eq!(at("-5"), None);
        // In milliseconds three parts are hours, minutes, seconds.
        let millis = Clock {
            style: Style::Millis,
            ..c24
        };
        assert_eq!(parse_with("1:02:03", millis), Some(3723.0));
        // Frames are still understood there.
        assert_eq!(parse_with("48f", millis), Some(2.0));
        // Without a frame rate (variable): no frame numbers.
        let vfr = Clock { rate: None, ..c24 };
        assert_eq!(parse_with("48f", vfr), None);
        assert_eq!(parse_with("01:02.500", vfr), Some(62.5));
        // What is written reads back as the same frame, at every rate.
        for rate in [
            (24, 1),
            (30, 1),
            (60000, 1001),
            (60, 1),
            (30000, 1001),
            (25, 1),
        ] {
            let c = frames(rate.0, rate.1);
            for n in [0, 1, 29, 59, 1799, 2218, 107_892, 215_784] {
                let text = timecode_with(time_of(n, rate), c);
                let back = parse_with(&text, c).unwrap();
                assert_eq!(frame_of(back, rate), n, "{rate:?} {text}");
            }
        }
    }

    #[test]
    fn rates_from_ffprobe() {
        assert_eq!(rate_of("30000/1001"), Some((30000, 1001)));
        assert_eq!(rate_of("60/1"), Some((60, 1)));
        assert_eq!(rate_of("120/2"), Some((60, 1)));
        assert_eq!(rate_of("0/0"), None);
        assert_eq!(rate_of(""), None);
        assert_eq!(base((30000, 1001)), 30);
        assert_eq!(base((60000, 1001)), 60);
        assert_eq!(base((24000, 1001)), 24);
    }

    #[test]
    fn the_ruler_counts_frames_below_a_second() {
        with_clock(frames(24, 1), || {
            let steps: Vec<f64> = ruler_steps().collect();
            assert!((steps[0] - 1.0 / 24.0).abs() < 1e-12);
            assert!(steps.iter().any(|s| (s - 0.5).abs() < 1e-12), "12 frames");
            assert!(
                !steps
                    .iter()
                    .any(|s| *s < 1.0 && (s * 24.0).fract().abs() > 1e-9)
            );
            assert_eq!(tick_label(0.5, 0.5), ":12");
            assert_eq!(tick_label(1.0, 0.5), "00:01");
            assert_eq!(tick_label(time_of(1, (24, 1)), time_of(1, (24, 1))), ":01");
            assert_eq!(widest_tick_label(0.5), "59:59");
            assert_eq!(minor_per_major(0.5), 4);
            assert_eq!(minor_per_major(time_of(1, (24, 1))), 1);
            assert_eq!(minor_per_major(2.0), 5);
        });
        // Milliseconds: as before.
        let steps: Vec<f64> = ruler_steps().collect();
        assert!((steps[0] - 0.001).abs() < 1e-12);
    }

    #[test]
    fn a_selection_length_has_its_frames() {
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            with_clock(frames(24, 1), || {
                assert_eq!(length_text(12.3), "12,3 с (295 кадров)");
                assert_eq!(length_text(1.0 / 24.0), "0,0 с (1 кадр)");
            });
            assert_eq!(length_text(12.3), "12,3 с");
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || {
            with_clock(frames(24, 1), || {
                assert_eq!(length_text(2.0), "2.0 s (48 frames)");
            });
        });
    }
}
