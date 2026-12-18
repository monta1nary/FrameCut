//! Track volume as people read it: decibels or percent. The volume itself is
//! always kept as a linear factor ([`crate::export::TrackSetting::volume`],
//! 1.0 unchanged), so older settings read as they are.

/// The quietest volume the slider in decibels shows; there it means silence («−∞»).
pub const MIN_DB: f64 = -60.0;
/// The loudest: +12 dB, about four times as loud.
pub const MAX_DB: f64 = 12.0;
/// The percent slider goes up to this; the field takes up to [`MAX_DB`].
pub const MAX_SLIDER_PERCENT: f64 = 200.0;

/// The largest factor a track may have: [`MAX_DB`].
pub fn max_gain() -> f32 {
    gain_of_db(MAX_DB)
}

/// The factor of `db` decibels; [`MIN_DB`] and below is silence.
pub fn gain_of_db(db: f64) -> f32 {
    if !db.is_finite() || db <= MIN_DB {
        if db.is_finite() || db < 0.0 {
            return 0.0;
        }
        return gain_of_db(MAX_DB);
    }
    10f64.powf(db.min(MAX_DB) / 20.0) as f32
}

/// Decibels of a factor; `None` for silence (−∞), also below [`MIN_DB`].
pub fn db_of_gain(gain: f32) -> Option<f64> {
    let g = f64::from(gain);
    // NaN too: neither above nor below zero.
    if g.is_nan() || g <= 0.0 {
        return None;
    }
    let db = 20.0 * g.log10();
    (db > MIN_DB + 1e-9).then_some(db)
}

/// The factor of `percent` (100 % unchanged).
pub fn gain_of_percent(percent: f64) -> f32 {
    (percent.max(0.0) / 100.0) as f32
}

pub fn percent_of_gain(gain: f32) -> f64 {
    f64::from(gain.max(0.0)) * 100.0
}

/// The unit the volume is read and typed in (Settings → Playback).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Unit {
    #[default]
    Db,
    Percent,
}

impl From<String> for Unit {
    /// An unknown word reads as the default.
    fn from(s: String) -> Self {
        if s == "percent" {
            Self::Percent
        } else {
            Self::Db
        }
    }
}

impl From<Unit> for String {
    fn from(u: Unit) -> Self {
        match u {
            Unit::Db => "db",
            Unit::Percent => "percent",
        }
        .into()
    }
}

/// "−6,0 дБ", "+3,5 дБ", "0,0 дБ", "−∞" in decibels; "120%" in percent.
pub fn label(gain: f32, unit: Unit) -> String {
    match unit {
        Unit::Db => match db_of_gain(gain) {
            None => "−∞".to_string(),
            Some(db) => {
                let db = (db * 10.0).round() / 10.0;
                let number = crate::i18n::decimal(db.abs(), 1);
                let sign = if db < -0.05 {
                    "−"
                } else if db > 0.05 {
                    "+"
                } else {
                    ""
                };
                format!("{sign}{number} {}", crate::i18n::t("unit.db"))
            }
        },
        Unit::Percent => format!("{:.0}%", percent_of_gain(gain)),
    }
}

/// A volume typed by hand, as a factor within what a track may have: "−6",
/// "-6 дБ", "-6dB", "+3", "−∞", "-inf" are decibels, "50%" or "50 %" percent;
/// a bare number is in `unit`. `None` for anything else.
pub fn parse(text: &str, unit: Unit) -> Option<f32> {
    let t: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{202f}')
        .map(|c| match c {
            '−' | '–' => '-',
            ',' => '.',
            c => c,
        })
        .collect();
    let lower = t.to_lowercase();
    if lower.is_empty() {
        return None;
    }
    if matches!(lower.as_str(), "-∞" | "-inf" | "−∞" | "∞" | "-infinity") {
        return Some(0.0);
    }
    // «дБ» in Russian, «dB» in English: the unit is read in every language.
    let db_word = std::iter::once("db".to_owned()).chain(
        crate::i18n::Lang::ALL
            .iter()
            .map(|&l| crate::i18n::t_in(l, "unit.db").to_lowercase()),
    );
    let (number, as_db) = if let Some(n) = lower.strip_suffix('%') {
        (n, false)
    } else if let Some(n) = db_word
        .collect::<Vec<_>>()
        .iter()
        .find_map(|w| lower.strip_suffix(w.as_str()))
        .map(str::to_owned)
    {
        return finish(&n, true);
    } else {
        (lower.as_str(), unit == Unit::Db)
    };
    finish(number, as_db)
}

/// The number of [`parse`], read as decibels or percent.
fn finish(number: &str, as_db: bool) -> Option<f32> {
    let v: f64 = number.parse().ok().filter(|v: &f64| v.is_finite())?;
    let gain = if as_db {
        gain_of_db(v)
    } else {
        if v < 0.0 {
            return None;
        }
        gain_of_percent(v)
    };
    Some(gain.clamp(0.0, max_gain()))
}

/// Where a factor sits on the slider, 0..=1: linear in decibels from
/// [`MIN_DB`] (silence) to [`MAX_DB`], or in percent up to [`MAX_SLIDER_PERCENT`].
pub fn slider_fraction(gain: f32, unit: Unit) -> f32 {
    match unit {
        Unit::Db => match db_of_gain(gain) {
            None => 0.0,
            Some(db) => ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0) as f32,
        },
        Unit::Percent => (percent_of_gain(gain) / MAX_SLIDER_PERCENT).clamp(0.0, 1.0) as f32,
    }
}

/// The factor at a place on the slider, 0..=1, drawn to 0 dB (100 %) near it
/// and rounded to tenths of a decibel (whole percent).
pub fn from_slider(fraction: f32, unit: Unit) -> f32 {
    let f = f64::from(fraction.clamp(0.0, 1.0));
    match unit {
        Unit::Db => {
            if f <= 0.0 {
                return 0.0;
            }
            let db = MIN_DB + f * (MAX_DB - MIN_DB);
            // 0 dB holds the knob within 1 dB.
            let db = if db.abs() < 1.0 {
                0.0
            } else {
                (db * 10.0).round() / 10.0
            };
            gain_of_db(db)
        }
        Unit::Percent => {
            let p = f * MAX_SLIDER_PERCENT;
            let p = if (p - 100.0).abs() < 3.0 {
                100.0
            } else {
                p.round()
            };
            gain_of_percent(p)
        }
    }
}

/// A level for a meter in decibels: 0..=1 from [`MIN_DB`] to 0 dBFS.
pub fn meter_fraction(peak: f32) -> f32 {
    match db_of_gain(peak) {
        None => 0.0,
        Some(db) => ((db - MIN_DB) / -MIN_DB).clamp(0.0, 1.0) as f32,
    }
}

/// Whether the track at this factor may clip: above 0 dB with its loudest
/// sample (`peak`, 0..=1 of full scale, `None` while unknown) pushed past full scale.
pub fn may_clip(gain: f32, peak: Option<f32>) -> bool {
    gain > 1.0 + 1e-4 && peak.is_none_or(|p| p * gain >= 0.999)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn decibels_gain_and_percent_convert() {
        assert!(close(gain_of_db(0.0), 1.0));
        assert!(close(gain_of_db(-6.0), 0.501));
        assert!(close(gain_of_db(6.0), 1.995));
        assert!(close(gain_of_db(12.0), 3.981));
        assert!(close(gain_of_db(40.0), 3.981), "never above +12 dB");
        assert_eq!(gain_of_db(-60.0), 0.0, "the bottom is silence");
        assert_eq!(gain_of_db(-90.0), 0.0);
        assert_eq!(gain_of_db(f64::NEG_INFINITY), 0.0);
        assert_eq!(db_of_gain(0.0), None);
        assert_eq!(db_of_gain(0.0005), None, "below −60 dB is −∞");
        assert!((db_of_gain(1.0).unwrap()).abs() < 1e-9);
        assert!((db_of_gain(0.5).unwrap() + 6.0206).abs() < 1e-3);
        assert!(close(gain_of_percent(50.0), 0.5));
        assert!((percent_of_gain(1.5) - 150.0).abs() < 1e-3);
        // 50 % is about −6 dB: 20·log10(0.5).
        assert!((db_of_gain(gain_of_percent(50.0)).unwrap() + 6.02).abs() < 0.01);
    }

    #[test]
    fn labels() {
        crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            assert_eq!(label(gain_of_db(-6.0), Unit::Db), "−6,0 дБ");
            assert_eq!(label(1.0, Unit::Db), "0,0 дБ");
            assert_eq!(label(gain_of_db(3.5), Unit::Db), "+3,5 дБ");
            assert_eq!(label(0.0, Unit::Db), "−∞");
            assert_eq!(label(1.2, Unit::Percent), "120%");
        });
        crate::i18n::scoped(crate::i18n::Lang::En, || {
            assert_eq!(label(gain_of_db(-6.0), Unit::Db), "−6.0 dB");
        });
    }

    #[test]
    fn typed_volumes() {
        let db = |t: &str| parse(t, Unit::Db);
        assert!(close(db("−6").unwrap(), 0.501));
        assert!(close(db("-6").unwrap(), 0.501));
        assert!(close(db("−6 дБ").unwrap(), 0.501));
        assert!(close(db("-6dB").unwrap(), 0.501));
        assert!(close(db("-6 DB").unwrap(), 0.501));
        assert!(close(db("+3,5").unwrap(), gain_of_db(3.5)));
        assert!(close(db("50%").unwrap(), 0.5));
        assert!(close(db("50 %").unwrap(), 0.5));
        assert_eq!(db("−∞"), Some(0.0));
        assert_eq!(db("-inf"), Some(0.0));
        assert_eq!(db("-70"), Some(0.0));
        assert!(close(db("30").unwrap(), max_gain()), "kept within +12 dB");
        assert_eq!(db("громко"), None);
        assert_eq!(db(""), None);
        let pct = |t: &str| parse(t, Unit::Percent);
        assert!(close(pct("120").unwrap(), 1.2));
        assert!(close(pct("120%").unwrap(), 1.2));
        assert!(
            close(pct("−6 дБ").unwrap(), 0.501),
            "decibels in percent mode"
        );
        assert_eq!(pct("-5"), None);
    }

    #[test]
    fn the_slider_runs_from_silence_to_plus_twelve() {
        assert_eq!(slider_fraction(0.0, Unit::Db), 0.0);
        assert!((slider_fraction(max_gain(), Unit::Db) - 1.0).abs() < 1e-4);
        let zero = slider_fraction(1.0, Unit::Db);
        assert!((zero - 60.0 / 72.0).abs() < 1e-4);
        assert_eq!(from_slider(0.0, Unit::Db), 0.0, "−∞ at the left end");
        assert_eq!(from_slider(zero + 0.005, Unit::Db), 1.0, "drawn to 0 dB");
        assert!(close(from_slider(1.0, Unit::Db), max_gain()));
        assert!((slider_fraction(1.0, Unit::Percent) - 0.5).abs() < 1e-6);
        assert_eq!(from_slider(0.51, Unit::Percent), 1.0, "drawn to 100 %");
        assert!(close(from_slider(1.0, Unit::Percent), 2.0));
        // Round trip within a tenth of a decibel.
        for db in [-48.0, -12.3, -6.0, 3.0, 9.9] {
            let g = gain_of_db(db);
            let back = from_slider(slider_fraction(g, Unit::Db), Unit::Db);
            assert!((db_of_gain(back).unwrap() - db).abs() < 0.06, "{db}");
        }
    }

    #[test]
    fn meters_and_clipping() {
        assert_eq!(meter_fraction(0.0), 0.0);
        assert!((meter_fraction(1.0) - 1.0).abs() < 1e-6);
        assert!((meter_fraction(gain_of_db(-30.0)) - 0.5).abs() < 1e-3);
        assert!(
            !may_clip(1.0, Some(1.0)),
            "0 dB never clips more than the source"
        );
        assert!(may_clip(2.0, Some(0.6)));
        assert!(!may_clip(2.0, Some(0.4)));
        assert!(may_clip(1.5, None), "unknown peak: warned");
    }
}
