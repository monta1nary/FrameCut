//! The playback speed under the preview: a slider from 0.1× to 4× with a
//! field, and the sound kept at its pitch at any of them.

/// The slowest and the fastest speed.
pub const MIN: f64 = 0.1;
pub const MAX: f64 = 4.0;
/// Typed speeds are rounded to this.
pub const STEP: f64 = 0.05;
/// Marks on the slider; the knob is drawn to them.
pub const MARKS: [f64; 3] = [0.5, 1.0, 2.0];
/// How close (as a share of the slider) the knob must come to a mark to stick.
const STICK: f64 = 0.025;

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

/// Where `speed` sits on the slider, 0..=1: evenly by doubling (0.5× is as
/// far from 1× as 2×).
pub fn slider_fraction(speed: f64) -> f64 {
    let (lo, hi) = (MIN.log2(), MAX.log2());
    ((fit(speed).log2() - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// The speed at a place on the slider, drawn to a mark near it.
pub fn from_slider(fraction: f64) -> f64 {
    let f = fraction.clamp(0.0, 1.0);
    if let Some(&mark) = MARKS
        .iter()
        .find(|&&m| (slider_fraction(m) - f).abs() <= STICK)
    {
        return mark;
    }
    let (lo, hi) = (MIN.log2(), MAX.log2());
    fit(2f64.powf(lo + f * (hi - lo)))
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
        assert_eq!(parse("9"), Some(4.0), "kept within 4×");
        assert_eq!(parse("0.01"), Some(0.1));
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
            assert_eq!(label(4.0), "4,0×");
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || assert_eq!(label(1.5), "1.5×"));
    }

    #[test]
    fn the_slider_is_even_by_doubling_and_sticks_to_its_marks() {
        let half = slider_fraction(0.5);
        let one = slider_fraction(1.0);
        let two = slider_fraction(2.0);
        assert!(((one - half) - (two - one)).abs() < 1e-9);
        assert_eq!(slider_fraction(MIN), 0.0);
        assert_eq!(slider_fraction(MAX), 1.0);
        assert_eq!(from_slider(one + 0.02), 1.0);
        assert_eq!(from_slider(two - 0.02), 2.0);
        assert_eq!(from_slider(0.0), MIN);
        assert_eq!(from_slider(1.0), MAX);
        let between = from_slider((one + two) / 2.0);
        assert!(between > 1.3 && between < 1.5, "{between}");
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
