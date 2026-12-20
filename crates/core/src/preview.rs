//! «Качество предпросмотра» (Settings → Performance): how large, and scaled
//! how, the preview's pictures are decoded. The export is not touched.
//!
//! - «Авто»: as large as the preview area shows them (in the screen's pixels,
//!   never above the source), the exact frame at full quality on pause; while
//!   playing, a step down ([`Step`]) after frames came late for a few seconds
//!   in a row, and back up once they keep up again ([`AutoQuality`]).
//! - «Высокое»: the area's size with Lanczos, also while playing.
//! - «Среднее»: at most 720 high, bicubic, while playing.
//! - «Низкое»: at most 480 high, fast bilinear, on pause too.

use std::time::{Duration, Instant};

use crate::config::PreviewQuality;
use crate::decode::{Out, Scaler, fit_size};
use crate::probe::MediaInfo;

/// The largest picture decoded: on pause, and while playing at «Высокое».
pub const STILL_BOX: (u32, u32) = (3840, 3840);
/// While playing at «Авто» a picture has no more pixels than this
/// (1920×1080, either way round), so that decoding keeps up.
pub const PLAY_PIXELS: u64 = 1920 * 1080;
/// «Среднее» and «Авто» a step down: pictures at most this high.
pub const MEDIUM_HEIGHT: u32 = 720;
/// «Низкое» and «Авто» two steps down.
pub const LOW_HEIGHT: u32 = 480;

/// Where «Авто» stands while playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Step {
    /// The area's size (at most [`PLAY_PIXELS`]), Lanczos.
    #[default]
    Full,
    /// At most [`MEDIUM_HEIGHT`] high, bicubic.
    Medium,
    /// At most [`LOW_HEIGHT`] high, fast bilinear.
    Low,
}

impl Step {
    fn lower(self) -> Self {
        match self {
            Self::Full => Self::Medium,
            Self::Medium | Self::Low => Self::Low,
        }
    }

    fn higher(self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium | Self::Full => Self::Full,
        }
    }
}

/// The largest size within `area` (the preview in the screen's pixels) and
/// at most `max_height` high, with the picture's proportions, at most the
/// source's own size; even on both sides.
fn within(info: &MediaInfo, area: (u32, u32), max_height: Option<u32>) -> (u32, u32) {
    let (w, h) = (area.0.clamp(2, STILL_BOX.0), area.1.clamp(2, STILL_BOX.1));
    let h = max_height.map_or(h, |m| h.min(m));
    fit_size(info, w, h)
}

/// `size` brought down to at most `pixels` with its proportions.
fn at_most_pixels(info: &MediaInfo, size: (u32, u32), pixels: u64) -> (u32, u32) {
    let have = u64::from(size.0) * u64::from(size.1);
    if have <= pixels {
        return size;
    }
    let k = (pixels as f64 / have as f64).sqrt();
    fit_size(
        info,
        (f64::from(size.0) * k).floor() as u32,
        (f64::from(size.1) * k).floor() as u32,
    )
}

/// The pictures while playing, in a preview area of `area` pixels; `step`
/// is where «Авто» stands (the other levels do not move).
pub fn play_out(quality: PreviewQuality, step: Step, info: &MediaInfo, area: (u32, u32)) -> Out {
    let (size, scaler) = match (quality, step) {
        (PreviewQuality::High, _) => (within(info, area, None), Scaler::Lanczos),
        (PreviewQuality::Auto, Step::Full) => (
            at_most_pixels(info, within(info, area, None), PLAY_PIXELS),
            Scaler::Lanczos,
        ),
        (PreviewQuality::Medium, _) | (PreviewQuality::Auto, Step::Medium) => {
            (within(info, area, Some(MEDIUM_HEIGHT)), Scaler::Bicubic)
        }
        (PreviewQuality::Low, _) | (PreviewQuality::Auto, Step::Low) => {
            (within(info, area, Some(LOW_HEIGHT)), Scaler::FastBilinear)
        }
    };
    Out { size, scaler }
}

/// The picture on pause: the exact frame as large as the area shows it,
/// with Lanczos; at «Низкое» as small as while playing.
pub fn still_out(quality: PreviewQuality, info: &MediaInfo, area: (u32, u32)) -> Out {
    match quality {
        PreviewQuality::Low => play_out(quality, Step::Low, info, area),
        _ => Out {
            size: within(info, area, None),
            scaler: Scaler::Lanczos,
        },
    }
}

/// Late this long in a row, «Авто» goes a step down.
pub const LATE_FOR: Duration = Duration::from_secs(3);
/// Keeping up this long after a step down, it tries a step up again.
pub const CALM_FOR: Duration = Duration::from_secs(10);
/// A step up that came late again within [`CALM_FOR`] doubles the wait
/// before the next try, up to this.
pub const CALM_MAX: Duration = Duration::from_secs(160);

/// «Авто» while playing: a step down after [`LATE_FOR`] of late frames, a
/// step up after keeping up for a while. A step up that did not hold makes
/// the next try wait twice as long, so the picture does not swing back and
/// forth every few seconds.
#[derive(Clone, Debug)]
pub struct AutoQuality {
    pub step: Step,
    late_since: Option<Instant>,
    calm_since: Option<Instant>,
    /// How long to keep up before the next step up.
    calm_for: Duration,
    /// When the last step up was taken.
    raised: Option<Instant>,
}

impl Default for AutoQuality {
    fn default() -> Self {
        Self {
            step: Step::Full,
            late_since: None,
            calm_since: None,
            calm_for: CALM_FOR,
            raised: None,
        }
    }
}

impl AutoQuality {
    /// A frame of playback, `late` or not. Returns whether the step changed
    /// (the pictures are to be decoded at the new size from here).
    pub fn update(&mut self, late: bool, now: Instant) -> bool {
        if late {
            self.calm_since = None;
            let since = *self.late_since.get_or_insert(now);
            if now.duration_since(since) < LATE_FOR || self.step == Step::Low {
                return false;
            }
            // Up a short while ago and late again: the next try waits longer.
            if self
                .raised
                .is_some_and(|at| now.duration_since(at) < self.calm_for + LATE_FOR)
            {
                self.calm_for = (self.calm_for * 2).min(CALM_MAX);
            }
            self.step = self.step.lower();
            self.late_since = None;
            self.raised = None;
            true
        } else {
            self.late_since = None;
            let since = *self.calm_since.get_or_insert(now);
            if now.duration_since(since) < self.calm_for || self.step == Step::Full {
                return false;
            }
            self.step = self.step.higher();
            self.calm_since = None;
            self.raised = Some(now);
            true
        }
    }

    /// Not playing: nothing is late or calm, the step stays.
    pub fn pause(&mut self) {
        self.late_since = None;
        self.calm_since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(w: u32, h: u32) -> MediaInfo {
        let mut i = crate::decode::tests::info(&[]);
        i.video.width = w;
        i.video.height = h;
        i
    }

    fn even(size: (u32, u32)) -> bool {
        size.0.is_multiple_of(2) && size.1.is_multiple_of(2)
    }

    #[test]
    fn auto_and_high_take_the_area_but_not_more_than_the_source() {
        let src = info(1920, 1080);
        let q = PreviewQuality::Auto;
        assert_eq!(play_out(q, Step::Full, &src, (1280, 800)).size, (1280, 720));
        assert_eq!(still_out(q, &src, (1280, 800)).size, (1280, 720));
        // A larger area than the source: the source's size.
        assert_eq!(
            play_out(q, Step::Full, &src, (3000, 2000)).size,
            (1920, 1080)
        );
        let high = PreviewQuality::High;
        assert_eq!(
            play_out(high, Step::Full, &src, (3000, 2000)).size,
            (1920, 1080)
        );
        assert_eq!(
            play_out(high, Step::Full, &src, (999, 999)).scaler,
            Scaler::Lanczos
        );
    }

    #[test]
    fn auto_keeps_playback_within_full_hd_and_high_does_not() {
        let src = info(3840, 2160);
        let area = (3000, 1800);
        let auto = play_out(PreviewQuality::Auto, Step::Full, &src, area).size;
        assert!(
            u64::from(auto.0) * u64::from(auto.1) <= PLAY_PIXELS,
            "{auto:?}"
        );
        let high = play_out(PreviewQuality::High, Step::Full, &src, area).size;
        assert_eq!(high, (3000, 1688));
        assert!(even(auto) && even(high));
        // On pause both decode the area's size.
        assert_eq!(still_out(PreviewQuality::Auto, &src, area).size, high);
    }

    #[test]
    fn medium_and_low_cap_the_height() {
        let src = info(1920, 1080);
        let area = (1600, 1000);
        let medium = play_out(PreviewQuality::Medium, Step::Full, &src, area);
        assert_eq!(medium.size, (1280, 720));
        assert_eq!(medium.scaler, Scaler::Bicubic);
        let low = play_out(PreviewQuality::Low, Step::Full, &src, area);
        assert_eq!(low.size, (854, 480));
        assert_eq!(low.scaler, Scaler::FastBilinear);
        // A small area stays below the cap.
        assert_eq!(
            play_out(PreviewQuality::Medium, Step::Full, &src, (640, 400)).size,
            (640, 360)
        );
        // A small source is never enlarged.
        let small = info(640, 360);
        assert_eq!(
            play_out(PreviewQuality::Medium, Step::Full, &small, area).size,
            (640, 360)
        );
        // Upright video: the height is the cap.
        let upright = info(1080, 1920);
        let up = play_out(PreviewQuality::Low, Step::Full, &upright, (2000, 2000)).size;
        assert_eq!(up.1, 480);
        assert!(even(up));
    }

    #[test]
    fn low_stays_low_on_pause_and_medium_does_not() {
        let src = info(1920, 1080);
        let area = (1600, 1000);
        let low = still_out(PreviewQuality::Low, &src, area);
        assert_eq!(low.size, (854, 480));
        assert_eq!(low.scaler, Scaler::FastBilinear);
        let medium = still_out(PreviewQuality::Medium, &src, area);
        assert_eq!(medium.size, (1600, 900));
        assert_eq!(medium.scaler, Scaler::Lanczos);
    }

    #[test]
    fn auto_steps_follow_its_level() {
        let src = info(1920, 1080);
        let area = (1600, 1000);
        let q = PreviewQuality::Auto;
        assert_eq!(play_out(q, Step::Medium, &src, area).size, (1280, 720));
        assert_eq!(play_out(q, Step::Low, &src, area).size, (854, 480));
        // The other levels do not move with it.
        let high = PreviewQuality::High;
        assert_eq!(
            play_out(high, Step::Low, &src, area),
            play_out(high, Step::Full, &src, area)
        );
    }

    #[test]
    fn a_tiny_area_still_gives_a_picture() {
        let src = info(1920, 1080);
        let out = play_out(PreviewQuality::Auto, Step::Full, &src, (0, 0));
        assert!(out.size.0 >= 2 && out.size.1 >= 2, "{:?}", out.size);
        assert!(even(out.size));
    }

    #[test]
    fn auto_goes_down_after_seconds_of_late_frames_and_back_up() {
        let t0 = Instant::now();
        let mut a = AutoQuality::default();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        // A moment late is nothing.
        assert!(!a.update(true, at(0.0)));
        assert!(!a.update(true, at(1.0)));
        assert!(!a.update(false, at(1.5)));
        assert!(!a.update(true, at(2.0)));
        assert!(!a.update(true, at(4.9)));
        assert_eq!(a.step, Step::Full);
        // Late for 3 s in a row: a step down.
        assert!(a.update(true, at(5.0)));
        assert_eq!(a.step, Step::Medium);
        // Still late: another after 3 s more, then no lower.
        assert!(!a.update(true, at(6.0)));
        assert!(a.update(true, at(9.0)));
        assert_eq!(a.step, Step::Low);
        assert!(!a.update(true, at(20.0)));
        assert_eq!(a.step, Step::Low);
        // Keeping up for 10 s: a step up.
        assert!(!a.update(false, at(21.0)));
        assert!(!a.update(false, at(30.0)));
        assert!(a.update(false, at(31.0)));
        assert_eq!(a.step, Step::Medium);
        assert!(!a.update(false, at(31.5)));
        assert!(a.update(false, at(41.5)));
        assert_eq!(a.step, Step::Full);
        assert!(!a.update(false, at(100.0)), "no higher than full");
    }

    #[test]
    fn a_step_up_that_does_not_hold_waits_longer_next_time() {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut a = AutoQuality::default();
        a.update(true, at(0.0));
        assert!(a.update(true, at(3.0)));
        a.update(false, at(3.1));
        assert!(a.update(false, at(13.1)), "up after 10 s");
        // Late again right away: down, and the next step up waits 20 s.
        a.update(true, at(13.2));
        assert!(a.update(true, at(16.2)));
        assert_eq!(a.step, Step::Medium);
        a.update(false, at(16.3));
        assert!(!a.update(false, at(26.4)));
        assert!(a.update(false, at(36.4)));
        assert_eq!(a.step, Step::Full);
    }

    #[test]
    fn a_pause_forgets_how_long_it_was_late() {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut a = AutoQuality::default();
        a.update(true, at(0.0));
        a.update(true, at(2.5));
        a.pause();
        assert!(!a.update(true, at(3.5)));
        assert!(!a.update(true, at(6.0)));
        assert!(a.update(true, at(6.6)));
    }
}
