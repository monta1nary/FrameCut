//! Audio peaks at several levels of detail, so that drawing a two hour track
//! costs the same as drawing a two second one.

use std::io::Read;
use std::process::Stdio;

use anyhow::{Context, Result, bail};

use crate::probe::MediaInfo;
use crate::process::{self, CancelToken, Priority, Proc};
use crate::tools::FfTools;

/// Sample rate the tracks are decoded at for peaks: enough for their
/// outline, a quarter of the data of 16 kHz stereo through the pipe.
pub const RATE: u32 = 8_000;
/// The disk cache's file: its buckets are of [`RATE`], so a cache made at
/// another rate (the `waveform.bin` of before) is not read.
pub const CACHE_FILE: &str = "waveform-8k.bin";
/// Samples per bucket at the finest level: 125 buckets per second.
pub const BASE: usize = 64;
/// Each level merges this many buckets of the previous one.
pub const FACTOR: usize = 4;
pub const LEVELS: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peak {
    pub min: i16,
    pub max: i16,
}

impl Peak {
    const EMPTY: Peak = Peak {
        min: i16::MAX,
        max: i16::MIN,
    };

    fn merge(self, other: Peak) -> Peak {
        Peak {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn is_empty(self) -> bool {
        self.min > self.max
    }
}

/// The loudest sample is drawn this high in a normalized waveform.
pub const NORMAL_PEAK: f32 = 0.9;
/// A normalized waveform is made at most this much taller: near silence
/// stays near silence instead of becoming a wall of noise.
pub const MAX_GAIN: f32 = 32.0;
/// A sample at least this loud counts as clipped (full scale).
pub const CLIPPED: f32 = 32767.0 / 32768.0;

/// How much taller a track's waveform is drawn so that its loudest sample
/// reaches [`NORMAL_PEAK`]. Silence is left as it is.
pub fn normal_gain(loudest: f32) -> f32 {
    if loudest * MAX_GAIN < NORMAL_PEAK / 4.0 {
        return 1.0;
    }
    (NORMAL_PEAK / loudest).min(MAX_GAIN)
}

pub fn bucket_seconds(level: usize) -> f64 {
    (BASE * FACTOR.pow(level as u32)) as f64 / RATE as f64
}

#[derive(Debug, Clone)]
pub struct TrackPeaks {
    levels: Vec<Vec<Peak>>,
    pending: Peak,
    pending_samples: usize,
    /// The largest sample so far, without its sign (0..=32768).
    loudest: u16,
}

impl Default for TrackPeaks {
    fn default() -> Self {
        Self {
            levels: vec![Vec::new(); LEVELS],
            pending: Peak::EMPTY,
            pending_samples: 0,
            loudest: 0,
        }
    }
}

impl TrackPeaks {
    /// One stereo sample: the peak covers both channels.
    fn push_sample(&mut self, left: i16, right: i16) {
        self.pending = self.pending.merge(Peak {
            min: left.min(right),
            max: left.max(right),
        });
        self.pending_samples += 1;
        if self.pending_samples == BASE {
            self.push_bucket(self.pending);
            self.pending = Peak::EMPTY;
            self.pending_samples = 0;
        }
    }

    fn push_bucket(&mut self, peak: Peak) {
        let loudest = i32::from(peak.min)
            .unsigned_abs()
            .max(i32::from(peak.max).unsigned_abs());
        self.loudest = self.loudest.max(loudest.min(32768) as u16);
        self.levels[0].push(peak);
        for level in 1..LEVELS {
            let below = &self.levels[level - 1];
            if !below.len().is_multiple_of(FACTOR) {
                break;
            }
            let merged = below[below.len() - FACTOR..]
                .iter()
                .fold(Peak::EMPTY, |a, b| a.merge(*b));
            self.levels[level].push(merged);
        }
    }

    /// The largest sample so far, 0.0..=1.0.
    pub fn loudest(&self) -> f32 {
        f32::from(self.loudest) / 32768.0
    }

    /// Seconds of audio processed so far.
    pub fn known_seconds(&self) -> f64 {
        self.levels[0].len() as f64 * bucket_seconds(0)
    }

    /// One peak per column for `columns` equal columns covering `[t0, t1)`.
    /// `None` where the audio is not processed yet. Values are -1.0..=1.0.
    pub fn columns(&self, t0: f64, t1: f64, columns: usize) -> Vec<Option<(f32, f32)>> {
        if columns == 0 || t1 <= t0 {
            return Vec::new();
        }
        let column = (t1 - t0) / columns as f64;
        let level = (0..LEVELS)
            .rev()
            .find(|&l| bucket_seconds(l) <= column)
            .unwrap_or(0);
        let buckets = &self.levels[level];
        let width = bucket_seconds(level);
        (0..columns)
            .map(|c| {
                let a = t0 + c as f64 * column;
                let first = (a / width).floor().max(0.0) as usize;
                let last = (((a + column) / width).ceil() as usize).max(first + 1);
                if a < 0.0 || first >= buckets.len() {
                    return None;
                }
                let peak = buckets[first..last.min(buckets.len())]
                    .iter()
                    .fold(Peak::EMPTY, |acc, p| acc.merge(*p));
                (!peak.is_empty())
                    .then(|| (f32::from(peak.min) / 32768.0, f32::from(peak.max) / 32768.0))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Waveform {
    pub tracks: Vec<TrackPeaks>,
    pub complete: bool,
}

impl Waveform {
    pub fn new(tracks: usize) -> Self {
        Self {
            tracks: vec![TrackPeaks::default(); tracks],
            complete: false,
        }
    }

    /// Takes interleaved samples, two channels per track.
    pub fn push_interleaved(&mut self, samples: &[i16]) {
        let n = self.tracks.len();
        if n == 0 {
            return;
        }
        for frame in samples.chunks_exact(n * 2) {
            for (track, pair) in self.tracks.iter_mut().zip(frame.as_chunks::<2>().0) {
                track.push_sample(pair[0], pair[1]);
            }
        }
    }

    /// One sample per track per frame, in track order, as [`decode`] gives them.
    pub fn push_mono(&mut self, samples: &[i16]) {
        let n = self.tracks.len();
        if n == 0 {
            return;
        }
        for frame in samples.chunks_exact(n) {
            for (track, &s) in self.tracks.iter_mut().zip(frame) {
                track.push_sample(s, s);
            }
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.tracks.len() as u32).to_le_bytes());
        for track in &self.tracks {
            out.extend_from_slice(&(track.levels[0].len() as u64).to_le_bytes());
            for p in &track.levels[0] {
                out.extend_from_slice(&p.min.to_le_bytes());
                out.extend_from_slice(&p.max.to_le_bytes());
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let n = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let mut rest = bytes.get(4..)?;
        let mut waveform = Waveform::new(n);
        for track in &mut waveform.tracks {
            let count = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?) as usize;
            let body = rest.get(8..8 + count.checked_mul(4)?)?;
            for c in body.as_chunks::<4>().0 {
                track.push_bucket(Peak {
                    min: i16::from_le_bytes([c[0], c[1]]),
                    max: i16::from_le_bytes([c[2], c[3]]),
                });
            }
            rest = &rest[8 + count * 4..];
        }
        rest.is_empty().then_some(())?;
        waveform.complete = true;
        Some(waveform)
    }
}

/// The filter graph for peaks: every track brought to one channel at
/// [`RATE`], merged into one stream with a channel per track, in track order.
pub fn mono_graph(info: &MediaInfo) -> Option<String> {
    let n = info.audio.len();
    if n == 0 {
        return None;
    }
    let mut graph: Vec<String> = info
        .audio
        .iter()
        .enumerate()
        .map(|(k, track)| {
            let label = if n == 1 {
                "aout".to_string()
            } else {
                format!("t{k}")
            };
            format!(
                "[0:{}]aresample=async=1:first_pts=0,\
                 aformat=sample_fmts=s16:sample_rates={RATE}:channel_layouts=mono,apad[{label}]",
                track.index
            )
        })
        .collect();
    if n > 1 {
        let inputs: String = (0..n).map(|k| format!("[t{k}]")).collect();
        graph.push(format!("{inputs}amerge=inputs={n}[aout]"));
    }
    Some(graph.join(";"))
}

/// Decodes every audio track at [`RATE`] in one channel, handing over chunks
/// of whole frames (a sample per track) for [`Waveform::push_mono`]. They come
/// in order from the start, so the waveform is drawn as far as it goes.
pub fn decode(
    tools: &FfTools,
    info: &MediaInfo,
    cancel: &CancelToken,
    mut on_chunk: impl FnMut(&[i16]),
) -> Result<()> {
    let Some(graph) = mono_graph(info) else {
        return Ok(());
    };
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command
        .args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
        .arg(&info.path)
        .arg("-filter_complex")
        .arg(graph)
        .args(["-map", "[aout]", "-t"])
        .arg(format!("{:.6}", info.duration))
        .args(["-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut proc =
        Proc::spawn(command, cancel).context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
    let stderr = proc.stderr.take().map(process::drain_tail);
    let mut stdout = proc.stdout.take().context("no stdout")?;

    let frame_bytes = info.audio.len() * 2;
    let mut buf = vec![0u8; 256 * 1024];
    let mut filled = 0;
    let mut samples = Vec::with_capacity(buf.len() / 2);
    loop {
        let n = stdout.read(&mut buf[filled..]).unwrap_or(0);
        if n == 0 {
            break;
        }
        filled += n;
        let whole = filled - filled % frame_bytes;
        samples.clear();
        samples.extend(
            buf[..whole]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b)),
        );
        on_chunk(&samples);
        buf.copy_within(whole..filled, 0);
        filled -= whole;
    }
    let status = proc.wait()?;
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    if !status.success() {
        let log = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
        bail!("ffmpeg: {}", log.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stereo, both channels equal.
    fn square_wave(seconds: f64, amplitude: i16) -> Vec<i16> {
        (0..(seconds * RATE as f64) as usize)
            .flat_map(|i| {
                let s = if i % 32 < 16 { amplitude } else { -amplitude };
                [s, s]
            })
            .collect()
    }

    #[test]
    fn levels_agree() {
        let mut w = Waveform::new(1);
        w.push_interleaved(&square_wave(70.0, 1000));
        let track = &w.tracks[0];
        assert!((track.known_seconds() - 70.0).abs() < 0.01);
        // From a few buckets per column up to many seconds per column.
        for columns in [1, 10, 100, 10_000] {
            for col in track.columns(0.0, 60.0, columns) {
                let (lo, hi) = col.unwrap();
                assert!((hi - 1000.0 / 32768.0).abs() < 1e-6);
                assert!((lo + 1000.0 / 32768.0).abs() < 1e-6);
            }
        }
        let past = track.columns(60.0, 80.0, 4);
        assert!(past[0].is_some() && past[3].is_none(), "not decoded yet");
    }

    /// A quiet track is drawn with its loudest sample at 90 % of the height,
    /// a clipped one a little lower; silence and near silence are left alone.
    #[test]
    fn normalizing_brings_the_loudest_sample_to_ninety_percent() {
        for amplitude in [2000i16, 8192, 32767] {
            let mut w = Waveform::new(1);
            w.push_interleaved(&square_wave(2.0, amplitude));
            let track = &w.tracks[0];
            let gain = normal_gain(track.loudest());
            let highest = track
                .columns(0.0, 2.0, 50)
                .into_iter()
                .flatten()
                .map(|(lo, hi)| lo.abs().max(hi.abs()) * gain)
                .fold(0.0f32, f32::max);
            assert!(
                (highest - NORMAL_PEAK).abs() < 1e-4,
                "{amplitude}: {highest}"
            );
        }
        // After the cache: the same.
        let mut w = Waveform::new(1);
        w.push_interleaved(&square_wave(2.0, 4096));
        let again = Waveform::from_bytes(&w.to_bytes()).unwrap();
        assert_eq!(again.tracks[0].loudest(), w.tracks[0].loudest());
        assert!((normal_gain(w.tracks[0].loudest()) - 7.2).abs() < 1e-4);
        // Silence: as it is; near silence: at most MAX_GAIN.
        assert_eq!(normal_gain(0.0), 1.0);
        assert_eq!(normal_gain(0.001), 1.0);
        assert_eq!(normal_gain(0.01), MAX_GAIN);
        assert!(normal_gain(1.0) < 1.0);
    }

    #[test]
    fn interleaved_tracks_are_separated() {
        let mut w = Waveform::new(2);
        // Track A: left 100, right 300. Track B: -2000 on both.
        let samples: Vec<i16> = (0..RATE as usize)
            .flat_map(|_| [100, 300, -2000, -2000])
            .collect();
        w.push_interleaved(&samples);
        let a = w.tracks[0].columns(0.0, 1.0, 1)[0].unwrap();
        let b = w.tracks[1].columns(0.0, 1.0, 1)[0].unwrap();
        assert_eq!(
            a,
            (100.0 / 32768.0, 300.0 / 32768.0),
            "peak covers both channels"
        );
        assert!(b.0 < -0.06 && b.1 < -0.06);
    }

    #[test]
    fn cache_round_trip() {
        let mut w = Waveform::new(2);
        let samples: Vec<i16> = (0..RATE as usize * 4).map(|i| (i % 7000) as i16).collect();
        w.push_interleaved(&samples);
        let restored = Waveform::from_bytes(&w.to_bytes()).unwrap();
        assert!(restored.complete);
        assert_eq!(
            restored.tracks[1].columns(0.0, 1.5, 7),
            w.tracks[1].columns(0.0, 1.5, 7)
        );
        assert!(Waveform::from_bytes(&[2, 0, 0, 0, 1]).is_none());
    }
}
