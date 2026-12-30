//! The expected size of an export, recomputed while the user moves the
//! selection, so it never runs ffmpeg.
//!
//! - Fast (stream copy): the real sizes of the packets that will be copied, from
//!   the [`SizeIndex`], plus the container's own bytes. Close to the result.
//! - Fit to size: what that mode aims at, from its plan.
//! - Precise (re-encoding at a set bitrate): the bitrates times the length.
//!   Encoders keep the average only roughly, so this is close, not exact.
//!
//! Until the index is read, the fast mode falls back on the file's average
//! bitrates and says so.

use crate::config::{ExportMode, OutputFormat};
use crate::encoders::Encoder;
use crate::export::{self, AudioOutput, Container, Settings};
use crate::probe::MediaInfo;
use crate::sizefit::{self, MB};
use crate::sizes::SizeIndex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accuracy {
    /// From the sizes of the packets that will be copied.
    Packets,
    /// From average bitrates, until the packet sizes are read.
    Average,
    /// "Fit to size": the size the mode aims at.
    Target,
    /// Re-encoding at a set bitrate: as close as the encoder keeps to it.
    Bitrate,
    /// WebM and GIF: what such files usually take; the picture itself decides.
    /// VP9 in one run keeps to a set bitrate only loosely, too.
    Rough,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    pub bytes: u64,
    pub accuracy: Accuracy,
    /// Where the result really starts (a keyframe in the fast mode).
    pub start: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub info: &'a MediaInfo,
    pub settings: &'a Settings,
    pub start: f64,
    pub end: f64,
    /// Packet sizes, once read.
    pub sizes: Option<&'a SizeIndex>,
    /// The keyframe at or before `start`, when the frame index knows it.
    pub keyframe: Option<f64>,
}

/// Bit/s assumed for an audio track whose bitrate the file does not state.
const GUESSED_AUDIO_BPS: f64 = 160_000.0;
/// AAC frames are 1024 samples; the encoder works at 48 kHz.
const AAC_PACKETS_PER_SECOND: f64 = 48_000.0 / 1024.0;

/// What the container has to describe.
struct Layout {
    container: Container,
    seconds: f64,
    video_packets: f64,
    keyframes: f64,
    /// Packets of each audio track.
    audio_packets: Vec<f64>,
    /// B-frames: MP4 stores a composition offset for every frame.
    reordered: bool,
    /// Share of video packets whose duration changes (see `StreamSizes::irregular`).
    irregular: f64,
}

/// The container's own bytes: headers and the index of every packet. The MP4
/// numbers were measured box by box on ffmpeg's output.
fn overhead(l: &Layout) -> f64 {
    let audio_total: f64 = l.audio_packets.iter().sum();
    let audio_most = l.audio_packets.iter().copied().fold(0.0, f64::max);
    let audio_tracks = l.audio_packets.len() as f64;
    match l.container {
        Container::Mp4 => {
            // ftyp, mvhd, udta, free and the mdat header; each track's description.
            let mut bytes = 260.0 + 650.0 + 520.0 * audio_tracks;
            // A size for every packet (stsz), an entry for every keyframe (stss).
            bytes += 4.0 * (l.video_packets + audio_total) + 4.0 * l.keyframes;
            if audio_tracks > 0.0 {
                // ffmpeg interleaves finely: every audio packet is a chunk of its
                // own and cuts the picture into as many chunks. Each chunk has an
                // offset (stco); the picture's chunks of one and two frames take
                // an stsc entry about every other chunk.
                let video_chunks = l.video_packets.min(audio_most);
                bytes += 4.0 * (video_chunks + audio_total) + 6.7 * video_chunks;
            }
            // Every change of frame duration (stts), every composition offset (ctts).
            bytes += 8.0 * l.irregular * l.video_packets;
            if l.reordered {
                bytes += 8.0 * l.video_packets;
            }
            bytes
        }
        // WebM is Matroska; a GIF is only ever estimated whole.
        Container::Mkv | Container::WebM | Container::Gif => {
            // Headers, track entries and tags; per block its ID, size, track,
            // time and flags; a cue for every keyframe; a cluster every 5 s.
            1_000.0
                + 250.0 * (1.0 + audio_tracks)
                + 8.0 * (l.video_packets + audio_total)
                + 12.0 * l.keyframes
                + 4.0 * l.seconds
        }
    }
}
pub fn estimate(input: &Input) -> Option<Estimate> {
    let info = input.info;
    let end = input.end.min(info.duration);
    let start = input.start.max(0.0);
    if end <= start {
        return None;
    }
    let rough = |bytes: u64| Estimate {
        bytes,
        accuracy: Accuracy::Rough,
        start,
    };
    match input.settings.format {
        OutputFormat::Gif if input.settings.mode != ExportMode::FitSize => {
            return Some(rough(export::estimate_gif(
                info,
                input.settings.gif,
                start,
                end,
            )));
        }
        OutputFormat::WebM if input.settings.mode != ExportMode::FitSize => {
            return export::estimate_webm(info, input.settings, start, end).map(rough);
        }
        _ => {}
    }
    match input.settings.mode {
        ExportMode::Fast => fast(input, start, end),
        ExportMode::FitSize => fit(input, start, end),
        ExportMode::Precise => precise(input, start, end),
    }
}

/// The stream copy: the packets themselves.
fn fast(input: &Input, start: f64, end: f64) -> Option<Estimate> {
    let info = input.info;
    let settings = input.settings;
    let layout = export::audio_layout(info, settings);
    let container = export::container_for(info, settings);
    let frame = info.video.frame_duration();
    match input.sizes {
        Some(sizes) => {
            let k = sizes.video.keyframe_at_or_before(start).unwrap_or(0.0);
            // ffmpeg copies while a packet's decoding time is before the end;
            // with B-frames that runs by the reordering delay past it.
            let video_end = end + info.video.reorder_delay as f64 * frame;
            // Copied audio starts at the output seek point, a frame or so of
            // reordering delay before the keyframe (see `export::copy_margin`).
            let audio_from = if k > 0.0 {
                (k - (info.video.reorder_delay as f64 + 1.0) * frame).max(0.0)
            } else {
                0.0
            };
            let mut bytes = sizes.video.bytes_between(k, video_end) as f64;
            let mut audio_packets = Vec::new();
            for out in &layout {
                match *out {
                    AudioOutput::Copy(ordinal) => {
                        let track = sizes.audio.get(ordinal)?;
                        bytes += track.bytes_between(audio_from, end) as f64;
                        audio_packets.push(track.packets_between(audio_from, end) as f64);
                    }
                    AudioOutput::Encode => {
                        bytes += encoded_audio_bytes(end - k);
                        audio_packets.push((end - k) * AAC_PACKETS_PER_SECOND);
                    }
                }
            }
            bytes += overhead(&Layout {
                container,
                seconds: end - k,
                video_packets: sizes.video.packets_between(k, video_end) as f64,
                keyframes: sizes.video.keyframes_between(k, video_end) as f64,
                audio_packets,
                reordered: info.video.reorder_delay > 0,
                irregular: sizes.video.irregular(),
            });
            Some(Estimate {
                bytes: bytes.round() as u64,
                accuracy: Accuracy::Packets,
                start: k,
            })
        }
        None => {
            let k = input
                .keyframe
                .filter(|&k| k <= start + 1e-6)
                .unwrap_or(start);
            let seconds = end - k;
            let rates = average_rates(info)?;
            let mut bits = rates.video * seconds;
            for out in &layout {
                bits += match *out {
                    AudioOutput::Copy(ordinal) => rates.audio.get(ordinal)? * seconds,
                    AudioOutput::Encode => encoded_audio_bytes(seconds) * 8.0,
                };
            }
            let bytes = bits / 8.0
                + overhead(&Layout {
                    container,
                    seconds,
                    video_packets: seconds * info.video.fps(),
                    keyframes: seconds / 2.0,
                    audio_packets: vec![seconds * AAC_PACKETS_PER_SECOND; layout.len()],
                    reordered: info.video.reorder_delay > 0,
                    irregular: 0.0,
                });
            Some(Estimate {
                bytes: bytes.round() as u64,
                accuracy: Accuracy::Average,
                start: k,
            })
        }
    }
}

/// The MP4 of a re-encoding mode: libx264 and libx265 use B-frames and a
/// keyframe at most every 250 frames; the source's timestamps are kept unless
/// the frame rate is lowered.
fn encoded_overhead(
    input: &Input,
    seconds: f64,
    fps: f64,
    audio_tracks: usize,
    fps_changed: bool,
) -> f64 {
    let frames = seconds * fps;
    let irregular = match input.sizes {
        Some(s) if !fps_changed => s.video.irregular(),
        _ => 0.0,
    };
    overhead(&Layout {
        container: Container::Mp4,
        seconds,
        video_packets: frames,
        keyframes: (frames / 250.0).ceil(),
        audio_packets: vec![seconds * AAC_PACKETS_PER_SECOND; audio_tracks],
        reordered: true,
        irregular,
    })
}

/// Bytes of AAC at the bitrate encoded tracks get outside "fit to size".
fn encoded_audio_bytes(seconds: f64) -> f64 {
    export::AUDIO_KBPS as f64 * 1000.0 / 8.0 * seconds.max(0.0)
}

pub(crate) struct Rates {
    pub(crate) video: f64,
    /// One per entry of `MediaInfo::audio`.
    pub(crate) audio: Vec<f64>,
}

/// Average bitrates of the streams, bit/s: stated by the file, or the file's
/// own average shared out.
pub(crate) fn average_rates(info: &MediaInfo) -> Option<Rates> {
    let total = info
        .bit_rate
        .or_else(|| Some(info.size? as f64 * 8.0 / info.duration))
        .filter(|b| *b > 0.0);
    let audio: Vec<f64> = info
        .audio
        .iter()
        .map(|a| a.bit_rate.unwrap_or(GUESSED_AUDIO_BPS))
        .collect();
    let video = match info.video.bit_rate {
        Some(v) => v,
        None => (total? - audio.iter().sum::<f64>()).max(total? * 0.1),
    };
    Some(Rates { video, audio })
}

/// "Fit to size": the size its plan aims at, plus the MP4's own bytes.
fn fit(input: &Input, start: f64, end: f64) -> Option<Estimate> {
    let plan = export::fit_plan(input.info, input.settings, start, end).ok()?;
    let seconds = end - start;
    let bytes = plan.expected_bytes as f64
        + encoded_overhead(
            input,
            seconds,
            plan.fps,
            plan.audio_tracks,
            plan.fps_reduced,
        );
    Some(Estimate {
        bytes: bytes.round() as u64,
        accuracy: Accuracy::Target,
        start,
    })
}

/// Re-encoding at a set bitrate: the bitrates times the length, plus the MP4.
fn precise(input: &Input, start: f64, end: f64) -> Option<Estimate> {
    let info = input.info;
    let seconds = end - start;
    let out = export::precise_out(info, input.settings);
    let audio_tracks = export::audio_outputs(info, input.settings);
    let kbps = out.video_kbps as f64 + out.audio_kbps as f64 * audio_tracks as f64;
    let bytes = kbps * 1000.0 / 8.0 * seconds
        + encoded_overhead(input, seconds, out.fps, audio_tracks, out.fps_changed);
    Some(Estimate {
        bytes: bytes.round() as u64,
        accuracy: Accuracy::Bitrate,
        start,
    })
}

/// How an estimate compares with a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// Clearly under the limit.
    Fits,
    /// Under it, but closer than [`TIGHT_SHARE`] (wider for a set bitrate).
    Tight,
    /// Over it this many times.
    Over(f64),
}

/// Closer to the limit than this share is "tight".
pub const TIGHT_SHARE: f64 = 0.95;
/// The same for a set bitrate: one-pass encoders miss their average by
/// several per cent either way.
pub const BITRATE_TIGHT_SHARE: f64 = 0.9;

pub fn verdict(estimate: &Estimate, limit_mb: f64) -> Verdict {
    let limit = limit_mb * MB;
    let bytes = estimate.bytes as f64;
    if bytes > limit {
        return Verdict::Over(bytes / limit);
    }
    let tight = match estimate.accuracy {
        // The mode makes the file fit; being close to the limit is its aim.
        Accuracy::Target => return Verdict::Fits,
        Accuracy::Bitrate => BITRATE_TIGHT_SHARE,
        Accuracy::Packets | Accuracy::Average | Accuracy::Rough => TIGHT_SHARE,
    };
    if bytes > limit * tight {
        Verdict::Tight
    } else {
        Verdict::Fits
    }
}

/// Why "fit to size" with this limit cannot help, if it cannot: the fragment is
/// too long even at the lowest quality.
pub fn fit_refusal(
    info: &MediaInfo,
    settings: &Settings,
    start: f64,
    end: f64,
    limit_mb: f64,
) -> Option<sizefit::Refusal> {
    if settings.format == OutputFormat::Gif {
        return export::gif_refusal(info, settings.gif, start, end, limit_mb);
    }
    let settings = Settings {
        mode: ExportMode::FitSize,
        encoder: Encoder::Cpu,
        size_limit_mb: limit_mb,
        ..settings.clone()
    };
    export::fit_plan(info, &settings, start, end).err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AudioMode, PreciseSettings, VideoCodec};
    use crate::decode::tests::info;
    use crate::export::TrackSetting;
    use crate::sizes::tests::index;

    fn settings(mode: ExportMode, audio_mode: AudioMode, tracks: &[(bool, f32)]) -> Settings {
        Settings {
            format: OutputFormat::Mp4,
            gif: Default::default(),
            mode,
            codec: VideoCodec::H264,
            precise: PreciseSettings::default(),
            encoder: Encoder::Cpu,
            tuning: Default::default(),
            fallback: true,
            audio_mode,
            tracks: tracks
                .iter()
                .map(|&(enabled, volume)| TrackSetting { enabled, volume })
                .collect(),
            size_limit_mb: 10.0,
        }
    }

    fn run(
        info: &MediaInfo,
        s: &Settings,
        start: f64,
        end: f64,
        sizes: Option<&SizeIndex>,
    ) -> Option<Estimate> {
        estimate(&Input {
            info,
            settings: s,
            start,
            end,
            sizes,
            keyframe: None,
        })
    }

    /// Bytes of the fixture's video from keyframe `k` to `end`, frames at 1/60 s.
    fn video_bytes(k: f64, end: f64) -> f64 {
        let first = (k * 60.0).round() as usize;
        let last = (end * 60.0 - 1e-9).ceil() as usize;
        (first..last)
            .map(|n| if n % 120 == 0 { 50_000.0 } else { 10_000.0 })
            .sum()
    }

    fn close(actual: u64, expected: f64, share: f64) -> bool {
        (actual as f64 - expected).abs() <= expected * share
    }

    #[test]
    fn fast_mode_counts_the_copied_packets() {
        let mut i = info(&[1]);
        i.video.reorder_delay = 0;
        let idx = index(&i, 100.0);
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.0)]);
        for (start, end) in [(0.0, 10.0), (4.0, 30.5), (20.0, 99.0)] {
            let e = run(&i, &s, start, end, Some(&idx)).unwrap();
            assert_eq!(e.accuracy, Accuracy::Packets);
            assert_eq!(e.start, start);
            let audio = (end - start) * 48_000.0 / 1024.0 * 500.0;
            let expected = video_bytes(start, end) + audio;
            // The rest is the container: well under 1 % here.
            assert!(
                e.bytes as f64 > expected && close(e.bytes, expected, 0.01),
                "{start}..{end}: {} vs {expected}",
                e.bytes
            );
        }
    }

    #[test]
    fn a_range_without_keyframes_starts_at_the_previous_one() {
        let mut i = info(&[]);
        i.video.reorder_delay = 0;
        let idx = index(&i, 100.0);
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[]);
        // 5.0..5.5 holds no keyframe: the copy starts at 4.0.
        let e = run(&i, &s, 5.0, 5.5, Some(&idx)).unwrap();
        assert_eq!(e.start, 4.0);
        assert!(close(e.bytes, video_bytes(4.0, 5.5), 0.02), "{}", e.bytes);
        // A very short fragment still costs the whole run from the keyframe.
        let tiny = run(&i, &s, 5.98, 5.99, Some(&idx)).unwrap();
        assert!(tiny.bytes as f64 >= video_bytes(4.0, 5.99));
        // Start equal to the end, or past it: nothing to estimate.
        assert_eq!(run(&i, &s, 5.0, 5.0, Some(&idx)), None);
        assert_eq!(run(&i, &s, 6.0, 5.0, Some(&idx)), None);
    }

    #[test]
    fn file_without_audio() {
        let i = info(&[]);
        let idx = index(&i, 100.0);
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[]);
        let e = run(&i, &s, 0.0, 10.0, Some(&idx)).unwrap();
        assert!(
            close(e.bytes, video_bytes(0.0, 10.0 + 2.0 / 60.0), 0.01),
            "{}",
            e.bytes
        );
    }

    #[test]
    fn several_tracks_mixed_or_separate() {
        let mut i = info(&[1, 2]);
        i.video.reorder_delay = 0;
        let idx = index(&i, 100.0);
        let video = video_bytes(10.0, 20.0);
        let copied_track = 10.0 * 48_000.0 / 1024.0 * 500.0;
        let encoded_track = 192_000.0 / 8.0 * 10.0;

        // Separate: both tracks copied.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Separate,
            &[(true, 1.0), (true, 1.0)],
        );
        let both = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert!(
            close(both.bytes, video + 2.0 * copied_track, 0.01),
            "{}",
            both.bytes
        );
        // One of them off: one track less.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Separate,
            &[(true, 1.0), (false, 1.0)],
        );
        let one = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert!(
            close(one.bytes, video + copied_track, 0.01),
            "{}",
            one.bytes
        );
        // A louder track is re-encoded at 192 kbit/s, not copied.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Separate,
            &[(true, 1.5), (true, 1.0)],
        );
        let louder = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert!(
            close(louder.bytes, video + encoded_track + copied_track, 0.01),
            "{}",
            louder.bytes
        );
        // Mixed: one encoded track instead of two copied ones.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Mix,
            &[(true, 1.0), (true, 1.0)],
        );
        let mixed = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert!(
            close(mixed.bytes, video + encoded_track, 0.01),
            "{}",
            mixed.bytes
        );
        // "Mixing" a single unchanged track copies it.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Mix,
            &[(false, 1.0), (true, 1.0)],
        );
        let single = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert_eq!(single.bytes, one.bytes);
        // Everything off: the picture only.
        let s = settings(
            ExportMode::Fast,
            AudioMode::Mix,
            &[(false, 1.0), (false, 1.0)],
        );
        let silent = run(&i, &s, 10.0, 20.0, Some(&idx)).unwrap();
        assert!(close(silent.bytes, video, 0.01), "{}", silent.bytes);
    }

    #[test]
    fn without_the_index_average_bitrates_are_used() {
        let i = info(&[1]);
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.0)]);
        let e = estimate(&Input {
            info: &i,
            settings: &s,
            start: 5.0,
            end: 15.0,
            sizes: None,
            keyframe: Some(4.0),
        })
        .unwrap();
        assert_eq!((e.accuracy, e.start), (Accuracy::Average, 4.0));
        // 8 Mbit/s of video and 160 kbit/s of audio for 11 s.
        assert!(
            close(e.bytes, 8_160_000.0 / 8.0 * 11.0, 0.01),
            "{}",
            e.bytes
        );
        // Nothing known about the bitrates: no number at all.
        let mut unknown = i.clone();
        unknown.video.bit_rate = None;
        unknown.bit_rate = None;
        unknown.size = None;
        assert_eq!(run(&unknown, &s, 5.0, 15.0, None), None);
        // Only the file's size: shared out between the streams.
        unknown.size = Some(110_000_000);
        let e = run(&unknown, &s, 0.0, 100.0, None).unwrap();
        assert!(close(e.bytes, 110_000_000.0, 0.01), "{}", e.bytes);
    }

    #[test]
    fn fit_to_size_is_its_target() {
        let i = info(&[1]);
        let s = settings(ExportMode::FitSize, AudioMode::Mix, &[(true, 1.0)]);
        let e = run(&i, &s, 0.0, 30.0, None).unwrap();
        assert_eq!(e.accuracy, Accuracy::Target);
        let target = 10.0 * MB * sizefit::TARGET_SHARE;
        assert!(
            e.bytes as f64 <= 10.0 * MB && close(e.bytes, target, 0.01),
            "{}",
            e.bytes
        );
        assert_eq!(verdict(&e, 10.0), Verdict::Fits);
        // Too long for the limit: the mode refuses, so there is no size.
        let mut long = i.clone();
        long.duration = 1000.0;
        assert_eq!(run(&long, &s, 0.0, 1000.0, None), None);
        assert!(matches!(
            fit_refusal(&long, &s, 0.0, 1000.0, 10.0),
            Some(sizefit::Refusal::TooLong { max_duration, .. }) if max_duration > 300.0 && max_duration < 500.0
        ));
        assert_eq!(fit_refusal(&i, &s, 0.0, 30.0, 10.0), None);
    }

    #[test]
    fn precise_counts_its_bitrates() {
        let i = info(&[1, 2]);
        let idx = index(&i, 100.0);
        // As the source: 8 Mbit/s of video and two tracks of 160 kbit/s, for 30 s.
        let s = settings(
            ExportMode::Precise,
            AudioMode::Separate,
            &[(true, 1.0), (true, 1.0)],
        );
        let e = run(&i, &s, 10.0, 40.0, Some(&idx)).unwrap();
        assert_eq!(e.accuracy, Accuracy::Bitrate);
        let media = (8_000_000.0 + 2.0 * 160_000.0) / 8.0 * 30.0;
        assert!(
            e.bytes as f64 > media && close(e.bytes, media, 0.01),
            "{}",
            e.bytes
        );

        // Set: 720p30 at 2 Mbit/s, the two tracks mixed into one of 96 kbit/s.
        let mut s = settings(
            ExportMode::Precise,
            AudioMode::Mix,
            &[(true, 1.0), (true, 1.0)],
        );
        s.precise = PreciseSettings {
            short_side: Some(720),
            fps: Some(30.0),
            video_mbps: Some(2.0),
            audio: true,
            audio_kbps: Some(96),
        };
        let e = run(&i, &s, 10.0, 40.0, Some(&idx)).unwrap();
        assert!(
            close(e.bytes, 2_096_000.0 / 8.0 * 30.0, 0.01),
            "{}",
            e.bytes
        );
        // Sound off: the picture only.
        s.precise.audio = false;
        let e = run(&i, &s, 10.0, 40.0, None).unwrap();
        assert!(
            close(e.bytes, 2_000_000.0 / 8.0 * 30.0, 0.01),
            "{}",
            e.bytes
        );
        // Nothing known about the source's bitrate: still a number.
        let mut unknown = i.clone();
        unknown.video.bit_rate = None;
        unknown.bit_rate = None;
        unknown.size = None;
        let s = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        assert!(run(&unknown, &s, 0.0, 10.0, None).is_some());
    }

    #[test]
    fn verdicts() {
        let e = |bytes: f64, accuracy| Estimate {
            bytes: bytes as u64,
            accuracy,
            start: 0.0,
        };
        assert_eq!(
            verdict(&e(8.0 * MB, Accuracy::Packets), 10.0),
            Verdict::Fits
        );
        assert_eq!(
            verdict(&e(9.6 * MB, Accuracy::Packets), 10.0),
            Verdict::Tight
        );
        assert_eq!(
            verdict(&e(10.0 * MB, Accuracy::Packets), 10.0),
            Verdict::Tight
        );
        assert_eq!(
            verdict(&e(25.0 * MB, Accuracy::Packets), 10.0),
            Verdict::Over(2.5)
        );
        assert_eq!(
            verdict(&e(8.0 * MB, Accuracy::Bitrate), 10.0),
            Verdict::Fits
        );
        assert_eq!(
            verdict(&e(9.2 * MB, Accuracy::Bitrate), 10.0),
            Verdict::Tight
        );
        assert_eq!(verdict(&e(9.9 * MB, Accuracy::Target), 10.0), Verdict::Fits);
    }
}
