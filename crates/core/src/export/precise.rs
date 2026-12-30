//! What «Точный» makes of the source: its resolution, frame rate and bitrate.

use super::*;

/// AAC bitrate of audio tracks the fast mode encodes (a mix, a changed
/// volume), and of the precise mode when the source's is unknown, kbit/s.
pub const AUDIO_KBPS: u32 = 192;

/// What a precise export makes of this source: its settings with "as the
/// source" filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreciseOut {
    pub width: u32,
    pub height: u32,
    /// The picture is made smaller than the source.
    pub scaled: bool,
    pub fps: f64,
    /// The frame rate is lowered.
    pub fps_changed: bool,
    pub video_kbps: u32,
    /// For each audio track.
    pub audio_kbps: u32,
}

/// The shorter side of the picture as shown: 1080 for 1920×1080 and 1080×1920.
pub fn source_short_side(info: &MediaInfo) -> u32 {
    let (w, h) = info.video.display_size();
    w.min(h)
}

/// Whether the resolution `short` (the shorter side, 720 for 720p) can be
/// chosen for a source whose shorter side is `source_short`: anything up to
/// the source's own, never above it (that would only blow the picture up).
/// The source's own size is no scaling at all.
pub fn resolution_allowed(source_short: u32, short: u32) -> bool {
    short > 0 && short <= source_short
}

/// The resolutions of [`config::RESOLUTIONS`] with whether each can be chosen
/// for this picture size (by its shorter side: 1080×1920 counts as 1080).
pub fn resolution_choices(width: u32, height: u32) -> Vec<(u32, bool)> {
    let source_short = width.min(height);
    config::RESOLUTIONS
        .iter()
        .map(|&s| (s, resolution_allowed(source_short, s)))
        .collect()
}

/// The source's video bitrate, kbit/s, when the file tells or its size does.
pub fn source_video_kbps(info: &MediaInfo) -> Option<u32> {
    crate::estimate::average_rates(info).map(|r| (r.video / 1000.0).round().max(1.0) as u32)
}

/// The highest stated bitrate among the enabled audio tracks, kbit/s, kept
/// within what AAC is offered at; [`AUDIO_KBPS`] when none states one.
pub fn source_audio_kbps(info: &MediaInfo, tracks: &[TrackSetting]) -> u32 {
    let (low, high) = (
        config::AUDIO_BITRATES[0],
        config::AUDIO_BITRATES[config::AUDIO_BITRATES.len() - 1],
    );
    info.audio
        .iter()
        .zip(tracks)
        .filter(|(_, t)| t.enabled)
        .filter_map(|(a, _)| a.bit_rate)
        .map(|b| (b / 1000.0).round() as u32)
        .max()
        .map_or(AUDIO_KBPS, |k| k.clamp(low, high))
}

/// [`PreciseSettings`] for this source. Size and frame rate are never raised
/// above the source's: that only costs bits.
pub fn precise_out(info: &MediaInfo, settings: &Settings) -> PreciseOut {
    let p = &settings.precise;
    let (w, h) = info.video.display_size();
    let source_short = w.min(h);
    // The source's own size is no scaling: no filter at all.
    let short = p
        .short_side
        .filter(|&s| resolution_allowed(source_short, s) && s < source_short);
    let (width, height) = match short {
        Some(s) => sizefit::scaled_size(w, h, s),
        None => (w, h),
    };
    let source_fps = info.video.fps();
    let lower_fps = p
        .fps
        .map(|f| f.clamp(config::FPS_RANGE.0, config::FPS_RANGE.1))
        .filter(|&f| f < source_fps - 0.01);
    let video_kbps = match p.video_mbps {
        Some(mbps) => (mbps.clamp(config::VIDEO_MBPS_RANGE.0, config::VIDEO_MBPS_RANGE.1) * 1000.0)
            .round() as u32,
        // Nothing to go by: twice what "fit to size" thinks the least for this size.
        None => source_video_kbps(info).unwrap_or_else(|| {
            let rung = sizefit::rung_for(width.min(height));
            2 * if lower_fps.unwrap_or(source_fps) > 30.5 {
                rung.min_kbps_high_fps
            } else {
                rung.min_kbps
            }
        }),
    };
    PreciseOut {
        width,
        height,
        scaled: short.is_some(),
        fps: lower_fps.unwrap_or(source_fps),
        fps_changed: lower_fps.is_some(),
        video_kbps,
        audio_kbps: p
            .audio_kbps
            .unwrap_or_else(|| source_audio_kbps(info, &settings.tracks)),
    }
}

/// Scaling and frame rate filters of a precise export, if any are needed.
pub(super) fn precise_filters(out: &PreciseOut) -> Option<String> {
    let mut filters = Vec::new();
    if out.scaled {
        filters.push(format!(
            "scale={}:{}:flags=lanczos,setsar=1",
            out.width, out.height
        ));
    }
    if out.fps_changed {
        filters.push(format!("fps={}", trim_number(out.fps)));
    }
    (!filters.is_empty()).then(|| filters.join(","))
}

/// 30 rather than 30.000000, 29.97 kept as it is.
pub(super) fn trim_number(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
