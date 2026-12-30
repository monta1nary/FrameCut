//! «Под размер»: the plan for a size limit, the passes, and writing the file again
//! when it comes out too big.

use super::*;

/// The arguments of one fit-to-size pass with `encoder`.
pub(super) fn build_fit(
    info: &MediaInfo,
    start: f64,
    end: f64,
    settings: &Settings,
    encoder: Encoder,
    output: &Path,
    fit: &FitPass,
) -> Vec<OsString> {
    if settings.format == OutputFormat::WebM {
        return formats::webm_args(
            info,
            start,
            end,
            settings,
            formats::WebmVideo::Fit(fit),
            output,
        );
    }
    let settings = Settings {
        encoder,
        ..settings.clone()
    };
    build(
        info,
        start,
        0.0,
        end,
        &settings,
        Container::Mp4,
        output,
        Some(fit),
    )
}

/// Most times a too-big result is written again with a lower bitrate.
pub const MAX_REENCODES: u8 = 2;

/// The plan for a "fit to size" job, as [`run`] will make it.
pub fn fit_plan(
    info: &MediaInfo,
    settings: &Settings,
    start: f64,
    end: f64,
) -> Result<Plan, Refusal> {
    let end = end.min(info.duration);
    let (width, height) = info.video.display_size();
    sizefit::plan(sizefit::Input {
        duration: end - start,
        width,
        height,
        fps: info.video.fps(),
        audio_tracks: audio_outputs(info, settings),
        limit_mb: settings.size_limit_mb,
    })
}

/// Why a fragment does not fit, in words.
pub fn explain_refusal(refusal: Refusal, limit_mb: f64) -> String {
    match refusal {
        Refusal::Empty => crate::i18n::t("export.empty").into(),
        Refusal::TooLong {
            shorten_by,
            max_duration,
        } => {
            let whole = max_duration.floor();
            let length = format!("{}:{:02}", whole as u64 / 60, whole as u64 % 60);
            crate::tr!(
                "export.too_long",
                limit = format_mb(limit_mb),
                lines = sizefit::LADDER.last().map_or(360, |r| r.short_side),
                times = crate::i18n::decimal((shorten_by * 10.0).ceil() / 10.0, 1),
                length = length,
            )
        }
    }
}

/// Whether a file of `bytes` is within `limit_mb` as it is: encoding it to
/// that size would only make it bigger or worse.
pub fn within_limit(bytes: u64, limit_mb: f64) -> bool {
    bytes as f64 <= limit_mb * sizefit::MB
}

/// "10", "7,5" (in English "7.5").
pub fn format_mb(mb: f64) -> String {
    if (mb - mb.round()).abs() < 1e-9 {
        format!("{}", mb.round() as i64)
    } else {
        crate::i18n::decimal(mb, 1)
    }
}

/// How a fit-to-size attempt with one encoder ended badly.
pub(super) enum FitError {
    /// The encoder itself failed: the processor may do it instead.
    Encoder(Failure),
    /// Anything else: cancelled, too big, the disk.
    Other(Failure),
}

pub(super) fn run_fit(
    tools: &FfTools,
    job: &Job,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
    log_path: &Path,
    dest: Dest,
) -> Result<Done, Failure> {
    let fail = Failure::new;
    let started = Instant::now();
    let settings = &job.settings;
    let start = job.start;
    let end = job.end.min(job.info.duration).max(start + 0.001);
    let plan = fit_plan(&job.info, settings, start, end)
        .map_err(|r| fail(explain_refusal(r, settings.size_limit_mb), None))?;
    let container = container_for(&job.info, settings);
    let fit = Fit {
        job,
        plan,
        start,
        end,
        log_path,
        dest: &dest,
        started,
        container,
    };

    // A video card: one pass, aiming a little lower (it has no first pass to
    // learn the picture from). So is AV1 on the processor.
    let mut failed_encoder = None;
    if settings.encoder != Encoder::Cpu {
        let first_kbps = (plan.video_kbps as f64 * (1.0 - GPU_FIT_HEADROOM)).floor() as u32;
        match fit.passes(
            tools,
            settings.encoder,
            None,
            first_kbps,
            cancel,
            on_progress,
        ) {
            Ok(done) => return Ok(done),
            // Its complaint stays in the log, before the processor's passes.
            Err(FitError::Encoder(_)) if settings.fallback && !cancel.is_cancelled() => {
                failed_encoder = Some(settings.encoder);
            }
            Err(FitError::Encoder(f) | FitError::Other(f)) => return Err(f),
        }
    }

    // AV1 on the processor: one pass like a video card, written again with
    // a lower bitrate while too big.
    if settings.codec == VideoCodec::Av1 {
        let first_kbps = (plan.video_kbps as f64 * (1.0 - GPU_FIT_HEADROOM)).floor() as u32;
        return match fit.passes(tools, Encoder::Cpu, None, first_kbps, cancel, on_progress) {
            Ok(mut done) => {
                done.fell_back = failed_encoder.is_some();
                done.failed_encoder = failed_encoder;
                Ok(done)
            }
            Err(FitError::Encoder(f) | FitError::Other(f)) => Err(f),
        };
    }

    // The processor: two passes, the first only learning the picture.
    let work = WorkDir::create(&job.work_dir)
        .map_err(|e| fail(crate::tr!("export.no_work_dir", error = e), None))?;
    let first = FitPass {
        plan,
        video_kbps: plan.video_kbps,
        pass: 1,
    };
    let args = build_fit(
        &job.info,
        start,
        end,
        settings,
        Encoder::Cpu,
        Path::new(NULL_OUTPUT),
        &first,
    );
    let span = Span {
        offset: 0.0,
        share: FIT_FIRST_SHARE,
        pass: Pass::First,
        started,
    };
    let attempt = run_ffmpeg(
        tools,
        &args,
        end - start,
        log_path,
        Some(&work.0),
        span,
        cancel,
        on_progress,
    );
    if cancel.is_cancelled() {
        return Err(Failure::cancelled());
    }
    match attempt {
        Ok(a) if a.ok => {}
        Ok(a) => return Err(fail(explain(&a.log_text), Some(log_path.to_path_buf()))),
        Err(e) => {
            return Err(fail(
                crate::tr!("export.ffmpeg_start", error = e),
                Some(log_path.to_path_buf()),
            ));
        }
    }
    match fit.passes(
        tools,
        Encoder::Cpu,
        Some(&work),
        plan.video_kbps,
        cancel,
        on_progress,
    ) {
        Ok(mut done) => {
            done.fell_back = failed_encoder.is_some();
            done.failed_encoder = failed_encoder;
            Ok(done)
        }
        Err(FitError::Encoder(f) | FitError::Other(f)) => Err(f),
    }
}

/// A video card writes a fit-to-size file this much under the plan's bitrate.
pub const GPU_FIT_HEADROOM: f64 = 0.03;

/// The bar of a fit-to-size export: the processor's first pass, then the
/// file; the last [`FIT_RETRY_SHARE`] is kept for writing it again, so a
/// retry moves the bar on instead of back.
pub(super) const FIT_FIRST_SHARE: f64 = 0.45;

pub(super) const FIT_RETRY_SHARE: f64 = 0.05;

/// Where one write of a fit-to-size export sits on the bar.
pub(super) fn fit_span(two_pass: bool, reencodes: u8, started: Instant) -> Span {
    let writes_from = if two_pass { FIT_FIRST_SHARE } else { 0.0 };
    let retries_from = 1.0 - FIT_RETRY_SHARE;
    match reencodes {
        0 => Span {
            offset: writes_from,
            share: retries_from - writes_from,
            pass: if two_pass { Pass::Second } else { Pass::Only },
            started,
        },
        n => {
            let slice = FIT_RETRY_SHARE / f64::from(MAX_REENCODES);
            Span {
                offset: retries_from + slice * f64::from(n - 1),
                share: slice,
                pass: Pass::Retry(n),
                started,
            }
        }
    }
}

/// What every pass of one fit-to-size export shares.
pub(super) struct Fit<'a> {
    pub(super) job: &'a Job,
    pub(super) plan: Plan,
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) log_path: &'a Path,
    pub(super) dest: &'a Dest,
    pub(super) started: Instant,
    /// MP4, or WebM.
    pub(super) container: Container,
}

impl Fit<'_> {
    /// Writes the file, and again with a lower bitrate while it comes out too
    /// big. `work`: the processor's statistics from its first pass; without
    /// it each write is a single pass of `encoder`.
    pub(super) fn passes(
        &self,
        tools: &FfTools,
        encoder: Encoder,
        work: Option<&WorkDir>,
        first_kbps: u32,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(Stage),
    ) -> Result<Done, FitError> {
        let (job, plan, settings) = (self.job, self.plan, &self.job.settings);
        let duration = self.end - self.start;
        let fail = |message: String, log: Option<PathBuf>| Failure::new(message, log);
        let two_pass = work.is_some();
        let mut video_kbps = first_kbps;
        let mut reencodes = 0u8;
        loop {
            let final_path = output_path_base(
                &self.dest.main,
                &job.base_name(),
                self.container,
                Path::exists,
            );
            let tmp = temp_path(&final_path);
            let pass = FitPass {
                plan,
                video_kbps,
                pass: if two_pass { 2 } else { 0 },
            };
            let args = build_fit(
                &job.info, self.start, self.end, settings, encoder, &tmp, &pass,
            );
            let span = fit_span(two_pass, reencodes, self.started);
            let attempt = run_ffmpeg(
                tools,
                &args,
                duration,
                self.log_path,
                work.map(|w| w.0.as_path()),
                span,
                cancel,
                on_progress,
            );
            if cancel.is_cancelled() {
                return Err(FitError::Other(Failure::cancelled().discarding(&tmp)));
            }
            let log = Some(self.log_path.to_path_buf());
            let size = std::fs::metadata(&tmp).map_or(0, |m| m.len());
            match attempt {
                Ok(a) if a.ok && size > 0 => {}
                // A video card that gives up: the processor may still do it.
                Ok(a) if encoder != Encoder::Cpu => {
                    let failure = Failure::new(explain(&a.log_text), log).discarding(&tmp);
                    return Err(FitError::Encoder(failure));
                }
                Ok(a) if !a.ok => {
                    return Err(FitError::Other(
                        fail(explain(&a.log_text), log).discarding(&tmp),
                    ));
                }
                Ok(_) => {
                    return Err(FitError::Other(
                        fail(crate::i18n::t("export.no_output").into(), log).discarding(&tmp),
                    ));
                }
                Err(e) => {
                    return Err(FitError::Other(
                        fail(crate::tr!("export.ffmpeg_start", error = e), log).discarding(&tmp),
                    ));
                }
            }
            if size <= plan.limit_bytes {
                let made = deliver(
                    &tmp,
                    job,
                    &self.dest.main,
                    &self.dest.others,
                    self.dest.failed.clone(),
                    self.container,
                    cancel,
                    on_progress,
                )
                .map_err(|message| {
                    FitError::Other(undelivered(message, log.clone(), cancel, &tmp))
                })?;
                let frame = job.info.video.frame_duration();
                let wrong = check_duration(tools, &made.path, duration, frame);
                return Ok(Done {
                    path: made.path,
                    start: self.start,
                    encoder: Some(encoder),
                    fell_back: false,
                    failed_encoder: None,
                    log: self.log_path.to_path_buf(),
                    fit: Some(FitReport {
                        plan,
                        size,
                        video_kbps,
                        reencodes,
                    }),
                    copies: made.copies,
                    length_ok: wrong.is_none(),
                    warning: wrong.or(made.warning),
                });
            }
            // Too big. Lower the picture's bitrate by the excess, aiming 3 % under
            // the target this time, and write the file again.
            let excess_bits =
                (size as f64 - plan.target_bytes as f64 * sizefit::TARGET_SHARE) * 8.0;
            let lowered = video_kbps as f64 - excess_bits / duration / 1000.0;
            if reencodes >= MAX_REENCODES || lowered < sizefit::HARD_FLOOR_KBPS as f64 {
                let mut failure = Failure::new(
                    crate::tr!(
                        "export.still_too_big",
                        size = format_mb((size as f64 / sizefit::MB * 10.0).ceil() / 10.0),
                        limit = format_mb(settings.size_limit_mb),
                        times = reencodes,
                    ),
                    log,
                );
                failure.oversized = Some(Box::new(Oversized {
                    tmp,
                    size,
                    limit_bytes: plan.limit_bytes,
                    dir: self.dest.main.clone(),
                    base: job.base_name(),
                    copy_to: self.dest.others.clone(),
                    failed: self.dest.failed.clone(),
                    order: order(job),
                    container: self.container,
                    replace: job.replace.clone(),
                }));
                return Err(FitError::Other(failure));
            }
            if !process::remove_file_patiently(&tmp) {
                return Err(FitError::Other(
                    fail(crate::i18n::t("export.retry_delete_failed").into(), log).discarding(&tmp),
                ));
            }
            video_kbps = lowered.floor() as u32;
            reencodes += 1;
        }
    }
}
