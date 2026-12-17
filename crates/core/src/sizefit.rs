//! "Fit to size": the bitrate, resolution and frame rate that make a fragment
//! come out just under a file size limit.
//!
//! Sizes use binary megabytes: 1 MB = 1 048 576 bytes. Every threshold that
//! decides quality lives in [`LADDER`] and the constants next to it.

/// Bytes in one megabyte, as limits are counted here.
pub const MB: f64 = 1_048_576.0;
/// Share of the limit aimed at: the rest is room for the container and for the
/// encoder missing its target a little.
pub const TARGET_SHARE: f64 = 0.97;

/// One step of the resolution ladder: the shorter side of the picture and the
/// lowest video bitrate (kbit/s, H.264) that still looks decent at it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rung {
    pub short_side: u32,
    /// For more than 30 frames per second.
    pub min_kbps_high_fps: u32,
    /// For 30 frames per second or fewer.
    pub min_kbps: u32,
}

/// Tried from the top down, starting at the source's own size.
pub const LADDER: &[Rung] = &[
    Rung {
        short_side: 2160,
        min_kbps_high_fps: 14000,
        min_kbps: 9000,
    },
    Rung {
        short_side: 1440,
        min_kbps_high_fps: 7000,
        min_kbps: 4500,
    },
    Rung {
        short_side: 1080,
        min_kbps_high_fps: 3500,
        min_kbps: 2300,
    },
    Rung {
        short_side: 720,
        min_kbps_high_fps: 1600,
        min_kbps: 1100,
    },
    Rung {
        short_side: 480,
        min_kbps_high_fps: 800,
        min_kbps: 550,
    },
    Rung {
        short_side: 360,
        min_kbps_high_fps: 450,
        min_kbps: 320,
    },
];
/// Frame rate used when the source's is too costly.
pub const REDUCED_FPS: f64 = 30.0;
/// Below this video bitrate at the lowest rung the picture is mush: refused.
pub const HARD_FLOOR_KBPS: u32 = 150;
/// More than this many times the rung's threshold buys nothing visible, so the
/// file stays smaller than the limit instead.
pub const CEILING_FACTOR: f64 = 4.0;
/// Audio per stereo track, by the whole budget per track (kbit/s).
const AUDIO_TIERS: &[(f64, u32)] = &[(1600.0, 128), (700.0, 96), (0.0, 64)];

/// What the plan is made for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Input {
    /// Seconds of the fragment, not of the whole file.
    pub duration: f64,
    /// Picture size as shown (rotation and pixel aspect applied).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Encoded audio tracks in the result: 1 for a mix, one per track when separate.
    pub audio_tracks: usize,
    pub limit_mb: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub limit_bytes: u64,
    pub target_bytes: u64,
    /// Everything together, kbit/s.
    pub total_kbps: f64,
    pub audio_kbps_per_track: u32,
    pub audio_tracks: usize,
    pub video_kbps: u32,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// The picture is made smaller than the source.
    pub scaled: bool,
    /// The frame rate is lowered to [`REDUCED_FPS`].
    pub fps_reduced: bool,
    /// Under the quality threshold even at the lowest rung.
    pub low_quality: bool,
    /// The budget is larger than useful; the file will be clearly under the limit.
    pub capped: bool,
    pub expected_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refusal {
    /// Nothing to encode.
    Empty,
    /// Does not fit even at the lowest quality; the fragment must be this many
    /// times shorter (`max_duration` seconds at most).
    TooLong { shorten_by: f64, max_duration: f64 },
}

fn even(v: f64) -> u32 {
    ((v / 2.0).round() as u32 * 2).max(2)
}

/// The rung whose thresholds apply to a picture with this shorter side.
pub fn rung_for(short_side: u32) -> Rung {
    *LADDER
        .iter()
        .find(|r| r.short_side <= short_side)
        .unwrap_or(LADDER.last().expect("the ladder is not empty"))
}

fn audio_kbps(total_kbps: f64, tracks: usize) -> u32 {
    if tracks == 0 {
        return 0;
    }
    let share = total_kbps / tracks as f64;
    AUDIO_TIERS
        .iter()
        .find(|(from, _)| share >= *from)
        .map_or(64, |(_, kbps)| *kbps)
}

/// The size of a picture scaled so its shorter side is `short`, proportions kept.
pub fn scaled_size(width: u32, height: u32, short: u32) -> (u32, u32) {
    let (w, h) = (width as f64, height as f64);
    if width <= height {
        (even(short as f64), even(h * short as f64 / w))
    } else {
        (even(w * short as f64 / h), even(short as f64))
    }
}

pub fn plan(input: Input) -> Result<Plan, Refusal> {
    if input.duration <= 0.0 || input.limit_mb <= 0.0 || input.width == 0 || input.height == 0 {
        return Err(Refusal::Empty);
    }
    let limit_bytes = (input.limit_mb * MB) as u64;
    let target_bytes = (input.limit_mb * MB * TARGET_SHARE) as u64;
    let total_kbps = target_bytes as f64 * 8.0 / input.duration / 1000.0;
    let audio = audio_kbps(total_kbps, input.audio_tracks);
    let video = total_kbps - (audio as usize * input.audio_tracks) as f64;

    let short = input.width.min(input.height);
    let high_fps = input.fps > REDUCED_FPS + 0.5;
    // The source size first, then every smaller rung.
    let mut sizes = vec![(short, (even(input.width as f64), even(input.height as f64)))];
    sizes.extend(LADDER.iter().filter(|r| r.short_side < short).map(|r| {
        (
            r.short_side,
            scaled_size(input.width, input.height, r.short_side),
        )
    }));
    let rates: &[bool] = if high_fps { &[false, true] } else { &[false] };

    let mut chosen = None;
    'search: for &(side, size) in &sizes {
        let rung = rung_for(side);
        for &reduce in rates {
            let threshold = if high_fps && !reduce {
                rung.min_kbps_high_fps
            } else {
                rung.min_kbps
            };
            if video >= threshold as f64 {
                chosen = Some((size, reduce, threshold, false));
                break 'search;
            }
        }
    }
    let ((width, height), fps_reduced, threshold, low_quality) = match chosen {
        Some(c) => c,
        None => {
            let &(side, size) = sizes.last().expect("the source size is always there");
            if video < HARD_FLOOR_KBPS as f64 {
                let least = HARD_FLOOR_KBPS as f64 + (64 * input.audio_tracks) as f64;
                let max_duration = target_bytes as f64 * 8.0 / 1000.0 / least;
                return Err(Refusal::TooLong {
                    shorten_by: input.duration / max_duration,
                    max_duration,
                });
            }
            (size, high_fps, rung_for(side).min_kbps, true)
        }
    };
    let ceiling = threshold as f64 * CEILING_FACTOR;
    let capped = video > ceiling;
    let video_kbps = video.min(ceiling).floor() as u32;
    let fps = if fps_reduced { REDUCED_FPS } else { input.fps };
    let expected_bytes =
        ((video_kbps as f64 + (audio as usize * input.audio_tracks) as f64) * 1000.0 / 8.0
            * input.duration) as u64;
    Ok(Plan {
        limit_bytes,
        target_bytes,
        total_kbps,
        audio_kbps_per_track: audio,
        audio_tracks: input.audio_tracks,
        video_kbps,
        width,
        height,
        fps,
        scaled: (width, height) != (even(input.width as f64), even(input.height as f64)),
        fps_reduced,
        low_quality,
        capped,
        expected_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(
        duration: f64,
        size: (u32, u32),
        fps: f64,
        audio_tracks: usize,
        limit_mb: f64,
    ) -> Input {
        Input {
            duration,
            width: size.0,
            height: size.1,
            fps,
            audio_tracks,
            limit_mb,
        }
    }

    #[test]
    fn short_clip_keeps_the_source_size_and_rate() {
        let p = plan(input(10.0, (1920, 1080), 60.0, 1, 10.0)).unwrap();
        assert_eq!(p.limit_bytes, 10 * 1_048_576);
        assert_eq!(p.target_bytes, (10.0 * MB * 0.97) as u64);
        assert!((p.total_kbps - 8136.95).abs() < 0.01, "{}", p.total_kbps);
        assert_eq!(p.audio_kbps_per_track, 128);
        assert_eq!(p.video_kbps, 8008);
        assert_eq!((p.width, p.height, p.fps), (1920, 1080, 60.0));
        assert!(!p.scaled && !p.fps_reduced && !p.low_quality && !p.capped);
        assert!(
            p.expected_bytes <= p.target_bytes
                && p.expected_bytes as f64 > p.target_bytes as f64 * 0.99
        );
    }

    #[test]
    fn long_clip_steps_down_the_ladder() {
        // 678 kbit/s for two minutes of 1080p60.
        let p = plan(input(120.0, (1920, 1080), 60.0, 1, 10.0)).unwrap();
        assert_eq!(p.audio_kbps_per_track, 64);
        assert_eq!(p.video_kbps, 614);
        assert_eq!((p.width, p.height), (854, 480));
        assert_eq!(p.fps, 30.0);
        assert!(p.scaled && p.fps_reduced && !p.low_quality);
    }

    #[test]
    fn lower_frame_rate_comes_before_a_smaller_picture() {
        // 2700 kbit/s: too little for 1080p60, enough for 1080p30.
        let p = plan(input(30.0, (1920, 1080), 60.0, 1, 10.0)).unwrap();
        assert_eq!((p.width, p.height, p.fps), (1920, 1080, 30.0));
        // A 30 fps source is never "reduced".
        let p = plan(input(30.0, (1920, 1080), 30.0, 1, 10.0)).unwrap();
        assert!(!p.fps_reduced);
    }

    #[test]
    fn every_separate_track_takes_its_share() {
        let one = plan(input(30.0, (1920, 1080), 60.0, 1, 10.0)).unwrap();
        let three = plan(input(30.0, (1920, 1080), 60.0, 3, 10.0)).unwrap();
        assert_eq!(one.audio_kbps_per_track, 128);
        assert_eq!(three.audio_kbps_per_track, 96);
        assert_eq!(three.audio_tracks, 3);
        assert_eq!(
            three.video_kbps,
            (three.total_kbps - 3.0 * 96.0).floor() as u32
        );
        assert!(three.video_kbps < one.video_kbps);
        // No audio: everything goes to the picture.
        let none = plan(input(30.0, (1920, 1080), 60.0, 0, 10.0)).unwrap();
        assert_eq!(none.audio_kbps_per_track, 0);
        assert_eq!(none.video_kbps, none.total_kbps.floor() as u32);
    }

    #[test]
    fn impossible_limit_says_how_much_shorter() {
        let refusal = plan(input(600.0, (1920, 1080), 60.0, 1, 10.0)).unwrap_err();
        let Refusal::TooLong {
            shorten_by,
            max_duration,
        } = refusal
        else {
            panic!("{refusal:?}")
        };
        // 10 MB × 0.97 at 150 + 64 kbit/s.
        assert!((max_duration - 10.0 * MB * 0.97 * 8.0 / 1000.0 / 214.0).abs() < 0.01);
        assert!((shorten_by - 600.0 / max_duration).abs() < 1e-9);
        assert!(shorten_by > 1.5 && shorten_by < 1.7, "{shorten_by}");
        // Exactly at the edge it fits, with a warning.
        let p = plan(input(max_duration * 0.99, (1920, 1080), 60.0, 1, 10.0)).unwrap();
        assert!(p.low_quality);
        assert_eq!((p.width, p.height, p.fps), (640, 360, 30.0));
    }

    #[test]
    fn generous_budget_is_capped() {
        let p = plan(input(3.0, (1280, 720), 60.0, 1, 50.0)).unwrap();
        assert!(p.capped);
        assert_eq!(p.video_kbps, 1600 * 4);
        assert!(p.expected_bytes < p.target_bytes / 2);
    }

    #[test]
    fn portrait_and_odd_sizes_stay_even_and_in_proportion() {
        let p = plan(input(120.0, (1080, 1920), 60.0, 1, 10.0)).unwrap();
        assert_eq!(p.width.min(p.height), 480);
        assert_eq!((p.width, p.height), (480, 854));
        assert_eq!(scaled_size(1366, 768, 720), (1280, 720));
        assert_eq!(scaled_size(2560, 1080, 480), (1138, 480));
        // An odd source is rounded to even even when it is not scaled.
        let p = plan(input(5.0, (1279, 721), 30.0, 1, 25.0)).unwrap();
        assert_eq!((p.width % 2, p.height % 2), (0, 0));
    }

    #[test]
    fn empty_input_is_refused() {
        assert_eq!(
            plan(input(0.0, (1920, 1080), 60.0, 1, 10.0)),
            Err(Refusal::Empty)
        );
        assert_eq!(
            plan(input(5.0, (1920, 1080), 60.0, 1, 0.0)),
            Err(Refusal::Empty)
        );
    }
}
