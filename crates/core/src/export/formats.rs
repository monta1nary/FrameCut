//! WebM (VP9 and Opus) and GIF. Both are encoded by the processor: the
//! video cards ffmpeg drives here make H.264 and H.265 only.
//!
//! A GIF takes two runs of ffmpeg: the first finds the 256 colours that suit
//! the fragment best (`palettegen`), the second draws every frame in them
//! (`paletteuse`, ordered dithering). It has no sound and loops for ever.
//! "Fit to size" steps the width and the frame rate down until the expected
//! size fits, and learns the real bytes per pixel from each try.
//!
//! A WebM is VP9 at constant quality (CRF 32) with Opus sound; the precise
//! mode encodes at its bitrate, set or the source's; "fit to size" is
//! two-pass VP9 at the bitrate the size plan gives, like the processor's
//! H.264 (see `run_fit`).

use super::*;

/// Past this many seconds a GIF is warned about: it grows heavy fast.
pub const GIF_LONG_SECS: f64 = 15.0;

/// Bytes of a GIF per pixel per frame, before anything is known of the
/// picture: game footage, ordered dithering, only changed areas stored. A
/// fit-to-size export learns the real figure from its first try.
pub const GIF_BYTES_PER_PIXEL: f64 = 0.35;

/// VP9 at CRF 32: bits per pixel per frame of game footage, about.
const WEBM_BITS_PER_PIXEL: f64 = 0.045;
/// Opus, kbit/s per track, when no size plan says otherwise.
pub const OPUS_KBPS: u32 = 128;
/// VP9's quality in the ordinary mode: lower is better and bigger.
pub const WEBM_CRF: u32 = 32;

/// Tries a fit-to-size GIF gets before the user decides on the result.
pub const GIF_MAX_TRIES: u8 = 5;
/// Widths and frame rates a GIF steps down through to fit a size.
const GIF_FIT_WIDTHS: [u32; 7] = [640, 480, 400, 320, 240, 200, 160];
const GIF_FIT_FPS: [u32; 6] = [30, 20, 15, 12, 10, 8];
/// A GIF aims this far under the limit.
const GIF_FIT_SHARE: f64 = 0.95;

/// The palette's file, in the export's own work folder.
const PALETTE: &str = "palette.png";

/// What a GIF is made at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GifPlan {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl GifPlan {
    fn frames(&self, duration: f64) -> f64 {
        (self.fps * duration).ceil().max(1.0)
    }

    fn bytes(&self, duration: f64, per_pixel: f64) -> u64 {
        (f64::from(self.width) * f64::from(self.height) * self.frames(duration) * per_pixel) as u64
    }
}

/// The GIF of `gif` for this source: never wider or faster than the source.
pub fn gif_plan(info: &MediaInfo, gif: GifOptions) -> GifPlan {
    plan_at(info, gif.width, f64::from(gif.fps))
}

fn plan_at(info: &MediaInfo, width: u32, fps: f64) -> GifPlan {
    let (sw, sh) = info.video.display_size();
    let (sw, sh) = (sw.max(1), sh.max(1));
    let width = if width == 0 || width >= sw { sw } else { width };
    let height = ((f64::from(width) * f64::from(sh) / f64::from(sw)).round() as u32).max(1);
    let source_fps = info.video.fps();
    let fps = if source_fps > 0.0 {
        fps.min(source_fps)
    } else {
        fps
    }
    .max(1.0);
    GifPlan { width, height, fps }
}

/// About how many bytes the GIF of `start..end` takes.
pub fn estimate_gif(info: &MediaInfo, gif: GifOptions, start: f64, end: f64) -> u64 {
    gif_plan(info, gif).bytes((end - start).max(0.0), GIF_BYTES_PER_PIXEL)
}

/// About how many bytes a WebM of `start..end` takes; `None` for "fit to
/// size", whose size is its limit.
pub fn estimate_webm(info: &MediaInfo, settings: &Settings, start: f64, end: f64) -> Option<u64> {
    let duration = (end - start).max(0.0);
    // What the encoder is given: see [`webm_args`].
    let (video_kbps, audio_kbps) = match settings.mode {
        ExportMode::FitSize => return None,
        ExportMode::Precise => {
            let out = precise_out(info, settings);
            (f64::from(out.video_kbps), out.audio_kbps)
        }
        ExportMode::Fast => {
            let (w, h) = info.video.display_size();
            let pixels = f64::from(w) * f64::from(h) * info.video.fps();
            (pixels * WEBM_BITS_PER_PIXEL / 1000.0, OPUS_KBPS)
        }
    };
    let tracks = webm_audio(info, settings).outputs.len() as f64;
    let kbps = video_kbps + f64::from(audio_kbps) * tracks;
    Some((kbps * 1000.0 / 8.0 * duration) as u64)
}

/// The GIF a fit-to-size export makes: the largest, from `from` stepping
/// down in width and frame rate in turn, expected to fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GifFit {
    pub plan: GifPlan,
    pub expected: u64,
}

/// See [`GifFit`]; `per_pixel` is the bytes per pixel per frame expected.
/// `None`: not even the smallest fits.
pub fn gif_fit(
    info: &MediaInfo,
    from: GifPlan,
    duration: f64,
    limit_bytes: u64,
    per_pixel: f64,
) -> Option<GifFit> {
    let widths: Vec<u32> = std::iter::once(from.width)
        .chain(GIF_FIT_WIDTHS.into_iter().filter(|&w| w < from.width))
        .collect();
    let rates: Vec<f64> = std::iter::once(from.fps)
        .chain(
            GIF_FIT_FPS
                .into_iter()
                .map(f64::from)
                .filter(|&f| f < from.fps - 0.01),
        )
        .collect();
    let goal = limit_bytes as f64 * GIF_FIT_SHARE;
    let (mut w, mut f, mut width_next) = (0, 0, true);
    loop {
        let plan = plan_at(info, widths[w], rates[f]);
        let expected = plan.bytes(duration, per_pixel);
        if expected as f64 <= goal {
            return Some(GifFit { plan, expected });
        }
        // The width, then the frame rate, in turn; when one runs out, the other.
        let (more_w, more_f) = (w + 1 < widths.len(), f + 1 < rates.len());
        match (more_w, more_f) {
            (false, false) => return None,
            (true, true) if width_next => w += 1,
            (true, true) => f += 1,
            (true, false) => w += 1,
            (false, true) => f += 1,
        }
        width_next = !width_next;
    }
}

/// Why a GIF of `start..end` cannot fit `limit_mb`, if it cannot even at the
/// smallest width and frame rate.
pub fn gif_refusal(
    info: &MediaInfo,
    gif: GifOptions,
    start: f64,
    end: f64,
    limit_mb: f64,
) -> Option<Refusal> {
    let duration = end - start;
    if duration <= 0.0 || limit_mb <= 0.0 {
        return Some(Refusal::Empty);
    }
    let limit_bytes = (limit_mb * sizefit::MB) as u64;
    if gif_fit(
        info,
        gif_plan(info, gif),
        duration,
        limit_bytes,
        GIF_BYTES_PER_PIXEL,
    )
    .is_some()
    {
        return None;
    }
    let width = GIF_FIT_WIDTHS[GIF_FIT_WIDTHS.len() - 1];
    let fps = f64::from(GIF_FIT_FPS[GIF_FIT_FPS.len() - 1]);
    let least = plan_at(info, width, fps);
    // Whole frames: a GIF is never a fraction of one longer.
    let per_frame = f64::from(least.width) * f64::from(least.height) * GIF_BYTES_PER_PIXEL;
    let max_duration = (limit_bytes as f64 * GIF_FIT_SHARE / per_frame).floor() / least.fps;
    Some(Refusal::TooLong {
        shorten_by: duration / max_duration,
        max_duration,
    })
}

fn prefix(a: &mut Vec<OsString>, overwrite: bool) {
    let flag = if overwrite { "-y" } else { "-n" };
    a.extend(
        [
            "-hide_banner",
            "-nostdin",
            flag,
            "-loglevel",
            "level+warning",
        ]
        .map(OsString::from),
    );
    a.extend(super::PROGRESS_ARGS.map(OsString::from));
}

fn input(a: &mut Vec<OsString>, info: &MediaInfo, start: f64) {
    if start > 0.0 {
        a.extend(["-ss".into(), secs(start).into()]);
    }
    a.push("-i".into());
    a.push(info.path.clone().into_os_string());
}

fn gif_filters(info: &MediaInfo, plan: &GifPlan) -> String {
    format!(
        "[0:{}]fps={},scale={}:-1:flags=lanczos",
        info.video.index,
        trim_number(plan.fps),
        plan.width
    )
}

/// The first run: the fragment's best 256 colours into `palette`.
pub fn gif_palette_args(
    info: &MediaInfo,
    start: f64,
    end: f64,
    plan: &GifPlan,
    palette: &Path,
) -> Vec<OsString> {
    let mut a = Vec::new();
    prefix(&mut a, true);
    input(&mut a, info, start);
    a.extend(["-t".into(), secs(end - start).into()]);
    let graph = format!("{},palettegen=stats_mode=diff[p]", gif_filters(info, plan));
    a.extend(
        [
            "-filter_complex",
            &graph,
            "-map",
            "[p]",
            "-an",
            "-frames:v",
            "1",
            "-update",
            "1",
            "-f",
            "image2",
        ]
        .map(OsString::from),
    );
    a.push(palette.as_os_str().to_owned());
    a
}

/// The second run: every frame in the palette's colours, looping for ever,
/// no sound.
pub fn gif_args(
    info: &MediaInfo,
    start: f64,
    end: f64,
    plan: &GifPlan,
    palette: &Path,
    output: &Path,
) -> Vec<OsString> {
    let mut a = Vec::new();
    prefix(&mut a, false);
    input(&mut a, info, start);
    a.push("-i".into());
    a.push(palette.as_os_str().to_owned());
    a.extend(["-t".into(), secs(end - start).into()]);
    let graph = format!(
        "{}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle[g]",
        gif_filters(info, plan)
    );
    a.extend(
        [
            "-filter_complex",
            &graph,
            "-map",
            "[g]",
            "-an",
            "-loop",
            "0",
            "-map_metadata",
            "-1",
            "-f",
            "gif",
        ]
        .map(OsString::from),
    );
    a.push(output.as_os_str().to_owned());
    a
}

/// The sound of a WebM: every chosen track encoded (Opus takes nothing as
/// it is), mixed or separate as asked.
fn webm_audio(info: &MediaInfo, settings: &Settings) -> AudioPlan {
    // The precise mode's «Звук» switched off: none.
    if settings.mode == ExportMode::Precise && !settings.precise.audio {
        return AudioPlan {
            graph: Vec::new(),
            outputs: Vec::new(),
        };
    }
    // "Fit to size" is the mode that encodes every track and keeps each.
    let encoded = Settings {
        mode: ExportMode::FitSize,
        ..settings.clone()
    };
    plan_audio(info, &encoded)
}

/// How a WebM's picture is encoded.
pub enum WebmVideo<'a> {
    /// One run: constant quality ([`WEBM_CRF`]), in the precise mode its bitrate.
    Single,
    /// One pass of "fit to size" (1: statistics only, 2: the file).
    Fit(&'a FitPass),
}

pub fn webm_args(
    info: &MediaInfo,
    start: f64,
    end: f64,
    settings: &Settings,
    video: WebmVideo<'_>,
    output: &Path,
) -> Vec<OsString> {
    let first_pass = matches!(video, WebmVideo::Fit(f) if f.pass == 1);
    let audio = if first_pass {
        AudioPlan {
            graph: Vec::new(),
            outputs: Vec::new(),
        }
    } else {
        webm_audio(info, settings)
    };
    let duration = end - start;
    let mut a = Vec::new();
    prefix(&mut a, false);
    input(&mut a, info, start);
    a.extend(["-t".into(), secs(duration).into()]);
    let mut graph = audio.graph.clone();
    for out in &audio.outputs {
        if let AudioOut::Encode { label, .. } = out {
            graph.push(format!(
                "[{label}]afade=t=in:st=0:d=0.005,afade=t=out:st={:.6}:d=0.005[{label}_cut]",
                (duration - 0.005).max(0.0)
            ));
        }
    }
    let filters = match &video {
        WebmVideo::Fit(fit) => {
            let mut f = format!(
                "scale={}:{}:flags=lanczos,setsar=1",
                fit.plan.width, fit.plan.height
            );
            if fit.plan.fps_reduced {
                f += &format!(",fps={}", sizefit::REDUCED_FPS);
            }
            Some(f)
        }
        WebmVideo::Single if settings.mode == ExportMode::Precise => {
            precise_filters(&precise_out(info, settings))
        }
        WebmVideo::Single => None,
    };
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    if !graph.is_empty() {
        push(&["-filter_complex", &graph.join(";")]);
    }
    push(&["-map", &format!("0:{}", info.video.index)]);
    for out in &audio.outputs {
        if let AudioOut::Encode { label, .. } = out {
            push(&["-map", &format!("[{label}_cut]")]);
        }
    }
    if let Some(filters) = &filters {
        push(&["-vf", filters]);
    }
    push(&[
        "-c:v",
        "libvpx-vp9",
        "-row-mt",
        "1",
        "-deadline",
        "good",
        "-cpu-used",
        "2",
        "-pix_fmt",
        "yuv420p",
    ]);
    match video {
        WebmVideo::Fit(fit) => {
            let pass = fit.pass.to_string();
            push(&[
                "-b:v",
                &format!("{}k", fit.video_kbps),
                "-pass",
                &pass,
                "-passlogfile",
                PASS_LOG,
            ]);
        }
        // The bitrate the panel's field shows, typed there or the source's.
        WebmVideo::Single if settings.mode == ExportMode::Precise => {
            let kbps = precise_out(info, settings).video_kbps;
            push(&["-b:v", &format!("{kbps}k")]);
        }
        WebmVideo::Single => push(&["-crf", &WEBM_CRF.to_string(), "-b:v", "0"]),
    }
    let audio_kbps = match video {
        WebmVideo::Fit(fit) => fit.plan.audio_kbps_per_track,
        // The precise settings' sound bitrate, as for MP4.
        WebmVideo::Single if settings.mode == ExportMode::Precise => {
            precise_out(info, settings).audio_kbps
        }
        WebmVideo::Single => OPUS_KBPS,
    };
    if audio.outputs.is_empty() {
        push(&["-an"]);
    }
    for (k, out) in audio.outputs.iter().enumerate() {
        if let AudioOut::Encode { title, .. } = out {
            push(&[
                &format!("-c:a:{k}"),
                "libopus",
                &format!("-b:a:{k}"),
                &format!("{audio_kbps}k"),
            ]);
            push(&[&format!("-metadata:s:a:{k}"), &format!("title={title}")]);
        }
        push(&[
            &format!("-disposition:a:{k}"),
            if k == 0 { "default" } else { "0" },
        ]);
    }
    push(&["-map_metadata", "0", "-map_chapters", "-1"]);
    if first_pass {
        push(&["-f", "null"]);
    } else {
        push(&["-f", Container::WebM.format()]);
    }
    a.push(output.as_os_str().to_owned());
    a
}

/// Where the two runs of a GIF sit on the bar: the palette a fifth, the
/// frames the rest. A fit-to-size GIF keeps the last quarter for its later
/// tries, so the bar never goes back.
fn gif_spans(attempt: u8, fit: bool, started: Instant) -> (Span, Span) {
    let (offset, share) = match (fit, attempt) {
        (false, _) => (0.0, 1.0),
        (true, 0) => (0.0, 0.75),
        (true, n) => {
            let slice = 0.25 / f64::from(GIF_MAX_TRIES - 1);
            (0.75 + slice * f64::from(n - 1), slice)
        }
    };
    let write = if attempt == 0 {
        Pass::Second
    } else {
        Pass::Retry(attempt)
    };
    (
        Span {
            offset,
            share: share * 0.2,
            pass: Pass::First,
            started,
        },
        Span {
            offset: offset + share * 0.2,
            share: share * 0.8,
            pass: write,
            started,
        },
    )
}

/// A GIF: the palette, then the frames; under "fit to size" again smaller
/// while it comes out too big.
pub(super) fn run_gif(
    tools: &FfTools,
    job: &Job,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
    log_path: &Path,
    dest: Dest,
) -> Result<Done, Failure> {
    let fail = Failure::new;
    let log = || Some(log_path.to_path_buf());
    let started = Instant::now();
    let (start, end) = (
        job.start,
        job.end.min(job.info.duration).max(job.start + 0.001),
    );
    let duration = end - start;
    let fit = job.settings.mode == ExportMode::FitSize;
    let limit_bytes = (job.settings.size_limit_mb * sizefit::MB) as u64;
    let work = WorkDir::create(&job.work_dir)
        .map_err(|e| fail(crate::tr!("export.no_work_dir", error = e), None))?;
    let palette = work.0.join(PALETTE);
    let mut plan = gif_plan(&job.info, job.settings.gif);
    let mut per_pixel = GIF_BYTES_PER_PIXEL;
    let mut last: Option<(PathBuf, u64)> = None;
    for attempt in 0..if fit { GIF_MAX_TRIES } else { 1 } {
        if fit {
            match gif_fit(&job.info, plan, duration, limit_bytes, per_pixel) {
                Some(chosen) => plan = chosen.plan,
                None if last.is_none() => {
                    let why = gif_refusal(
                        &job.info,
                        job.settings.gif,
                        start,
                        end,
                        job.settings.size_limit_mb,
                    )
                    .unwrap_or(Refusal::TooLong {
                        shorten_by: 1.0,
                        max_duration: duration,
                    });
                    return Err(fail(explain_refusal(why, job.settings.size_limit_mb), None));
                }
                // Even the smallest is expected too big now: the last try stands.
                None => break,
            }
        }
        if let Some((tmp, _)) = last.take()
            && !process::remove_file_patiently(&tmp)
        {
            return Err(
                fail(crate::i18n::t("export.retry_delete_failed").into(), log()).discarding(&tmp),
            );
        }
        crate::applog::info(format_args!(
            "gif: {}x{} {} fps, try {}",
            plan.width,
            plan.height,
            trim_number(plan.fps),
            attempt + 1
        ));
        let (first, second) = gif_spans(attempt, fit, started);
        let args = gif_palette_args(&job.info, start, end, &plan, &palette);
        let made = run_ffmpeg(
            tools,
            &args,
            duration,
            log_path,
            None,
            first,
            cancel,
            on_progress,
        );
        if cancel.is_cancelled() {
            return Err(Failure::cancelled());
        }
        match made {
            Ok(a) if a.ok && palette.exists() => {}
            Ok(a) => return Err(fail(explain(&a.log_text), log())),
            Err(e) => return Err(fail(crate::tr!("export.ffmpeg_start", error = e), log())),
        }
        let final_path =
            output_path_base(&dest.main, &job.base_name(), Container::Gif, Path::exists);
        let tmp = temp_path(&final_path);
        let args = gif_args(&job.info, start, end, &plan, &palette, &tmp);
        let made = run_ffmpeg(
            tools,
            &args,
            duration,
            log_path,
            None,
            second,
            cancel,
            on_progress,
        );
        if cancel.is_cancelled() {
            return Err(Failure::cancelled().discarding(&tmp));
        }
        let size = std::fs::metadata(&tmp).map_or(0, |m| m.len());
        match made {
            Ok(a) if a.ok && size > 0 => {}
            Ok(a) if !a.ok => return Err(fail(explain(&a.log_text), log()).discarding(&tmp)),
            Ok(_) => {
                return Err(fail(crate::i18n::t("export.no_output").into(), log()).discarding(&tmp));
            }
            Err(e) => {
                return Err(
                    fail(crate::tr!("export.ffmpeg_start", error = e), log()).discarding(&tmp)
                );
            }
        }
        if !fit || size <= limit_bytes {
            let made = deliver(
                &tmp,
                job,
                &dest.main,
                &dest.others,
                dest.failed.clone(),
                Container::Gif,
                cancel,
                on_progress,
            )
            .map_err(|m| undelivered(m, log(), cancel, &tmp))?;
            return Ok(Done {
                path: made.path,
                start,
                encoder: Some(Encoder::Cpu),
                fell_back: false,
                failed_encoder: None,
                log: log_path.to_path_buf(),
                fit: None,
                copies: made.copies,
                length_ok: true,
                warning: made.warning,
            });
        }
        // Too big: what this picture really costs, a little to spare.
        per_pixel = size as f64
            / (f64::from(plan.width) * f64::from(plan.height) * plan.frames(duration))
            * 1.03;
        crate::applog::info(format_args!(
            "gif: {size} bytes over {limit_bytes}, {per_pixel:.3} bytes a pixel"
        ));
        last = Some((tmp, size));
    }
    let Some((tmp, size)) = last else {
        return Err(fail(crate::i18n::t("export.no_output").into(), log()));
    };
    let mut failure = fail(
        crate::tr!(
            "export.still_too_big",
            size = format_mb((size as f64 / sizefit::MB * 10.0).ceil() / 10.0),
            limit = format_mb(job.settings.size_limit_mb),
            times = GIF_MAX_TRIES - 1,
        ),
        log(),
    );
    failure.oversized = Some(Box::new(Oversized {
        tmp,
        size,
        limit_bytes,
        dir: dest.main.clone(),
        base: job.base_name(),
        copy_to: dest.others.clone(),
        failed: dest.failed.clone(),
        order: order(job),
        container: Container::Gif,
        replace: job.replace.clone(),
    }));
    Err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::info;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn has(args: &[String], pair: [&str; 2]) -> bool {
        args.windows(2).any(|w| w == pair)
    }

    fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
        &args[args.iter().position(|a| a == flag).unwrap() + 1]
    }

    fn settings(format: OutputFormat, mode: ExportMode, tracks: &[(bool, f32)]) -> Settings {
        Settings {
            format,
            gif: GifOptions::default(),
            mode,
            codec: VideoCodec::H264,
            precise: PreciseSettings::default(),
            encoder: Encoder::Cpu,
            tuning: Tuning::default(),
            fallback: true,
            audio_mode: AudioMode::Mix,
            tracks: tracks
                .iter()
                .map(|&(enabled, volume)| TrackSetting { enabled, volume })
                .collect(),
            size_limit_mb: 10.0,
        }
    }

    #[test]
    fn gif_takes_a_palette_then_draws_the_frames_with_it() {
        let i = info(&[1, 2]);
        let plan = gif_plan(&i, GifOptions::default());
        assert_eq!((plan.width, plan.height, plan.fps), (480, 270, 15.0));
        let palette = Path::new(r"C:\Temp\framecut-2pass-1\palette.png");
        let first = strings(&gif_palette_args(&i, 12.5, 16.0, &plan, palette));
        assert!(has(&first, ["-ss", "12.500000"]) && has(&first, ["-t", "3.500000"]));
        assert_eq!(
            after(&first, "-filter_complex"),
            "[0:0]fps=15,scale=480:-1:flags=lanczos,palettegen=stats_mode=diff[p]"
        );
        assert!(has(&first, ["-frames:v", "1"]) && has(&first, ["-an", "-frames:v"]));
        assert_eq!(first.last().unwrap(), &palette.display().to_string());
        assert!(
            first.contains(&"-y".to_string()),
            "the palette of a try before is replaced"
        );

        let out = Path::new(r"D:\Клипы & co\.framecut-1-1.tmp");
        let second = strings(&gif_args(&i, 12.5, 16.0, &plan, palette, out));
        let inputs: Vec<&String> = second
            .windows(2)
            .filter(|w| w[0] == "-i")
            .map(|w| &w[1])
            .collect();
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[1], &palette.display().to_string());
        assert_eq!(
            after(&second, "-filter_complex"),
            "[0:0]fps=15,scale=480:-1:flags=lanczos[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle[g]"
        );
        assert!(
            has(&second, ["-loop", "0"])
                && has(&second, ["-f", "gif"])
                && second.contains(&"-an".to_string())
        );
        assert!(
            !second
                .iter()
                .any(|a| a.starts_with("-c:a") || a.contains("aac")),
            "no sound"
        );
        assert!(second.contains(&"-n".to_string()), "never overwrites");
        // `-t` after both inputs: it limits the output, not the palette.
        let t = second.iter().position(|a| a == "-t").unwrap();
        assert!(t > second.iter().rposition(|a| a == "-i").unwrap());
        assert_eq!(second.last().unwrap(), &out.display().to_string());
    }

    #[test]
    fn gif_size_and_rate_never_exceed_the_source() {
        let mut i = info(&[]);
        // A 640x360 source at 30 fps: «Оригинал» and 640 are the same.
        i.video.width = 640;
        i.video.height = 360;
        assert_eq!(gif_plan(&i, GifOptions { fps: 15, width: 0 }).width, 640);
        assert_eq!(
            gif_plan(
                &i,
                GifOptions {
                    fps: 15,
                    width: 1000
                }
            )
            .width,
            640
        );
        assert_eq!(
            gif_plan(
                &i,
                GifOptions {
                    fps: 15,
                    width: 320
                }
            )
            .height,
            180
        );
        i.video.average_fps = 12.0;
        i.video.nominal_fps = 12.0;
        assert_eq!(
            gif_plan(
                &i,
                GifOptions {
                    fps: 30,
                    width: 320
                }
            )
            .fps,
            12.0
        );
        // The estimate grows with length, width and rate.
        let small = estimate_gif(
            &i,
            GifOptions {
                fps: 10,
                width: 320,
            },
            0.0,
            5.0,
        );
        assert!(small > 0);
        assert!(
            estimate_gif(
                &i,
                GifOptions {
                    fps: 10,
                    width: 320
                },
                0.0,
                10.0
            ) > small
        );
        assert!(
            estimate_gif(
                &i,
                GifOptions {
                    fps: 10,
                    width: 640
                },
                0.0,
                5.0
            ) > small
        );
        assert_eq!(
            estimate_gif(&i, GifOptions::default(), 5.0, 5.0),
            (480.0 * 270.0 * GIF_BYTES_PER_PIXEL) as u64,
            "one frame at least"
        );
    }

    #[test]
    fn a_gif_steps_down_in_width_and_rate_until_it_fits() {
        let i = info(&[]); // 1920x1080, 60 fps
        let from = gif_plan(
            &i,
            GifOptions {
                fps: 30,
                width: 640,
            },
        );
        let limit = 8 * 1024 * 1024;
        // Fits as it is: unchanged.
        let fit = gif_fit(&i, from, 3.0, limit, GIF_BYTES_PER_PIXEL).unwrap();
        assert_eq!(fit.plan, from);
        // Longer: smaller, width and rate in turn, never above where it began.
        let fit = gif_fit(&i, from, 20.0, limit, GIF_BYTES_PER_PIXEL).unwrap();
        assert!(fit.expected as f64 <= limit as f64 * GIF_FIT_SHARE);
        assert!(
            fit.plan.width < 640 && fit.plan.fps < 30.0,
            "{:?}",
            fit.plan
        );
        // Each step only goes down.
        let next = gif_fit(&i, fit.plan, 20.0, limit, GIF_BYTES_PER_PIXEL * 2.0).unwrap();
        assert!(next.plan.width <= fit.plan.width && next.plan.fps <= fit.plan.fps);
        assert!(next.plan != fit.plan);
        // A size nothing fits into, and how much shorter it must be.
        assert_eq!(
            gif_fit(&i, from, 600.0, 100 * 1024, GIF_BYTES_PER_PIXEL),
            None
        );
        let gif = GifOptions {
            fps: 30,
            width: 640,
        };
        let Some(Refusal::TooLong {
            shorten_by,
            max_duration,
        }) = gif_refusal(&i, gif, 0.0, 600.0, 0.1)
        else {
            panic!()
        };
        assert!(shorten_by > 1.0 && max_duration < 600.0);
        let limit_bytes = (0.1 * sizefit::MB) as u64;
        assert!(
            gif_fit(
                &i,
                from,
                max_duration * 0.99,
                limit_bytes,
                GIF_BYTES_PER_PIXEL
            )
            .is_some(),
            "as long as it says fits"
        );
        assert!(
            gif_fit(
                &i,
                from,
                max_duration * 1.01,
                limit_bytes,
                GIF_BYTES_PER_PIXEL
            )
            .is_none()
        );
        assert_eq!(gif_refusal(&i, gif, 0.0, 3.0, 8.0), None);
        // The steps end at 160 px and 8 fps.
        let tiny = gif_fit(&i, from, 60.0, 1024 * 1024, 0.01).unwrap();
        assert!(tiny.plan.width >= 160 && tiny.plan.fps >= 8.0);
    }

    #[test]
    fn webm_is_vp9_and_opus_at_constant_quality() {
        let i = info(&[1, 2]);
        let s = settings(
            OutputFormat::WebM,
            ExportMode::Fast,
            &[(true, 1.0), (true, 1.0)],
        );
        let out = Path::new("out.tmp");
        let a = strings(&webm_args(&i, 10.0, 20.0, &s, WebmVideo::Single, out));
        for pair in [
            ["-c:v", "libvpx-vp9"],
            ["-row-mt", "1"],
            ["-deadline", "good"],
            ["-cpu-used", "2"],
            ["-crf", "32"],
            ["-b:v", "0"],
        ] {
            assert!(has(&a, pair), "{pair:?} in {a:?}");
        }
        assert!(has(&a, ["-ss", "10.000000"]) && has(&a, ["-t", "10.000000"]));
        // Two tracks mixed into one, encoded to Opus: nothing copied.
        assert!(has(&a, ["-c:a:0", "libopus"]) && has(&a, ["-b:a:0", "128k"]));
        assert!(!a.iter().any(|x| x == "copy" || x == "aac"));
        assert!(after(&a, "-filter_complex").contains("amix=inputs=2"));
        assert!(has(&a, ["-f", "webm"]));
        // Separate: one Opus track each.
        let separate = Settings {
            audio_mode: AudioMode::Separate,
            ..s.clone()
        };
        let a = strings(&webm_args(
            &i,
            10.0,
            20.0,
            &separate,
            WebmVideo::Single,
            out,
        ));
        assert!(has(&a, ["-c:a:0", "libopus"]) && has(&a, ["-c:a:1", "libopus"]));
        // No tracks: no sound.
        let silent = settings(
            OutputFormat::WebM,
            ExportMode::Fast,
            &[(false, 1.0), (false, 1.0)],
        );
        let a = strings(&webm_args(&i, 10.0, 20.0, &silent, WebmVideo::Single, out));
        assert!(a.contains(&"-an".to_string()) && !a.iter().any(|x| x == "libopus"));
        // The precise mode encodes at its bitrate, its size scales.
        let mut precise = settings(
            OutputFormat::WebM,
            ExportMode::Precise,
            &[(true, 1.0), (true, 1.0)],
        );
        precise.precise.video_mbps = Some(4.0);
        precise.precise.short_side = Some(720);
        let a = strings(&webm_args(&i, 10.0, 20.0, &precise, WebmVideo::Single, out));
        assert!(has(&a, ["-b:v", "4000k"]) && !a.iter().any(|x| x == "-crf"));
        assert!(after(&a, "-vf").starts_with("scale=1280:720"));
    }

    /// The field shows the source's bitrate until one is typed: that one is
    /// encoded at and counted, not a quality of its own.
    #[test]
    fn a_precise_webm_takes_the_bitrate_the_field_shows() {
        let i = info(&[1]); // 8 Mbit/s of video
        let mut s = settings(OutputFormat::WebM, ExportMode::Precise, &[(true, 1.0)]);
        let mut sizes = Vec::new();
        for typed in [None, Some(8.0), Some(2.5)] {
            s.precise.video_mbps = typed;
            let shown = precise_out(&i, &s);
            let a = strings(&webm_args(
                &i,
                0.0,
                10.0,
                &s,
                WebmVideo::Single,
                Path::new("out.tmp"),
            ));
            assert_eq!(after(&a, "-b:v"), format!("{}k", shown.video_kbps));
            assert_eq!(after(&a, "-b:a:0"), format!("{}k", shown.audio_kbps));
            assert!(!a.iter().any(|x| x == "-crf"), "{typed:?}: {a:?}");
            let want = u64::from(shown.video_kbps + shown.audio_kbps) * 1000 / 8 * 10;
            let got = estimate_webm(&i, &s, 0.0, 10.0).unwrap();
            assert_eq!(got, want, "{typed:?}");
            sizes.push(got);
        }
        assert_eq!(sizes[0], sizes[1], "8 Mbit/s typed or the source's own");
        assert!(sizes[2] < sizes[0]);
    }

    #[test]
    fn webm_fits_a_size_in_two_vp9_passes() {
        let i = info(&[1, 2]);
        let s = settings(
            OutputFormat::WebM,
            ExportMode::FitSize,
            &[(true, 1.0), (true, 1.0)],
        );
        let plan = fit_plan(&i, &s, 0.0, 30.0).unwrap();
        let first = FitPass {
            plan,
            video_kbps: plan.video_kbps,
            pass: 1,
        };
        let a = strings(&build_fit(
            &i,
            0.0,
            30.0,
            &s,
            Encoder::Cpu,
            Path::new(NULL_OUTPUT),
            &first,
        ));
        assert!(
            has(&a, ["-c:v", "libvpx-vp9"])
                && has(&a, ["-pass", "1"])
                && has(&a, ["-passlogfile", PASS_LOG])
        );
        assert!(has(&a, ["-b:v", &format!("{}k", plan.video_kbps)]));
        assert!(a.contains(&"-an".to_string()) && has(&a, ["-f", "null"]));
        let second = FitPass { pass: 2, ..first };
        let a = strings(&build_fit(
            &i,
            0.0,
            30.0,
            &s,
            Encoder::Cpu,
            Path::new("x.tmp"),
            &second,
        ));
        assert!(
            has(&a, ["-pass", "2"]) && has(&a, ["-c:a:0", "libopus"]) && has(&a, ["-f", "webm"])
        );
        assert!(!a.iter().any(|x| x == "-crf"), "a bitrate, not a quality");
    }

    #[test]
    fn formats_get_their_extensions() {
        let i = info(&[1]);
        let names = |format| {
            let s = settings(format, ExportMode::Fast, &[(true, 1.0)]);
            container_for(&i, &s).extension()
        };
        assert_eq!(names(OutputFormat::Mp4), "mp4");
        assert_eq!(names(OutputFormat::WebM), "webm");
        assert_eq!(names(OutputFormat::Gif), "gif");
        let taken = [PathBuf::from(r"D:\out\clip_cut.gif")];
        assert_eq!(
            output_path_base(Path::new(r"D:\out"), "clip_cut", Container::Gif, |p| taken
                .iter()
                .any(|t| t == p)),
            PathBuf::from(r"D:\out\clip_cut_2.gif")
        );
    }

    #[test]
    fn a_gif_bar_only_moves_forward() {
        let now = Instant::now();
        let mut end = 0.0;
        for attempt in 0..GIF_MAX_TRIES {
            let (palette, frames) = gif_spans(attempt, true, now);
            assert!(
                palette.offset >= end - 1e-9
                    && frames.offset >= palette.offset + palette.share - 1e-9
            );
            assert_eq!(palette.pass, Pass::First);
            end = frames.offset + frames.share;
        }
        assert!((end - 1.0).abs() < 1e-9);
        let (palette, frames) = gif_spans(0, false, now);
        assert_eq!(
            (palette.share, frames.offset, frames.offset + frames.share),
            (0.2, 0.2, 1.0)
        );
    }
}
