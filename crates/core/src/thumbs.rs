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

/// At most this many thumbnails come from one ffmpeg: starting the program
/// is a good part of the time of one small picture.
pub const BATCH: usize = 4;

/// The arguments of [`grab_many`]: every time an input of its own (each
/// seeks on its own), every input a JPEG file `out/<k>.jpg`.
pub fn batch_args(
    info: &MediaInfo,
    times: &[f64],
    exact: bool,
    out: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    let (w, h) = size(info);
    let mut args: Vec<std::ffi::OsString> = ["-hide_banner", "-nostdin", "-v", "error", "-y"]
        .map(Into::into)
        .to_vec();
    for &t in times {
        if !exact {
            args.extend(["-skip_frame", "nokey", "-noaccurate_seek"].map(Into::into));
        }
        args.push("-ss".into());
        args.push(format!("{:.6}", t.clamp(0.0, info.duration)).into());
        args.push("-i".into());
        args.push(info.path.clone().into_os_string());
    }
    for k in 0..times.len() {
        args.push("-map".into());
        args.push(format!("{k}:{}", info.video.index).into());
        args.extend(["-frames:v", "1", "-an", "-sn", "-dn", "-vf"].map(Into::into));
        args.push(format!("scale={w}:{h}:flags=bilinear,setsar=1").into());
        args.extend(["-c:v", "mjpeg", "-q:v", "5", "-f", "image2", "-update", "1"].map(Into::into));
        args.push(out.join(format!("{k}.jpg")).into_os_string());
    }
    args
}

/// [`grab`] for several times with one ffmpeg (at most [`BATCH`] are
/// asked at once by the callers). A picture that did not come is `None`.
///
/// When one output of the batch gets no frame (a time past the last
/// keyframe), ffmpeg ends with an error, and whether the other pictures were
/// written by then depends on timing: after a failed run the missing ones
/// are asked for one by one.
pub fn grab_many(
    tools: &FfTools,
    info: &MediaInfo,
    times: &[f64],
    exact: bool,
    cancel: &CancelToken,
) -> Result<Vec<Option<Vec<u8>>>> {
    if times.len() <= 1 {
        return times
            .iter()
            .map(|&t| grab(tools, info, t, exact, cancel))
            .collect();
    }
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = std::env::temp_dir().join(format!("FrameCut-thumbs-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&out)?;
    let mut command = process::command(&tools.ffmpeg, Priority::Background);
    command.args(batch_args(info, times, exact, &out));
    let run = process::run(command, cancel);
    let mut pictures: Vec<Option<Vec<u8>>> = (0..times.len())
        .map(|k| {
            std::fs::read(out.join(format!("{k}.jpg")))
                .ok()
                .filter(|b| b.starts_with(&[0xFF, 0xD8]))
        })
        .collect();
    let _ = std::fs::remove_dir_all(&out);
    let output = run.context(crate::tr!("error.start_tool", tool = "ffmpeg"))?;
    if !output.status.success() {
        for (k, picture) in pictures.iter_mut().enumerate() {
            if picture.is_none() && !cancel.is_cancelled() {
                *picture = grab(tools, info, times[k], exact, cancel)?;
            }
        }
    }
    Ok(pictures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_ffmpeg_makes_a_batch() {
        let info = crate::decode::tests::info(&[]);
        let out = std::path::Path::new("T");
        let args: Vec<String> = batch_args(&info, &[1.0, 2.5, 4.0], false, out)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.iter().filter(|a| *a == "-i").count(), 3);
        assert_eq!(args.iter().filter(|a| *a == "-skip_frame").count(), 3);
        for k in 0..3 {
            assert!(
                args.iter()
                    .any(|a| *a == format!("{k}:{}", info.video.index))
            );
            let file = out.join(format!("{k}.jpg")).to_string_lossy().into_owned();
            assert!(args.contains(&file), "{file}");
        }
        let at = args.iter().position(|a| a == "-ss").unwrap();
        assert_eq!(args[at + 1], "1.000000");
        // Exact pictures decode up to their time: no keyframes-only.
        let exact = batch_args(&info, &[1.0, 2.0], true, out);
        assert!(!exact.iter().any(|a| a == "-skip_frame"));
        const { assert!(BATCH >= 2 && HEIGHT <= 160) };
    }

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
