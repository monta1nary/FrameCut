//! Sizes of every video and audio packet of a file, to tell how big a stream
//! copy of any fragment will be without running ffmpeg.
//!
//! Built once per file from the same ffprobe pass as the frame index (see
//! [`crate::frames::read_all`]) and kept in the media cache. Per packet it
//! holds 8 bytes: the presentation time (u32, units of 100 µs, enough for 119
//! hours) and the size (u32). Running totals are kept once per [`BLOCK`]
//! packets, so the bytes between two times take two binary searches and at most
//! 2 × 255 additions.

use crate::probe::MediaInfo;

/// Time units per second: 100 µs.
const TICKS: f64 = 10_000.0;
/// Packets per running total.
const BLOCK: usize = 256;

fn ticks(t: f64) -> u32 {
    (t * TICKS).round().clamp(0.0, u32::MAX as f64) as u32
}

fn seconds(ticks: u32) -> f64 {
    ticks as f64 / TICKS
}

/// One stream's packets, ordered by presentation time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamSizes {
    times: Vec<u32>,
    sizes: Vec<u32>,
    /// `blocks[b]` = bytes of the packets before `b * BLOCK`.
    blocks: Vec<u64>,
    /// Times of the keyframes, sorted.
    keyframes: Vec<u32>,
    /// Share of packets whose duration differs from the one before: MP4 stores
    /// a table entry for each change. High for timestamps rounded to
    /// milliseconds (Matroska), zero for a steady frame rate.
    irregular: f32,
}

impl StreamSizes {
    /// From (time in seconds, bytes, keyframe) in any order.
    pub fn from_packets(packets: &mut [(u32, u32, bool)]) -> Self {
        packets.sort_unstable_by_key(|p| p.0);
        let times: Vec<u32> = packets.iter().map(|p| p.0).collect();
        let sizes: Vec<u32> = packets.iter().map(|p| p.1).collect();
        let keyframes: Vec<u32> = packets.iter().filter(|p| p.2).map(|p| p.0).collect();
        Self::assemble(times, sizes, keyframes)
    }

    /// Share of steps between neighbouring times that differ from the step
    /// before by more than 0.2 ms.
    fn irregularity(times: &[u32]) -> f32 {
        if times.len() < 3 {
            return 0.0;
        }
        let changes = times
            .windows(3)
            .filter(|w| (i64::from(w[2]) - 2 * i64::from(w[1]) + i64::from(w[0])).abs() > 2)
            .count();
        changes as f32 / (times.len() - 2) as f32
    }

    fn assemble(times: Vec<u32>, sizes: Vec<u32>, keyframes: Vec<u32>) -> Self {
        let irregular = Self::irregularity(&times);
        let mut blocks = Vec::with_capacity(sizes.len() / BLOCK + 1);
        let mut total = 0u64;
        for (k, &size) in sizes.iter().enumerate() {
            if k % BLOCK == 0 {
                blocks.push(total);
            }
            total += u64::from(size);
        }
        Self {
            times,
            sizes,
            blocks,
            keyframes,
            irregular,
        }
    }

    pub fn irregular(&self) -> f64 {
        f64::from(self.irregular)
    }

    /// Keyframes at `from <= t < to`.
    pub fn keyframes_between(&self, from: f64, to: f64) -> usize {
        let (a, b) = (ticks(from.max(0.0)), ticks(to.max(0.0)));
        let first = self.keyframes.partition_point(|&t| t < a);
        self.keyframes
            .partition_point(|&t| t < b)
            .saturating_sub(first)
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    /// Bytes of the first `n` packets.
    fn prefix(&self, n: usize) -> u64 {
        if n == 0 {
            return 0;
        }
        let block = (n - 1) / BLOCK;
        let from = block * BLOCK;
        self.blocks[block]
            + self.sizes[from..n]
                .iter()
                .map(|&s| u64::from(s))
                .sum::<u64>()
    }

    pub fn total_bytes(&self) -> u64 {
        self.prefix(self.len())
    }

    /// Index range of the packets shown at `from <= t < to`.
    fn span(&self, from: f64, to: f64) -> (usize, usize) {
        let (a, b) = (ticks(from.max(0.0)), ticks(to.max(0.0)));
        let first = self.times.partition_point(|&t| t < a);
        let last = self.times.partition_point(|&t| t < b);
        (first, last.max(first))
    }

    /// Bytes of the packets shown at `from <= t < to`.
    pub fn bytes_between(&self, from: f64, to: f64) -> u64 {
        let (a, b) = self.span(from, to);
        self.prefix(b) - self.prefix(a)
    }

    pub fn packets_between(&self, from: f64, to: f64) -> usize {
        let (a, b) = self.span(from, to);
        b - a
    }

    /// The keyframe a stream copy starting at `t` begins with.
    pub fn keyframe_at_or_before(&self, t: f64) -> Option<f64> {
        // Half a tick of tolerance: `t` usually is a keyframe time itself.
        let n = self.keyframes.partition_point(|&k| k <= ticks(t));
        n.checked_sub(1).map(|i| seconds(self.keyframes[i]))
    }

    pub fn first_keyframe(&self) -> Option<f64> {
        self.keyframes.first().map(|&k| seconds(k))
    }

    /// Memory held, bytes.
    pub fn heap_bytes(&self) -> usize {
        self.times.capacity() * 4
            + self.sizes.capacity() * 4
            + self.blocks.capacity() * 8
            + self.keyframes.capacity() * 4
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.len() as u64).to_le_bytes());
        out.extend_from_slice(&(self.keyframes.len() as u64).to_le_bytes());
        for list in [&self.times, &self.sizes, &self.keyframes] {
            for v in list {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }

    fn read(bytes: &mut &[u8]) -> Option<Self> {
        let take_u64 = |bytes: &mut &[u8]| -> Option<u64> {
            let (head, rest) = bytes.split_first_chunk::<8>()?;
            *bytes = rest;
            Some(u64::from_le_bytes(*head))
        };
        let count = usize::try_from(take_u64(bytes)?).ok()?;
        let keys = usize::try_from(take_u64(bytes)?).ok()?;
        let mut list = |n: usize| -> Option<Vec<u32>> {
            let len = n.checked_mul(4)?;
            let body = bytes.get(..len)?;
            *bytes = &bytes[len..];
            Some(
                body.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_le_bytes(*c))
                    .collect(),
            )
        };
        let times = list(count)?;
        let sizes = list(count)?;
        let keyframes = list(keys)?;
        if !times.is_sorted() || !keyframes.is_sorted() {
            return None;
        }
        Some(Self::assemble(times, sizes, keyframes))
    }
}

/// Every packet size of a file's video and audio tracks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SizeIndex {
    pub video: StreamSizes,
    /// One per entry of [`MediaInfo::audio`], in the same order.
    pub audio: Vec<StreamSizes>,
}

/// Format marker of the cache file; a new layout gets a new one.
const MAGIC: &[u8; 8] = b"FCSIZES1";

impl SizeIndex {
    pub fn heap_bytes(&self) -> usize {
        self.video.heap_bytes()
            + self
                .audio
                .iter()
                .map(StreamSizes::heap_bytes)
                .sum::<usize>()
    }

    pub fn packet_count(&self) -> usize {
        self.video.len() + self.audio.iter().map(StreamSizes::len).sum::<usize>()
    }

    /// Serialises the index for the cache; the stream numbers are kept to check
    /// that the cache belongs to the same layout of the file.
    pub fn to_bytes(&self, info: &MediaInfo) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.packet_count() * 8);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(info.video.index as u64).to_le_bytes());
        out.extend_from_slice(&(info.audio.len() as u64).to_le_bytes());
        for a in &info.audio {
            out.extend_from_slice(&(a.index as u64).to_le_bytes());
        }
        self.video.write(&mut out);
        for a in &self.audio {
            a.write(&mut out);
        }
        out
    }

    pub fn from_bytes(bytes: &[u8], info: &MediaInfo) -> Option<Self> {
        let mut rest = bytes.strip_prefix(MAGIC.as_slice())?;
        let mut take_u64 = || -> Option<u64> {
            let (head, tail) = rest.split_first_chunk::<8>()?;
            rest = tail;
            Some(u64::from_le_bytes(*head))
        };
        if take_u64()? != info.video.index as u64 || take_u64()? != info.audio.len() as u64 {
            return None;
        }
        for a in &info.audio {
            if take_u64()? != a.index as u64 {
                return None;
            }
        }
        let video = StreamSizes::read(&mut rest)?;
        let audio = (0..info.audio.len())
            .map(|_| StreamSizes::read(&mut rest))
            .collect::<Option<Vec<_>>>()?;
        rest.is_empty().then_some(Self { video, audio })
    }
}

/// Collects packets while the file is read.
#[derive(Debug)]
pub struct Builder {
    video_index: usize,
    audio_indexes: Vec<usize>,
    video: Vec<(u32, u32, bool)>,
    audio: Vec<Vec<(u32, u32, bool)>>,
}

impl Builder {
    pub fn new(info: &MediaInfo) -> Self {
        Self {
            video_index: info.video.index,
            audio_indexes: info.audio.iter().map(|a| a.index).collect(),
            video: Vec::new(),
            audio: vec![Vec::new(); info.audio.len()],
        }
    }

    /// A packet of the stream with this absolute index; `time` in seconds from
    /// the start of the file. Packets of other streams are ignored, and so are
    /// audio keyframes: every audio packet is one.
    pub fn push(&mut self, stream: usize, time: f64, size: u32, keyframe: bool) {
        if stream == self.video_index {
            self.video.push((ticks(time), size, keyframe));
        } else if let Some(k) = self.audio_indexes.iter().position(|&i| i == stream) {
            self.audio[k].push((ticks(time), size, false));
        }
    }

    pub fn finish(mut self) -> SizeIndex {
        SizeIndex {
            video: StreamSizes::from_packets(&mut self.video),
            audio: self
                .audio
                .iter_mut()
                .map(|a| StreamSizes::from_packets(a))
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decode::tests::info;

    /// 60 fps video of 10 000-byte frames (keyframes 50 000 every 2 s) and audio
    /// tracks of 21.33 ms packets of 500 bytes each, `seconds` long.
    pub(crate) fn index(info: &MediaInfo, seconds: f64) -> SizeIndex {
        let mut b = Builder::new(info);
        let frames = (seconds * 60.0).round() as usize;
        for n in 0..frames {
            let key = n % 120 == 0;
            b.push(
                info.video.index,
                n as f64 / 60.0,
                if key { 50_000 } else { 10_000 },
                key,
            );
        }
        let packets = (seconds * 48_000.0 / 1024.0).round() as usize;
        for a in &info.audio {
            for n in 0..packets {
                b.push(a.index, n as f64 * 1024.0 / 48_000.0, 500, true);
            }
        }
        b.finish()
    }

    #[test]
    fn sums_and_counts_between_times() {
        let i = info(&[1]);
        let idx = index(&i, 100.0);
        assert_eq!(idx.video.len(), 6000);
        // 0..2 s: one keyframe and 119 other frames.
        assert_eq!(idx.video.bytes_between(0.0, 2.0), 50_000 + 119 * 10_000);
        assert_eq!(idx.video.packets_between(0.0, 2.0), 120);
        // A long range crosses many blocks: 50 GOPs.
        assert_eq!(
            idx.video.bytes_between(0.0, 100.0),
            50 * (50_000 + 119 * 10_000)
        );
        assert_eq!(idx.video.total_bytes(), idx.video.bytes_between(0.0, 1e9));
        // Half-open: the frame at exactly 2 s belongs to the next range.
        assert_eq!(idx.video.bytes_between(2.0, 2.0), 0);
        assert_eq!(idx.video.bytes_between(2.0, 2.0 + 1.0 / 120.0), 50_000);
        // Reversed or outside the file: nothing.
        assert_eq!(idx.video.bytes_between(5.0, 3.0), 0);
        assert_eq!(idx.video.bytes_between(200.0, 300.0), 0);
        assert_eq!(idx.audio[0].bytes_between(0.0, 1.0), 47 * 500);
    }

    #[test]
    fn sums_match_a_plain_loop_everywhere() {
        let i = info(&[]);
        let mut b = Builder::new(&i);
        // Decoding order with B-frames: presentation times are not sorted.
        let order = [0usize, 3, 1, 2, 6, 4, 5];
        for gop in 0..300 {
            for &n in &order {
                let frame = gop * 7 + n;
                b.push(
                    0,
                    frame as f64 * 0.01,
                    (frame * 37 % 1000) as u32 + 1,
                    n == 0,
                );
            }
        }
        let idx = b.finish().video;
        let all: Vec<(f64, u64)> = (0..2100)
            .map(|f| (f as f64 * 0.01, (f * 37 % 1000) as u64 + 1))
            .collect();
        for (from, to) in [
            (0.0, 21.0),
            (0.005, 3.333),
            (2.555, 2.556),
            (7.0, 20.995),
            (13.37, 13.38),
        ] {
            let expected: u64 = all
                .iter()
                .filter(|(t, _)| *t >= from - 1e-5 && *t < to - 1e-5)
                .map(|p| p.1)
                .sum();
            assert_eq!(idx.bytes_between(from, to), expected, "{from}..{to}");
        }
        assert_eq!(idx.keyframe_at_or_before(0.75), Some(0.70));
        assert_eq!(idx.keyframe_at_or_before(0.70), Some(0.70));
        assert_eq!(idx.keyframes_between(0.0, 0.71), 11);
        assert_eq!(idx.irregular(), 0.0, "a steady 100 fps");
    }

    #[test]
    fn millisecond_timestamps_are_irregular() {
        let i = info(&[]);
        let mut b = Builder::new(&i);
        // 60 fps in a 1 ms time base: 16, 17, 17, 16, 17, 17 ms…
        for n in 0..600 {
            b.push(
                0,
                (n as f64 * 1000.0 / 60.0).round() / 1000.0,
                100,
                n % 60 == 0,
            );
        }
        let irregular = b.finish().video.irregular();
        assert!((0.6..0.7).contains(&irregular), "{irregular}");
    }

    #[test]
    fn keyframes_and_edges() {
        let i = info(&[]);
        let idx = index(&i, 10.0);
        assert_eq!(idx.video.keyframe_at_or_before(5.5), Some(4.0));
        assert_eq!(idx.video.keyframe_at_or_before(4.0), Some(4.0));
        assert_eq!(idx.video.first_keyframe(), Some(0.0));
        assert!(idx.audio.is_empty());
        let empty = StreamSizes::default();
        assert_eq!(empty.bytes_between(0.0, 10.0), 0);
        assert_eq!(empty.keyframe_at_or_before(3.0), None);
        // Negative times (audio priming) count as the start.
        let mut b = Builder::new(&i);
        b.push(0, -0.02, 7, true);
        assert_eq!(b.finish().video.bytes_between(0.0, 0.001), 7);
    }

    #[test]
    fn cache_round_trip_and_checks() {
        let i = info(&[1, 2]);
        let idx = index(&i, 30.0);
        let bytes = idx.to_bytes(&i);
        assert_eq!(SizeIndex::from_bytes(&bytes, &i), Some(idx.clone()));
        // Another layout of streams, a cut file or garbage: not used.
        assert_eq!(SizeIndex::from_bytes(&bytes, &info(&[1])), None);
        assert_eq!(SizeIndex::from_bytes(&bytes[..bytes.len() - 1], &i), None);
        assert_eq!(SizeIndex::from_bytes(b"nonsense", &i), None);
        // 8 bytes a packet and a little.
        let per_packet = idx.heap_bytes() as f64 / idx.packet_count() as f64;
        assert!(per_packet < 8.2, "{per_packet}");
    }
}
