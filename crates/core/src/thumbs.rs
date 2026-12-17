//! Timeline thumbnails, as small JPEG pictures.

use anyhow::{Context, Result};

use crate::probe::MediaInfo;
use crate::process::{self, CancelToken, Priority};
use crate::tools::FfTools;

pub const HEIGHT: u32 = 64;

/// Thumbnail size with the display aspect ratio; both sides even.
pub fn size(info: &MediaInfo) -> (u32, u32) {
    let (w, h) = info.video.display_size();
    let width = (HEIGHT as f64 * w as f64 / h as f64 / 2.0).round() as u32 * 2;
    (width.clamp(16, 4 * HEIGHT), HEIGHT)
}

/// Thumbnails sit on a grid of frame numbers; this is the file name in the cache.
pub fn cache_name(frame: u64, exact: bool) -> String {
    format!("thumbs/{frame}{}.jpg", if exact { "e" } else { "k" })
}

/// A JPEG of the frame at `t`. With `exact == false` it is the keyframe at or
/// before `t`, which needs no decoding of other frames.
pub fn grab(
    tools: &FfTools,
    info: &MediaInfo,
    t: f64,
    exact: bool,
    cancel: &CancelToken,
) -> Result<Option<Vec<u8>>> {
    let (w, h) = size(info);
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command.args(["-hide_banner", "-nostdin", "-v", "error"]);
    if !exact {
        command.args(["-skip_frame", "nokey", "-noaccurate_seek"]);
    }
    command
        .arg("-ss")
        .arg(format!("{:.6}", t.clamp(0.0, info.duration)))
        .arg("-i")
        .arg(&info.path)
        .arg("-map")
        .arg(format!("0:{}", info.video.index))
        .args(["-frames:v", "1", "-an", "-sn", "-dn", "-vf"])
        .arg(format!("scale={w}:{h}:flags=bilinear,setsar=1"))
        .args(["-c:v", "mjpeg", "-q:v", "5", "-f", "image2pipe", "pipe:1"]);
    let output =
        process::run(command, cancel).context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
    // A JPEG starts with FF D8.
    Ok(output
        .stdout
        .starts_with(&[0xFF, 0xD8])
        .then_some(output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_sizes() {
        assert_eq!(cache_name(120, true), "thumbs/120e.jpg");
        assert_eq!(cache_name(0, false), "thumbs/0k.jpg");
        let mut info = crate::decode::tests::info(&[]);
        assert_eq!(size(&info), (114, 64));
        info.video.rotation = 270;
        assert_eq!(size(&info), (36, 64));
    }
}
