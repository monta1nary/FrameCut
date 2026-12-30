//! The ffmpeg command of an export: the container, where the copy starts, and the
//! arguments of each mode.

use super::*;

pub(crate) const MP4_VIDEO: &[&str] = &["h264", "hevc", "av1", "mpeg4", "vp9"];

pub(crate) const MP4_AUDIO: &[&str] = &["aac", "mp3", "opus", "ac3", "eac3", "flac", "alac"];

/// ffmpeg says how far it is on its stdout, 5 times a second instead of its
/// usual 2, so that a progress bar has something to follow. `-stats_period`
/// is there since ffmpeg 4.4.
pub(crate) const PROGRESS_ARGS: [&str; 5] =
    ["-progress", "pipe:1", "-stats_period", "0.2", "-nostats"];

/// WebM and GIF as chosen; for MP4, MP4 when every stream fits into it,
/// otherwise MKV.
pub fn container_for(info: &MediaInfo, settings: &Settings) -> Container {
    match settings.format {
        OutputFormat::WebM => return Container::WebM,
        OutputFormat::Gif => return Container::Gif,
        OutputFormat::Mp4 => {}
    }
    if settings.mode != ExportMode::Fast {
        return Container::Mp4;
    }
    let audio_fits = plan_audio(info, settings)
        .outputs
        .iter()
        .all(|out| match out {
            AudioOut::Copy(index) => info
                .audio
                .iter()
                .find(|a| a.index == *index)
                .is_some_and(|a| MP4_AUDIO.contains(&a.codec.as_str())),
            AudioOut::Encode { .. } => true,
        });
    if audio_fits && MP4_VIDEO.contains(&info.video.codec.as_str()) {
        Container::Mp4
    } else {
        Container::Mkv
    }
}

pub(super) fn secs(t: f64) -> String {
    format!("{:.6}", t.max(0.0))
}

/// The full argument list. `start` is where the output really begins: for the fast
/// mode it must already be a keyframe.
pub fn build_args(
    info: &MediaInfo,
    start: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
) -> Vec<OsString> {
    let margin = largest_margin(info, start, None);
    build_args_with(info, start, margin, end, settings, container, output)
}

/// The most the fast mode may need: 16 frames of reordering delay, the most
/// H.264 and HEVC allow, but less than half the distance to the previous
/// keyframe, which must still be dropped.
pub fn largest_margin(info: &MediaInfo, start: f64, previous_keyframe: Option<f64>) -> f64 {
    let mut margin = 16.0 * info.video.frame_duration() + 0.001;
    if let Some(p) = previous_keyframe.filter(|&p| p < start) {
        margin = margin.min((start - p) / 2.0);
    }
    margin
}

/// How much earlier than the keyframe at `start` the fast mode's output seek
/// must be. Copying begins at the first keyframe whose *decoding* time is not
/// before the seek point, and that time is earlier than the keyframe's
/// presentation time by the reordering delay. ffprobe does not report that
/// delay reliably (an HEVC file with has_b_frames=2 needed 5 frames), so short
/// dry runs of the copy find the smallest margin that keeps the keyframe: the
/// smaller it is, the less copied audio leads the picture.
pub fn copy_margin(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    previous_keyframe: Option<f64>,
    cancel: &CancelToken,
) -> f64 {
    let largest = largest_margin(info, start, previous_keyframe);
    if start <= 0.0 {
        return largest;
    }
    let frame = info.video.frame_duration();
    let delay = info.video.reorder_delay as f64;
    let mut candidates: Vec<f64> = [delay + 1.0, delay + 3.0, 8.0, 12.0]
        .iter()
        .map(|frames| frames * frame + 0.001)
        .filter(|&m| m < largest)
        .collect();
    candidates.sort_by(f64::total_cmp);
    candidates.dedup();
    for margin in candidates {
        match keeps_keyframe(tools, info, start, margin, cancel) {
            Some(true) => return margin,
            Some(false) => {}
            None => break,
        }
    }
    largest
}

/// Copies a few frames with this margin and looks for the keyframe at `start`.
/// None when the dry run itself failed.
pub(super) fn keeps_keyframe(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    margin: f64,
    cancel: &CancelToken,
) -> Option<bool> {
    let (coarse, fine) = fast_seeks(start, margin);
    let frame = info.video.frame_duration();
    let mut command = process::command(&tools.ffmpeg, Priority::Normal);
    command.args(["-hide_banner", "-nostdin", "-v", "error"]);
    if coarse > 0.0 {
        command.args(["-ss", &secs(coarse)]);
    }
    command.arg("-i").arg(&info.path);
    if fine > 0.0 {
        command.args(["-ss", &secs(fine)]);
    }
    command
        .args(["-t", &secs(margin + 3.0 * frame)])
        .args(["-map", &format!("0:{}", info.video.index)])
        .args(["-c", "copy", "-f", "framecrc", "-"]);
    let output = process::run(command, cancel).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let times = framecrc_times(&text)?;
    // In the output the keyframe is at `margin` (the output seek point is zero).
    Some(times.iter().any(|&t| (t - margin).abs() < frame / 2.0))
}

/// Presentation times of the packets in ffmpeg's framecrc output.
pub(super) fn framecrc_times(text: &str) -> Option<Vec<f64>> {
    let mut timebase = None;
    let mut times = Vec::new();
    for line in text.lines() {
        if let Some(tb) = line.strip_prefix("#tb 0:") {
            let (num, den) = tb.trim().split_once('/')?;
            timebase = Some(num.trim().parse::<f64>().ok()? / den.trim().parse::<f64>().ok()?);
        } else if !line.starts_with('#') && !line.trim().is_empty() {
            let pts: f64 = line.split(',').nth(2)?.trim().parse().ok()?;
            times.push(pts * timebase?);
        }
    }
    Some(times)
}

/// Where the fast mode seeks: coarsely on the input, then on the output.
pub(super) fn fast_seeks(start: f64, margin: f64) -> (f64, f64) {
    let coarse = (start - margin - 1.0).max(0.0);
    (coarse, (start - coarse - margin).max(0.0))
}

/// [`build_args`] with the fast mode's copy margin (see [`copy_margin`]).
pub fn build_args_with(
    info: &MediaInfo,
    start: f64,
    margin: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
) -> Vec<OsString> {
    build(info, start, margin, end, settings, container, output, None)
}

/// One pass of a "fit to size" export.
#[derive(Debug, Clone, Copy)]
pub struct FitPass {
    pub plan: Plan,
    /// The plan's bitrate, or less when a first try came out too big.
    pub video_kbps: u32,
    /// The processor's two passes: 1 analyses and writes the statistics, 2
    /// writes the file. 0: a single pass (a video card).
    pub pass: u8,
}

/// Name of the two-pass statistics, relative to the export's own temporary folder:
/// ffmpeg runs there, so no path with a drive letter ends up inside `-x265-params`.
pub const PASS_LOG: &str = "framecut-pass";

/// Where the first pass writes its unneeded picture.
pub const NULL_OUTPUT: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

pub(super) fn fit_video_args(settings: &Settings, fit: &FitPass) -> Vec<String> {
    let (codec, encoder, plan) = (settings.codec, settings.encoder, &fit.plan);
    let mut filters = format!(
        "scale={}:{}:flags=lanczos,setsar=1",
        plan.width, plan.height
    );
    if plan.fps_reduced {
        filters += &format!(",fps={}", sizefit::REDUCED_FPS);
    }
    // A video card, or AV1 on the processor (no two passes there): one pass.
    if encoder != Encoder::Cpu || codec == VideoCodec::Av1 || fit.pass == 0 {
        let mut args = vec!["-vf".to_string(), filters];
        let tuning = Tuning {
            fit: true,
            ..settings.tuning
        };
        args.extend(encoders::video_args(
            encoder,
            codec,
            fit.video_kbps,
            false,
            tuning,
        ));
        return args;
    }
    let bitrate = format!("{}k", fit.video_kbps);
    let pass = fit.pass.to_string();
    let args: Vec<String> = match codec {
        VideoCodec::H264 => [
            "-vf",
            &filters,
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-b:v",
            &bitrate,
            "-pass",
            &pass,
            "-passlogfile",
            PASS_LOG,
            "-pix_fmt",
            "yuv420p",
        ]
        .map(String::from)
        .into(),
        VideoCodec::H265 | VideoCodec::Av1 => {
            let params = format!("pass={pass}:stats={PASS_LOG}.log:log-level=error");
            [
                "-vf",
                &filters,
                "-c:v",
                "libx265",
                "-preset",
                "medium",
                "-b:v",
                &bitrate,
                "-x265-params",
                &params,
                "-pix_fmt",
                "yuv420p",
                "-tag:v",
                "hvc1",
            ]
            .map(String::from)
            .into()
        }
    };
    args
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    info: &MediaInfo,
    start: f64,
    margin: f64,
    end: f64,
    settings: &Settings,
    container: Container,
    output: &Path,
    fit: Option<&FitPass>,
) -> Vec<OsString> {
    if settings.format == OutputFormat::WebM {
        let video = match fit {
            Some(fit) => formats::WebmVideo::Fit(fit),
            None => formats::WebmVideo::Single,
        };
        return formats::webm_args(info, start, end, settings, video, output);
    }
    let precise = settings.mode != ExportMode::Fast;
    // The first pass looks at the picture only.
    let first_pass = fit.is_some_and(|f| f.pass == 1);
    let audio = if first_pass {
        AudioPlan {
            graph: Vec::new(),
            outputs: Vec::new(),
        }
    } else {
        plan_audio(info, settings)
    };
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));

    push(&[
        "-hide_banner",
        "-nostdin",
        "-n",
        "-loglevel",
        "level+warning",
    ]);
    push(&PROGRESS_ARGS);
    // Precise: seek straight to the start; ffmpeg decodes and drops what is
    // before it. Fast: `start` is a keyframe. Seeking the input right to it is
    // unreliable: for formats like Matroska with B-frames ffmpeg backs off 3/23 s
    // and lands on the previous keyframe. So the input is seeked coarsely a
    // second earlier and the output starts copying from the first keyframe at
    // `start - margin`; see [`copy_margin`]. Copied audio begins by the margin
    // earlier, still in sync; encoded audio is cut exactly.
    let (input_seek, output_seek) = if precise {
        (start, None)
    } else {
        let (coarse, fine) = fast_seeks(start, margin);
        (coarse, Some(fine))
    };
    if input_seek > 0.0 {
        push(&["-ss", &secs(input_seek)]);
    }
    push(&["-i"]);
    a.push(info.path.clone().into_os_string());
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    let output_seek = output_seek.unwrap_or(0.0);
    if output_seek > 0.0 {
        push(&["-ss", &secs(output_seek)]);
    }
    // Times below count from the input seek point.
    let (from, to) = (start - input_seek, end - input_seek);
    push(&["-t", &secs(to - output_seek)]);
    let mut graph = audio.graph.clone();
    for out in &audio.outputs {
        if let AudioOut::Encode { label, .. } = out {
            // Encoded audio starts exactly with the picture, and fades in and out
            // over 5 ms: a waveform cut mid-swing clicks, and AAC overshoots on it.
            graph.push(format!(
                "[{label}]atrim=start={from:.6},afade=t=in:st={from:.6}:d=0.005,\
                 afade=t=out:st={:.6}:d=0.005[{label}_cut]",
                (to - 0.005).max(from)
            ));
        }
    }
    if !graph.is_empty() {
        push(&["-filter_complex", &graph.join(";")]);
    }
    push(&["-map", &format!("0:{}", info.video.index)]);
    for out in &audio.outputs {
        match out {
            AudioOut::Copy(index) => push(&["-map", &format!("0:{index}")]),
            AudioOut::Encode { label, .. } => push(&["-map", &format!("[{label}_cut]")]),
        }
    }

    if let Some(fit) = fit {
        a.extend(
            fit_video_args(settings, fit)
                .into_iter()
                .map(OsString::from),
        );
    } else if precise {
        let out = precise_out(info, settings);
        if let Some(filters) = precise_filters(&out) {
            a.extend(["-vf".into(), filters.into()]);
        }
        let args = encoders::video_args(
            settings.encoder,
            settings.codec,
            out.video_kbps,
            info.video.is_high_bit_depth(),
            Tuning {
                fit: false,
                ..settings.tuning
            },
        );
        a.extend(args.into_iter().map(OsString::from));
    } else {
        let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
        push(&["-c:v", "copy"]);
        if info.video.codec == "hevc" && container == Container::Mp4 {
            push(&["-tag:v", "hvc1"]);
        }
    }

    let audio_kbps = match fit {
        Some(f) => f.plan.audio_kbps_per_track,
        None if precise => precise_out(info, settings).audio_kbps,
        None => AUDIO_KBPS,
    };
    let audio_bitrate = format!("{audio_kbps}k");
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    if audio.outputs.is_empty() {
        push(&["-an"]);
    }
    for (k, out) in audio.outputs.iter().enumerate() {
        match out {
            AudioOut::Copy(_) => push(&[&format!("-c:a:{k}"), "copy"]),
            AudioOut::Encode { title, .. } => {
                push(&[
                    &format!("-c:a:{k}"),
                    "aac",
                    &format!("-b:a:{k}"),
                    &audio_bitrate,
                ]);
                push(&[&format!("-metadata:s:a:{k}"), &format!("title={title}")]);
                push(&[
                    &format!("-metadata:s:a:{k}"),
                    &format!("handler_name={title}"),
                ]);
            }
        }
        let disposition = if k == 0 { "default" } else { "0" };
        push(&[&format!("-disposition:a:{k}"), disposition]);
    }
    push(&["-map_metadata", "0", "-map_chapters", "-1"]);
    if !precise {
        push(&["-avoid_negative_ts", "make_zero"]);
    }
    if first_pass {
        push(&["-f", "null"]);
    } else {
        if container == Container::Mp4 {
            push(&["-movflags", "+faststart"]);
        }
        push(&["-f", container.format()]);
    }
    a.push(output.as_os_str().to_owned());
    a
}
