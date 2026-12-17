//! Timestamps of video frames and keyframes.
//!
//! Reading every packet of a long recording takes a while, so the index is
//! filled in pieces: small windows around the places the user is looking at,
//! and the whole file in the background.

use std::io::{BufRead, BufReader};
use std::process::Stdio;

use anyhow::{Context, Result, bail};

use crate::probe::MediaInfo;
use crate::process::{self, CancelToken, Priority, Proc};
use crate::sizes;
use crate::tools::FfTools;

/// Two timestamps closer than this are the same frame.
pub const EPS: f64 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Packet {
    /// Seconds from the start of the file.
    pub time: f64,
    pub keyframe: bool,
}

#[derive(Debug, Default, Clone)]
pub struct FrameIndex {
    frames: Vec<f64>,
    keyframes: Vec<f64>,
    /// Sorted, non-overlapping ranges in which every frame is known.
    covered: Vec<(f64, f64)>,
}

fn merge_sorted(target: &mut Vec<f64>, mut new: Vec<f64>) {
    if new.is_empty() {
        return;
    }
    new.sort_by(f64::total_cmp);
    // Appending is the common case while the file is read front to back.
    let append = target.last().is_none_or(|last| *last < new[0] - EPS);
    target.append(&mut new);
    if !append {
        target.sort_by(f64::total_cmp);
    }
    target.dedup_by(|a, b| (*a - *b).abs() < EPS);
}

/// Index of the last element `<= t` (with tolerance).
fn at_or_before(sorted: &[f64], t: f64) -> Option<usize> {
    sorted.partition_point(|v| *v <= t + EPS).checked_sub(1)
}

impl FrameIndex {
    /// Adds packets and marks `range` as fully known.
    pub fn insert(&mut self, packets: &[Packet], range: (f64, f64)) {
        merge_sorted(&mut self.frames, packets.iter().map(|p| p.time).collect());
        merge_sorted(
            &mut self.keyframes,
            packets
                .iter()
                .filter(|p| p.keyframe)
                .map(|p| p.time)
                .collect(),
        );
        if range.1 > range.0 {
            self.covered.push(range);
            self.covered.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f64, f64)> = Vec::with_capacity(self.covered.len());
            for (from, to) in self.covered.drain(..) {
                match merged.last_mut() {
                    Some(last) if from <= last.1 + EPS => last.1 = last.1.max(to),
                    _ => merged.push((from, to)),
                }
            }
            self.covered = merged;
        }
    }

    pub fn is_covered(&self, from: f64, to: f64) -> bool {
        self.covered
            .iter()
            .any(|&(a, b)| a <= from + EPS && to <= b + EPS)
    }

    pub fn is_complete(&self, duration: f64) -> bool {
        self.is_covered(0.0, duration)
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn keyframes_between(&self, from: f64, to: f64) -> &[f64] {
        let a = self.keyframes.partition_point(|v| *v < from);
        let b = self.keyframes.partition_point(|v| *v <= to);
        &self.keyframes[a..b.max(a)]
    }

    /// The keyframe a stream copy starting at `t` would begin with, if known.
    pub fn keyframe_at_or_before(&self, t: f64) -> Option<f64> {
        let k = self.keyframes[at_or_before(&self.keyframes, t)?];
        self.is_covered(k, t.max(k)).then_some(k)
    }

    pub fn keyframe_after(&self, t: f64) -> Option<f64> {
        let k = *self
            .keyframes
            .get(self.keyframes.partition_point(|v| *v <= t + EPS))?;
        self.is_covered(t, k).then_some(k)
    }

    pub fn nearest_keyframe(&self, t: f64) -> Option<f64> {
        match (self.keyframe_at_or_before(t), self.keyframe_after(t)) {
            (Some(a), Some(b)) => Some(if t - a <= b - t { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    /// Timestamp of the frame on screen at `t`.
    pub fn frame_at(&self, t: f64) -> Option<f64> {
        let f = self.frames[at_or_before(&self.frames, t)?];
        self.is_covered(f, t.max(f)).then_some(f)
    }

    /// The `n`-th frame after (positive) or before (negative) the one on screen at `t`.
    pub fn step(&self, t: f64, n: isize) -> Option<f64> {
        let current = at_or_before(&self.frames, t)?;
        let target = current.checked_add_signed(n)?;
        let f = *self.frames.get(target)?;
        self.is_covered(f.min(self.frames[current]), f.max(t))
            .then_some(f)
    }

    /// Serialises a complete index for the cache.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.frames.len() * 9);
        out.extend_from_slice(&(self.frames.len() as u64).to_le_bytes());
        let mut keys = self.keyframes.iter().peekable();
        for &f in &self.frames {
            let is_key = keys.peek().is_some_and(|k| (**k - f).abs() < EPS);
            if is_key {
                keys.next();
            }
            out.extend_from_slice(&f.to_le_bytes());
            out.push(is_key as u8);
        }
        out
    }

    pub fn from_bytes(bytes: &[u8], duration: f64) -> Option<Self> {
        let count = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?) as usize;
        let body = bytes.get(8..)?;
        if body.len() != count.checked_mul(9)? {
            return None;
        }
        let packets: Vec<Packet> = body
            .as_chunks::<9>()
            .0
            .iter()
            .map(|c| {
                let (time, key) = c.split_first_chunk::<8>().unwrap_or((&[0; 8], &[0]));
                Packet {
                    time: f64::from_le_bytes(*time),
                    keyframe: key[0] != 0,
                }
            })
            .collect();
        let mut index = Self::default();
        index.insert(&packets, (0.0, duration + REORDER_MARGIN));
        Some(index)
    }
}

/// A packet of any stream as ffprobe lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    stream: Option<usize>,
    packet: Packet,
    size: u32,
}

/// Parses one line of `ffprobe -of compact` packet output.
fn parse_line(line: &str, start_time: f64) -> Option<Line> {
    let (mut pts, mut dts, mut keyframe, mut discard) = (None, None, false, false);
    let (mut stream, mut size) = (None, 0u32);
    for field in line.split('|') {
        match field.split_once('=') {
            Some(("stream_index", v)) => stream = v.parse::<usize>().ok(),
            Some(("pts_time", v)) => pts = v.parse::<f64>().ok(),
            Some(("dts_time", v)) => dts = v.parse::<f64>().ok(),
            Some(("size", v)) => size = v.parse::<u32>().unwrap_or(0),
            Some(("flags", v)) => {
                keyframe = v.starts_with('K');
                discard = v.contains('D');
            }
            _ => {}
        }
    }
    // Discarded packets are decoded but never shown (edit lists).
    if discard {
        return None;
    }
    Some(Line {
        stream,
        packet: Packet {
            time: pts.or(dts)? - start_time,
            keyframe,
        },
        size,
    })
}

/// `all_streams`: every stream's packets, otherwise the video's only.
fn read_packets(
    tools: &FfTools,
    info: &MediaInfo,
    interval: Option<String>,
    all_streams: bool,
    priority: Priority,
    cancel: &CancelToken,
    mut on_packet: impl FnMut(Line),
) -> Result<()> {
    let mut command = process::command(&tools.ffprobe, priority);
    command.args(["-v", "error"]);
    if !all_streams {
        command
            .arg("-select_streams")
            .arg(info.video.index.to_string());
    }
    command
        .args([
            "-show_entries",
            "packet=stream_index,pts_time,dts_time,size,flags",
        ])
        .args(["-of", "compact=p=0"]);
    if let Some(interval) = interval {
        command.arg("-read_intervals").arg(interval);
    }
    command
        .arg(&info.path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut proc =
        Proc::spawn(command, cancel).context(crate::tr!("error.start_tool", tool = "ffprobe"))?;
    let stderr = proc.stderr.take().map(process::drain_tail);
    let stdout = proc.stdout.take().context("no stdout")?;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if let Some(packet) = parse_line(&line, info.start_time) {
            on_packet(packet);
        }
    }
    let status = proc.wait()?;
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    if !status.success() {
        let log = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
        bail!("ffprobe: {}", log.trim());
    }
    Ok(())
}

pub struct Window {
    pub packets: Vec<Packet>,
    pub range: (f64, f64),
}

/// How far past the requested end packets are read, to catch reordered frames.
const REORDER_MARGIN: f64 = 1.0;

/// The range of frames fully known after reading from the keyframe at or before
/// `from` up to `to` plus the margin.
fn window_range(packets: &[Packet], from: f64, to: f64, duration: f64) -> (f64, f64) {
    let first_key = packets
        .iter()
        .filter(|p| p.keyframe)
        .map(|p| p.time)
        .fold(f64::INFINITY, f64::min);
    let begin = if from <= EPS {
        0.0
    } else if first_key.is_finite() {
        // Normally the seek lands at or before `from`; if not, claim only what was read.
        first_key
    } else {
        return (to, to);
    };
    let end = if to + REORDER_MARGIN >= duration {
        duration + REORDER_MARGIN
    } else {
        to
    };
    (begin, end)
}

/// Reads the packets around `[from, to]`.
pub fn read_window(
    tools: &FfTools,
    info: &MediaInfo,
    from: f64,
    to: f64,
    cancel: &CancelToken,
) -> Result<Window> {
    let from = from.max(0.0);
    let to = to.max(from);
    let interval = format!(
        "{:.6}%{:.6}",
        from + info.start_time,
        to + REORDER_MARGIN + info.start_time
    );
    let mut packets = Vec::new();
    read_packets(
        tools,
        info,
        Some(interval),
        false,
        Priority::Normal,
        cancel,
        |line| packets.push(line.packet),
    )?;
    let range = window_range(&packets, from, to, info.duration);
    Ok(Window { packets, range })
}

/// Reads the whole file, handing over batches of video packets as they arrive.
/// The sizes of the video and audio packets go into `sizes`.
pub fn read_all(
    tools: &FfTools,
    info: &MediaInfo,
    cancel: &CancelToken,
    sizes: &mut sizes::Builder,
    mut on_batch: impl FnMut(&[Packet], (f64, f64)),
) -> Result<()> {
    const BATCH: usize = 4096;
    let mut batch = Vec::with_capacity(BATCH);
    let mut covered_to = 0.0f64;
    let mut latest = 0.0f64;
    read_packets(
        tools,
        info,
        None,
        true,
        Priority::Background,
        cancel,
        |line| {
            let Some(stream) = line.stream else { return };
            let p = line.packet;
            sizes.push(stream, p.time, line.size, p.keyframe);
            if stream != info.video.index {
                return;
            }
            latest = latest.max(p.time);
            batch.push(p);
            if batch.len() >= BATCH {
                let to = (latest - REORDER_MARGIN).max(covered_to);
                on_batch(&batch, (0.0, to));
                covered_to = to;
                batch.clear();
            }
        },
    )?;
    on_batch(&batch, (0.0, info.duration.max(latest) + REORDER_MARGIN));
    Ok(())
}

/// Packets read from the file's start to tell steady frames from unsteady
/// ones (see [`crate::probe::pacing_of`]).
pub const PACING_SAMPLE: usize = 500;

/// The presentation times of the video's first `count` packets: one quick
/// read from the start of the file, in the background.
pub fn sample_times(
    tools: &FfTools,
    info: &MediaInfo,
    count: usize,
    cancel: &CancelToken,
) -> Result<Vec<f64>> {
    let mut times = Vec::with_capacity(count);
    read_packets(
        tools,
        info,
        Some(format!("%+#{count}")),
        false,
        Priority::Background,
        cancel,
        |line| {
            if times.len() < count {
                times.push(line.packet.time);
            }
        },
    )?;
    Ok(times)
}

/// The keyframe a fast export starting at `t` will really begin with.
pub fn keyframe_before(
    tools: &FfTools,
    info: &MediaInfo,
    t: f64,
    cancel: &CancelToken,
) -> Result<f64> {
    let window = read_window(tools, info, t, t, cancel)?;
    let found = window
        .packets
        .iter()
        .filter(|p| p.keyframe && p.time <= t + EPS)
        .map(|p| p.time)
        .fold(f64::NEG_INFINITY, f64::max);
    Ok(if found.is_finite() {
        found.max(0.0)
    } else {
        0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> FrameIndex {
        let packets: Vec<Packet> = (0..100)
            .map(|i| Packet {
                time: i as f64 * 0.1,
                keyframe: i % 20 == 0,
            })
            .collect();
        let mut index = FrameIndex::default();
        index.insert(&packets, (0.0, 10.0));
        index
    }

    #[test]
    fn parses_lines() {
        let l = parse_line(
            "stream_index=1|pts_time=2.400000|dts_time=2.333|size=4321|flags=K__",
            1.4,
        )
        .unwrap();
        assert!((l.packet.time - 1.0).abs() < 1e-9 && l.packet.keyframe);
        assert_eq!((l.stream, l.size), (Some(1), 4321));
        let l = parse_line("pts_time=N/A|dts_time=3.0|flags=___", 0.0).unwrap();
        assert_eq!(
            (l.packet.time, l.packet.keyframe, l.stream, l.size),
            (3.0, false, None, 0)
        );
        assert_eq!(parse_line("pts_time=1.0|flags=KD_", 0.0), None);
    }

    #[test]
    fn keyframe_lookup() {
        let index = index();
        assert_eq!(index.keyframe_at_or_before(3.9), Some(2.0));
        assert_eq!(index.keyframe_at_or_before(4.0), Some(4.0));
        assert_eq!(index.nearest_keyframe(3.9), Some(4.0));
        assert_eq!(index.nearest_keyframe(2.9), Some(2.0));
        assert_eq!(index.keyframes_between(1.0, 6.0), &[2.0, 4.0, 6.0]);
    }

    #[test]
    fn stepping() {
        let index = index();
        assert!((index.step(1.0, 1).unwrap() - 1.1).abs() < 1e-9);
        assert!((index.step(1.05, -1).unwrap() - 0.9).abs() < 1e-9);
        assert_eq!(index.step(0.0, -1), None);
        assert!((index.frame_at(1.05).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_regions_are_not_guessed() {
        let mut index = FrameIndex::default();
        let key = |time| Packet {
            time,
            keyframe: true,
        };
        index.insert(&[key(0.0)], (0.0, 5.0));
        index.insert(&[key(100.0)], (100.0, 105.0));
        // 0.0 is the last known keyframe before 50, but the gap is unexplored.
        assert_eq!(index.keyframe_at_or_before(50.0), None);
        assert_eq!(index.keyframe_at_or_before(102.0), Some(100.0));
        assert_eq!(index.keyframe_after(3.0), None);
    }

    #[test]
    fn adjacent_windows_merge() {
        let mut index = FrameIndex::default();
        index.insert(&[], (0.0, 5.0));
        index.insert(&[], (5.0, 9.0));
        assert!(index.is_covered(1.0, 8.0));
    }

    #[test]
    fn window_ranges() {
        let p = |time, keyframe| Packet { time, keyframe };
        let packets = [p(8.0, true), p(8.5, false), p(10.0, true)];
        assert_eq!(window_range(&packets, 9.0, 9.5, 100.0), (8.0, 9.5));
        assert_eq!(window_range(&packets, 0.0, 9.5, 100.0), (0.0, 9.5));
        assert_eq!(window_range(&packets, 9.0, 99.5, 100.0), (8.0, 101.0));
        assert_eq!(window_range(&[p(1.0, false)], 9.0, 9.5, 100.0), (9.5, 9.5));
    }

    #[test]
    fn cache_round_trip() {
        let index = index();
        let restored = FrameIndex::from_bytes(&index.to_bytes(), 10.0).unwrap();
        assert_eq!(restored.frames, index.frames);
        assert_eq!(restored.keyframes, index.keyframes);
        assert!(restored.is_complete(10.0));
        assert!(FrameIndex::from_bytes(&[1, 2, 3], 1.0).is_none());
    }
}
