//! The playback speed under the preview: a slider of fixed steps from 0.1×
//! to 10× with a field for any speed between, the sound kept at its pitch up
//! to 4× and off above.

/// The slowest and the fastest speed.
pub const MIN: f64 = 0.1;
pub const MAX: f64 = 10.0;
/// Typed speeds are rounded to this.
pub const STEP: f64 = 0.05;
/// The slider's steps, evenly apart on it whatever their values; the knob
/// stops on them, J and L go from one to the next.
pub const SCALE: [f64; 8] = [0.1, 0.25, 0.5, 1.0, 1.5, 2.0, 4.0, 10.0];
/// Marks drawn on the slider: every step.
pub const MARKS: [f64; 8] = SCALE;
/// Above this speed playback is silent: the sound would only be chopped up.
pub const MAX_SOUNDING: f64 = 4.0;

/// Whether playback at `speed` has sound.
pub fn sounds_at(speed: f64) -> bool {
    speed <= MAX_SOUNDING + 1e-9
}

/// `v` within [`MIN`]..=[`MAX`], on the [`STEP`] grid.
pub fn fit(v: f64) -> f64 {
    let v = if v.is_finite() { v } else { 1.0 };
    let stepped = (v / STEP).round() * STEP;
    // 0.1 is not on the grid of 0.05 counted from 0 only by rounding.
    ((stepped * 1000.0).round() / 1000.0).clamp(MIN, MAX)
}

/// A speed typed by hand: "1.5", "1,5", "1,5x", "1,5×", "150%", "150 %".
/// Within range and on the grid; `None` for anything else.
pub fn parse(text: &str) -> Option<f64> {
    let t: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{202f}')
        .map(|c| if c == ',' { '.' } else { c })
        .collect::<String>()
        .to_lowercase();
    let (number, percent) = if let Some(n) = t.strip_suffix('%') {
        (n, true)
    } else {
        // «×», a Latin x, or the Cyrillic letter that looks the same.
        let n = t.strip_suffix(['×', 'x', '\u{445}']).unwrap_or(&t);
        (n, false)
    };
    let v: f64 = number.parse().ok().filter(|v: &f64| v.is_finite())?;
    let v = if percent { v / 100.0 } else { v };
    (v > 0.0).then(|| fit(v))
}

/// "1,0×", "0,5×", "1,25×" (in English "1.25×").
pub fn label(speed: f64) -> String {
    let s = crate::i18n::decimal_trimmed(speed, 2);
    // At least one decimal: «1,0×», not «1×».
    let s = if s.contains([',', '.']) {
        s
    } else {
        crate::i18n::decimal(speed, 1)
    };
    format!("{s}×")
}

/// Where `speed` sits on the slider, 0..=1. The steps of [`SCALE`] are evenly
/// apart; a speed between two of them sits between them in proportion.
pub fn slider_fraction(speed: f64) -> f64 {
    let v = fit(speed);
    let last = SCALE.len() - 1;
    let i = SCALE.windows(2).position(|w| v <= w[1]).unwrap_or(last - 1);
    let (lo, hi) = (SCALE[i], SCALE[i + 1]);
    let within = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    ((i as f64 + within) / last as f64).clamp(0.0, 1.0)
}

/// The step nearest to a place on the slider: the knob goes from step to step.
pub fn from_slider(fraction: f64) -> f64 {
    let last = SCALE.len() - 1;
    let i = (fraction.clamp(0.0, 1.0) * last as f64).round() as usize;
    SCALE[i.min(last)]
}

/// The next step above `speed` (L); [`MAX`] stays.
pub fn step_up(speed: f64) -> f64 {
    SCALE
        .iter()
        .copied()
        .find(|&m| m > speed + 1e-9)
        .unwrap_or(MAX)
}

/// The next step below `speed` (J); [`MIN`] stays.
pub fn step_down(speed: f64) -> f64 {
    SCALE
        .iter()
        .rev()
        .copied()
        .find(|&m| m < speed - 1e-9)
        .unwrap_or(MIN)
}

/// The `atempo` factors that make `tempo` together: one filter takes 0.5–2,
/// a slower or faster tempo is a chain (0.25 = 0.5 · 0.5). Empty for 1×.
pub fn atempo_chain(tempo: f64) -> Vec<f64> {
    let mut left = if tempo.is_finite() && tempo > 0.0 {
        tempo
    } else {
        1.0
    };
    let mut chain = Vec::new();
    while left > 2.0 + 1e-9 {
        chain.push(2.0);
        left /= 2.0;
    }
    while left < 0.5 - 1e-9 {
        chain.push(0.5);
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-9 {
        chain.push(left);
    }
    chain
}

/// The chain as a filter: `atempo=2.0000,atempo=1.5000`; empty for 1×.
pub fn atempo_filter(tempo: f64) -> String {
    atempo_chain(tempo)
        .iter()
        .map(|f| format!("atempo={f:.4}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_speeds() {
        assert_eq!(parse("1.5"), Some(1.5));
        assert_eq!(parse("1,5"), Some(1.5));
        assert_eq!(parse("1,5x"), Some(1.5));
        assert_eq!(parse("1,5×"), Some(1.5));
        assert_eq!(parse("150%"), Some(1.5));
        assert_eq!(parse("150 %"), Some(1.5));
        assert_eq!(parse("1.23"), Some(1.25), "on the 0.05 grid");
        assert_eq!(parse("3"), Some(3.0), "between steps is kept");
        assert_eq!(parse("10"), Some(10.0));
        assert_eq!(parse("25"), Some(MAX), "kept within 10×");
        assert_eq!(parse("0.1"), Some(0.1));
        assert_eq!(parse("0.01"), Some(MIN));
        assert_eq!(parse("1000%"), Some(10.0));
        assert_eq!(parse("0"), None);
        assert_eq!(parse("быстро"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn labels_have_a_decimal() {
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert_eq!(label(1.0), "1,0×");
            assert_eq!(label(0.5), "0,5×");
            assert_eq!(label(1.25), "1,25×");
            assert_eq!(label(10.0), "10,0×");
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || assert_eq!(label(1.5), "1.5×"));
    }

    #[test]
    fn the_steps_are_evenly_apart() {
        let last = (SCALE.len() - 1) as f64;
        for (i, &m) in SCALE.iter().enumerate() {
            assert!((slider_fraction(m) - i as f64 / last).abs() < 1e-9, "{m}");
            assert_eq!(from_slider(i as f64 / last), m);
        }
        assert_eq!(slider_fraction(MIN), 0.0);
        assert_eq!(slider_fraction(MAX), 1.0);
        assert_eq!(slider_fraction(0.01), 0.0);
        assert_eq!(slider_fraction(50.0), 1.0);
    }

    #[test]
    fn the_knob_goes_to_the_nearest_step() {
        let step = 1.0 / (SCALE.len() - 1) as f64;
        let one = slider_fraction(1.0);
        assert_eq!(from_slider(one + step * 0.4), 1.0);
        assert_eq!(from_slider(one + step * 0.6), 1.5);
        assert_eq!(from_slider(one - step * 0.6), 0.5);
        assert_eq!(from_slider(-1.0), MIN);
        assert_eq!(from_slider(2.0), MAX);
        assert_eq!(from_slider(1.0 - step * 0.3), MAX);
    }

    #[test]
    fn a_typed_speed_sits_between_its_steps() {
        let (four, ten) = (slider_fraction(4.0), slider_fraction(10.0));
        let seven = slider_fraction(7.0);
        assert!((seven - (four + ten) / 2.0).abs() < 1e-9, "{seven}");
        let three = slider_fraction(3.0);
        let two = slider_fraction(2.0);
        assert!((three - (two + four) / 2.0).abs() < 1e-9);
        assert!(slider_fraction(1.25) > slider_fraction(1.0));
        assert!(slider_fraction(1.25) < slider_fraction(1.5));
    }

    #[test]
    fn j_and_l_step_along_the_scale() {
        assert_eq!(step_up(1.0), 1.5);
        assert_eq!(step_up(1.5), 2.0);
        assert_eq!(step_up(4.0), 10.0);
        assert_eq!(step_up(10.0), MAX);
        assert_eq!(step_up(3.0), 4.0, "from between steps to the next");
        assert_eq!(step_down(1.0), 0.5);
        assert_eq!(step_down(0.25), 0.1);
        assert_eq!(step_down(0.1), MIN);
        assert_eq!(step_down(3.0), 2.0);
        let mut v = MIN;
        let mut seen = vec![v];
        while v < MAX {
            v = step_up(v);
            seen.push(v);
        }
        assert_eq!(seen, SCALE);
    }

    #[test]
    fn sound_is_off_above_four_times() {
        assert!(sounds_at(0.1));
        assert!(sounds_at(1.0));
        assert!(sounds_at(4.0));
        assert!(!sounds_at(4.05));
        assert!(!sounds_at(10.0));
    }

    #[test]
    fn atempo_is_chained_beyond_half_and_double() {
        assert!(atempo_chain(1.0).is_empty());
        assert_eq!(atempo_chain(1.5), [1.5]);
        assert_eq!(atempo_chain(0.5), [0.5]);
        assert_eq!(atempo_chain(2.0), [2.0]);
        assert_eq!(atempo_chain(4.0), [2.0, 2.0]);
        assert_eq!(atempo_chain(3.0), [2.0, 1.5]);
        let slow = atempo_chain(0.1);
        assert!(slow.iter().all(|f| (0.5..=2.0).contains(f)), "{slow:?}");
        assert!((slow.iter().product::<f64>() - 0.1).abs() < 1e-9);
        assert_eq!(atempo_filter(4.0), "atempo=2.0000,atempo=2.0000");
        assert_eq!(atempo_filter(1.0), "");
    }
}
