//! Time formatting.

/// `1:02:03.456`, or `02:03.456` below one hour.
pub fn timecode(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{ms:03}")
    } else {
        format!("{m:02}:{s:02}.{ms:03}")
    }
}

/// A short label for ruler ticks: `мм:сс` at steps of a second or more,
/// tenths (`мм:сс.д`) at steps from 0.1 s, milliseconds below that.
pub fn tick_label(seconds: f64, step: f64) -> String {
    let full = timecode(seconds);
    // A little under the step: 0.1 made of sums is 0.09999…
    if step >= 1.0 - 1e-9 {
        full[..full.len() - 4].to_string()
    } else if step >= 0.1 - 1e-9 {
        full[..full.len() - 2].to_string()
    } else {
        full
    }
}

/// The ruler's steps: 1, 2 and 5 × 10ⁿ seconds, from a millisecond up.
pub fn ruler_steps() -> impl Iterator<Item = f64> {
    (-3..=6).flat_map(|n| [1.0, 2.0, 5.0].map(|k| k * 10f64.powi(n)))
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
        let room = |step: f64| tick_label(3599.999, step).chars().count() as f64 * 7.0 + 12.0;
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
}
