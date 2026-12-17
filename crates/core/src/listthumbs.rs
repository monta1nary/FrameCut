//! Thumbnails of the file list and of «Недавние»: one frame of a video, cut
//! to fill 16:9 without stretching (cover), with the video's length. Kept on
//! disk between runs, named by the file's path, size and modification time,
//! so a file that changes gets a new one.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use crate::process::{self, CancelToken, Priority};
use crate::tools::FfTools;

/// How big a thumbnail is made: never more than 160 pixels high, kept as a
/// small JPEG.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    /// A row of the file list, shown 64×36: sharp at 200 %.
    List,
    /// A card of «Недавние», shown up to about 190 wide: sharp at 150 %.
    Card,
}

impl Size {
    pub const fn pixels(self) -> (u32, u32) {
        match self {
            Size::List => (128, 72),
            Size::Card => (284, 160),
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Size::List => "l",
            Size::Card => "c",
        }
    }
}

/// Where in the video the frame is taken, as shares of its length: never the
/// very start, which is often black. A later share is tried only when the
/// frame before was dark.
pub const TRIES: [f64; 3] = [0.10, 0.25, 0.50];
/// A frame whose mean brightness (0–255) is under this counts as black.
pub const DARK: f32 = 24.0;

/// What was made of a video.
#[derive(Clone, Debug, PartialEq)]
pub struct Thumb {
    /// Seconds; `None` when ffprobe could not tell.
    pub duration: Option<f64>,
    pub size: (u32, u32),
    /// RGB, 3 bytes a pixel, row by row. `None`: no frame could be read (a
    /// broken file). It is not tried again until the file changes.
    pub rgb: Option<Vec<u8>>,
}

/// Mean brightness of an RGB picture, 0–255 (Rec. 601 weights).
pub fn mean_luma(rgb: &[u8]) -> f32 {
    let pixels = rgb.len() / 3;
    if pixels == 0 {
        return 0.0;
    }
    let sum: f64 = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[r, g, b]| 0.299 * f64::from(*r) + 0.587 * f64::from(*g) + 0.114 * f64::from(*b))
        .sum();
    (sum / pixels as f64) as f32
}

/// The video's length from its container, seconds.
pub fn duration(tools: &FfTools, path: &Path, cancel: &CancelToken) -> Option<f64> {
    let mut command = process::command(&tools.ffprobe, Priority::Background);
    command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path);
    let output = process::run(command, cancel).ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d > 0.0)
}

/// The frame at about `t` seconds (the keyframe at or before it: no other
/// frame is decoded), `size` big, filled and cut at the middle. One ffmpeg.
pub fn grab(
    tools: &FfTools,
    path: &Path,
    t: f64,
    size: Size,
    cancel: &CancelToken,
) -> Option<Vec<u8>> {
    let (w, h) = size.pixels();
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command
        .args(["-hide_banner", "-nostdin", "-v", "error", "-skip_frame", "nokey", "-noaccurate_seek", "-ss"])
        .arg(format!("{:.3}", t.max(0.0)))
        .arg("-i")
        .arg(path)
        // A capital V: never a cover picture stored as a video stream.
        .args(["-map", "0:V:0", "-frames:v", "1", "-an", "-sn", "-dn", "-vf"])
        .arg(format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase:flags=bilinear,crop={w}:{h},setsar=1,format=rgb24"
        ))
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]);
    let output = process::run(command, cancel).ok()?;
    let want = (w * h * 3) as usize;
    (output.stdout.len() >= want).then(|| output.stdout[..want].to_vec())
}

/// The thumbnail of `path`: its length, then a frame at 10 % of it, or at
/// 25 % or 50 % when that one is black. The brightest is kept if all are
/// dark; the first frame if none of those times could be read.
pub fn make(tools: &FfTools, path: &Path, size: Size, cancel: &CancelToken) -> Thumb {
    let duration = duration(tools, path, cancel);
    let times: Vec<f64> = match duration {
        Some(d) => TRIES.iter().map(|share| share * d).collect(),
        None => vec![0.0],
    };
    let mut best: Option<(f32, Vec<u8>)> = None;
    for &t in &times {
        if cancel.is_cancelled() {
            break;
        }
        let Some(rgb) = grab(tools, path, t, size, cancel) else {
            continue;
        };
        let luma = mean_luma(&rgb);
        if best.as_ref().is_none_or(|(l, _)| luma > *l) {
            best = Some((luma, rgb));
        }
        if luma >= DARK {
            break;
        }
    }
    if best.is_none() && times.iter().any(|&t| t > 0.0) && !cancel.is_cancelled() {
        best = grab(tools, path, 0.0, size, cancel).map(|rgb| (0.0, rgb));
    }
    Thumb {
        duration,
        size: size.pixels(),
        rgb: best.map(|(_, rgb)| rgb),
    }
}

/// `%LOCALAPPDATA%\FrameCut\cache\list-v1` on Windows: inside the one cache,
/// under its limit (see [`crate::cache`]).
pub fn default_root() -> Option<PathBuf> {
    Some(crate::config::cache_root()?.join(crate::cache::LIST_DIR))
}

/// Version 2: the picture as a JPEG. Files of version 1 (raw pixels) read as
/// nothing and are made again.
const MAGIC: &[u8; 4] = b"FCT2";
const HEADER: usize = 4 + 8 + 2 + 2 + 1;
/// Plenty for pictures this small: a card is about 10 KB instead of 136 KB.
const JPEG_QUALITY: u8 = 82;

fn encode(thumb: &Thumb) -> Vec<u8> {
    let (w, h) = thumb.size;
    let jpeg = thumb.rgb.as_deref().and_then(|rgb| {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .encode(rgb, w, h, image::ExtendedColorType::Rgb8)
            .ok()?;
        Some(out)
    });
    let mut bytes = Vec::with_capacity(HEADER + jpeg.as_ref().map_or(0, Vec::len));
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&thumb.duration.unwrap_or(f64::NAN).to_le_bytes());
    bytes.extend_from_slice(&(w as u16).to_le_bytes());
    bytes.extend_from_slice(&(h as u16).to_le_bytes());
    bytes.push(u8::from(jpeg.is_some()));
    bytes.extend_from_slice(jpeg.as_deref().unwrap_or_default());
    bytes
}

fn decode(bytes: &[u8]) -> Option<Thumb> {
    if bytes.len() < HEADER || &bytes[..4] != MAGIC {
        return None;
    }
    let duration = f64::from_le_bytes(bytes[4..12].try_into().ok()?);
    let w = u16::from_le_bytes(bytes[12..14].try_into().ok()?) as u32;
    let h = u16::from_le_bytes(bytes[14..16].try_into().ok()?) as u32;
    let rgb = match bytes[16] {
        0 => None,
        _ => {
            let picture =
                image::load_from_memory_with_format(&bytes[HEADER..], image::ImageFormat::Jpeg)
                    .ok()?
                    .to_rgb8();
            if picture.dimensions() != (w, h) {
                return None;
            }
            Some(picture.into_raw())
        }
    };
    Some(Thumb {
        duration: duration.is_finite().then_some(duration),
        size: (w, h),
        rgb,
    })
}
/// Thumbnails on disk, one small file each, under a limit in all.
pub struct DiskCache {
    root: PathBuf,
    limit: AtomicU64,
    /// Bytes in the folder; `u64::MAX` until counted.
    used: AtomicU64,
    pruning: Mutex<()>,
}

impl DiskCache {
    pub fn new(root: PathBuf, limit: u64) -> Self {
        Self {
            root,
            limit: AtomicU64::new(limit),
            used: AtomicU64::new(u64::MAX),
            pruning: Mutex::new(()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The limit from now on (the settings changed).
    pub fn set_limit(&self, limit: u64) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    fn path(&self, key: &str, size: Size) -> PathBuf {
        self.root.join(format!("{key}-{}.thumb", size.tag()))
    }

    /// The thumbnail saved under `key`, if any. Marks it as used, so that
    /// pruning keeps it.
    pub fn read(&self, key: &str, size: Size) -> Option<Thumb> {
        let path = self.path(key, size);
        let mut file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&path)
            .ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let _ = file.set_modified(SystemTime::now());
        let thumb = decode(&bytes);
        if thumb.is_none() {
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
        thumb
    }

    /// Saves through a temporary file, so a crash never leaves half of one.
    /// Past the limit, the least recently used are removed.
    pub fn write(&self, key: &str, size: Size, thumb: &Thumb) -> io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let path = self.path(key, size);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let bytes = encode(thumb);
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &path)?;
        if self.used.load(Ordering::Relaxed) == u64::MAX {
            self.used.store(self.total(), Ordering::Relaxed);
        } else {
            self.used.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        if self.used.load(Ordering::Relaxed) > self.limit.load(Ordering::Relaxed) {
            self.prune();
        }
        Ok(())
    }

    /// The thumbnails' files, oldest use first, with their sizes.
    fn files(&self) -> Vec<(SystemTime, u64, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "thumb"))
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                    e.path(),
                ))
            })
            .collect();
        files.sort_by_key(|f| f.0);
        files
    }

    /// Bytes the thumbnails take.
    pub fn total(&self) -> u64 {
        self.files().iter().map(|f| f.1).sum()
    }

    /// Removes the least recently used thumbnails until they take 90 % of the limit.
    pub fn prune(&self) {
        let Ok(_guard) = self.pruning.try_lock() else {
            return;
        };
        let files = self.files();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        let target = self.limit.load(Ordering::Relaxed) / 10 * 9;
        for (_, len, path) in files {
            if total <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
        self.used.store(total, Ordering::Relaxed);
    }

    /// The files are counted again at the next write (the cache was emptied
    /// from outside).
    pub fn recount(&self) {
        self.used.store(u64::MAX, Ordering::Relaxed);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(fill: u8, size: Size) -> Thumb {
        let (w, h) = size.pixels();
        Thumb {
            duration: Some(12.5),
            size: (w, h),
            rgb: Some(vec![fill; (w * h * 3) as usize]),
        }
    }

    #[test]
    fn brightness() {
        assert_eq!(mean_luma(&[]), 0.0);
        assert!(mean_luma(&[0, 0, 0, 10, 10, 10]) < DARK);
        assert!((mean_luma(&[255; 30]) - 255.0).abs() < 0.01);
        // Green weighs most.
        assert!(mean_luma(&[0, 200, 0]) > mean_luma(&[200, 0, 0]));
    }

    #[test]
    fn a_thumbnail_survives_the_disk_and_a_broken_one_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().join("thumbs"), 200 * 1024 * 1024);
        let t = thumb(90, Size::List);
        cache.write("abc", Size::List, &t).unwrap();
        let back = cache.read("abc", Size::List).unwrap();
        assert_eq!((back.duration, back.size), (t.duration, t.size));
        // A JPEG: the same picture within a step or two of brightness.
        let (a, b) = (back.rgb.unwrap(), t.rgb.clone().unwrap());
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 2));
        // The other size is another file.
        assert_eq!(cache.read("abc", Size::Card), None);
        // A failure is remembered as such, with the length when known.
        let failed = Thumb {
            duration: None,
            size: Size::List.pixels(),
            rgb: None,
        };
        cache.write("bad", Size::List, &failed).unwrap();
        assert_eq!(cache.read("bad", Size::List), Some(failed));
        // A damaged file reads as nothing and goes away.
        let damaged = dir.path().join("thumbs").join("cut-l.thumb");
        std::fs::write(&damaged, b"FCT1 short").unwrap();
        assert_eq!(cache.read("cut", Size::List), None);
        assert!(!damaged.exists());
    }

    #[test]
    fn the_least_recently_used_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let one = encode(&thumb(1, Size::List)).len() as u64;
        // Room for three and a half.
        let cache = DiskCache::new(dir.path().to_path_buf(), one * 7 / 2);
        for (k, key) in ["a", "b", "c"].iter().enumerate() {
            cache
                .write(key, Size::List, &thumb(k as u8, Size::List))
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        // "a" is used again, so "b" is now the oldest.
        assert!(cache.read("a", Size::List).is_some());
        std::thread::sleep(std::time::Duration::from_millis(30));
        cache.write("d", Size::List, &thumb(4, Size::List)).unwrap();
        assert!(cache.total() <= one * 7 / 2);
        assert!(
            cache.read("b", Size::List).is_none(),
            "the oldest use is removed"
        );
        assert!(cache.read("a", Size::List).is_some());
        assert!(cache.read("d", Size::List).is_some());
        // A lower limit holds from the next write.
        cache.set_limit(one * 3 / 2);
        std::thread::sleep(std::time::Duration::from_millis(30));
        cache.write("e", Size::List, &thumb(5, Size::List)).unwrap();
        assert!(cache.total() <= one * 3 / 2);
        assert!(cache.read("e", Size::List).is_some());
    }

    #[test]
    fn thumbnails_are_small_jpegs_at_most_160_high() {
        for size in [Size::List, Size::Card] {
            let (w, h) = size.pixels();
            assert!(h <= 160 && w % 2 == 0 && h % 2 == 0);
            assert!(((w as f32 / h as f32) - 16.0 / 9.0).abs() < 0.01, "16:9");
            // A picture with detail, as a frame would have.
            let rgb: Vec<u8> = (0..w * h * 3).map(|k| ((k * 7919) % 251) as u8).collect();
            let raw = (w * h * 3) as usize;
            let bytes = encode(&Thumb {
                duration: Some(3.0),
                size: (w, h),
                rgb: Some(rgb),
            });
            assert!(bytes.len() < raw, "{} bytes against {raw}", bytes.len());
            assert_eq!(decode(&bytes).unwrap().rgb.unwrap().len(), raw);
        }
        // A file of the old kind is not read: it is made again.
        let mut old = b"FCT1".to_vec();
        old.extend_from_slice(&[0; HEADER - 4]);
        assert_eq!(decode(&old), None);
    }
}
