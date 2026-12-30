//! An export from its start to what becomes of the source, its expected size and
//! time.

use super::*;

pub(super) enum ExportState {
    Idle,
    Running {
        cancel: CancelToken,
        rx: mpsc::Receiver<ExportMsg>,
        thread: JoinHandle<()>,
        stage: Stage,
        /// The share of its bar in the full window.
        climb: outcome::Climb,
        file: String,
        mode: ExportMode,
        /// When it started and how long it was thought to take.
        started: Instant,
        estimate: Option<timing::Estimate>,
    },
    Failed(Failure),
}

/// «Около 40 с»: recomputed once the settings have rested a moment.
#[derive(Default)]
pub(super) struct TimeLine {
    /// What it was last computed from, and since when that is so.
    pub(super) job: Option<timing::Job>,
    pub(super) since: Option<Instant>,
    pub(super) shown: Option<timing::Estimate>,
}

/// Settings changing this quickly (a slider dragged) do not recompute the time.
pub(super) const TIME_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

pub(super) enum ExportMsg {
    Stage(Stage),
    Finished(Result<Done, Failure>),
}

impl App {
    pub(super) fn start_export(&mut self, ctx: &egui::Context) {
        self.export_named(ctx, None);
    }

    /// Exports the cut. `named`: the name settled in a window; `None` asks
    /// for it first when «Спрашивать имя перед экспортом» is on, else takes
    /// the template, and asks only when there is such a file.
    pub(super) fn export_named(&mut self, ctx: &egui::Context, named: Option<outcome::Named>) {
        if !self.can_start_export() || self.doc.is_none() || self.file_held() {
            return;
        }
        let Ok(tools) = self.tools.clone() else {
            return;
        };
        // A key pressed with «Экспорт» greyed out: the reason, not a failure.
        if let Some(why) = self.range_problem() {
            self.notice = Some((why, false, Instant::now()));
            return;
        }
        if self.codec_missing() {
            self.notice = Some((t("av1.unavailable").into(), false, Instant::now()));
            return;
        }
        // The first export: ask where to.
        if self.config.export_dirs.is_empty() && !self.add_export_dir() {
            return;
        }
        self.dirs_stale = true;
        self.refresh_export_dirs(ctx);
        let mut dirs = self.config.selected_export_dirs().into_iter();
        let Some(dir) = dirs.next() else {
            self.folder_warning = Some(Instant::now());
            self.notice = Some((t("folders.pick_export_dot").into(), false, Instant::now()));
            return;
        };
        let copy_to: Vec<PathBuf> = dirs.collect();
        let Some(doc) = &self.doc else { return };
        let settings = self.export_settings(doc);
        let container = export::container_for(&doc.media.info, &settings);
        if named.is_none() && self.config.ask_name_before_export {
            let name = self.planned_name(doc, None, Some(&dir), container).name;
            self.name_ask = Some(dialog::NameAsk::new(name));
            return;
        }
        let base = match &named {
            Some(n) if n.asked.is_some() => n.text.clone(),
            _ => {
                let typed = named.as_ref().map(|n| n.text.as_str());
                self.planned_name(doc, typed, Some(&dir), container).name
            }
        };
        let file = format!("{base}.{}", container.extension());
        let from_window = named.as_ref().is_some_and(|n| n.asked.is_none());
        if !from_window {
            let taken: Vec<PathBuf> = std::iter::once(&dir)
                .chain(&copy_to)
                .map(|d| d.join(&file))
                .filter(|f| f.is_file())
                .collect();
            let asked = named.as_ref().and_then(|n| n.asked.as_deref());
            if taken.iter().any(|f| !asked.unwrap_or_default().contains(f)) {
                let source = doc.media.info.path.clone();
                let mut numbered: Vec<String> = Vec::new();
                for d in taken.iter().filter_map(|f| f.parent()) {
                    let free = export::output_path_base(d, &base, container, Path::exists);
                    let name = file_name(&free);
                    if !numbered.contains(&name) {
                        numbered.push(name);
                    }
                }
                self.taken_ask = Some(dialog::TakenAsk {
                    own: taken.iter().any(|f| trash::same_file(f, &source)),
                    base,
                    files: taken,
                    numbered,
                    source,
                });
                ctx.request_repaint();
                return;
            }
        }
        let replace = match &named {
            Some(n) if n.overwrite => n.asked.clone().unwrap_or_else(|| vec![dir.join(&file)]),
            _ => Vec::new(),
        };
        let again = outcome::Again {
            named: named.clone(),
            encoder: self.encoder_override,
            dir: dir.clone(),
            cut: doc.sel,
            took: None,
            key: None,
        };
        self.player.stop();
        let Some(doc) = &self.doc else { return };
        // For «Скопировать отчёт»: what the export encodes with.
        framecut_core::report::set_encoder(&match settings.format {
            config::OutputFormat::Mp4 if settings.mode == ExportMode::Fast => "copy".to_string(),
            config::OutputFormat::Mp4 => format!("{:?} {:?}", settings.encoder, settings.codec),
            config::OutputFormat::WebM => "libvpx-vp9".to_string(),
            config::OutputFormat::Gif => "gif".to_string(),
        });
        let job = Job {
            info: (*doc.media.info).clone(),
            start: doc.sel.0,
            end: doc.sel.1,
            settings,
            dir,
            log_dir: self.log_dir.clone(),
            work_dir: std::env::temp_dir(),
            suffix: export::CUT_SUFFIX.into(),
            name: Some(base),
            copy_to,
            replace,
        };
        let file = doc
            .media
            .info
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let (token, ctx2) = (cancel.clone(), ctx.clone());
        let thread = std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx2.clone();
            let started = Instant::now();
            let result = export::run(&tools, &job, &token, move |stage| {
                let _ = progress_tx.send(ExportMsg::Stage(stage));
                anim::progress_came(&progress_ctx);
            });
            crate::perf::log(format_args!(
                "export {:?} with {:?}, {:.1} s of video: {:.2} s, {}",
                job.settings.mode,
                job.settings.encoder,
                job.end - job.start,
                started.elapsed().as_secs_f64(),
                if result.is_ok() { "done" } else { "failed" }
            ));
            let _ = tx.send(ExportMsg::Finished(result));
            ctx2.request_repaint();
        });
        // Stopped halfway, the line about the file before comes back.
        match &mut self.done_view {
            Some(view) => view.fold(),
            None => self.last_done = None,
        }
        self.again = Some(again);
        self.trash_note = None;
        self.log_view = None;
        self.cancel_confirm = false;
        let estimate = self
            .time_job()
            .and_then(|j| timing::estimate(&j, &self.config.encode_speeds));
        // The panel's encoder was for this export only.
        self.encoder_override = None;
        self.export = ExportState::Running {
            cancel,
            rx,
            thread,
            stage: Stage::Preparing,
            climb: outcome::Climb::default(),
            file,
            mode: self.encoding_mode(),
            started: Instant::now(),
            estimate,
        };
    }

    /// What the next export's time is estimated from; `None` when there is
    /// nothing to go by.
    pub(super) fn time_job(&self) -> Option<timing::Job> {
        let doc = self.doc.as_ref()?;
        let (start, end) = doc.sel;
        if end <= start {
            return None;
        }
        let info = &doc.media.info;
        let settings = self.export_settings(doc);
        let source = (info.video.width, info.video.height, info.video.fps());
        let mode = self.encoding_mode();
        let output = match self.config.mode {
            _ if settings.format == config::OutputFormat::Gif => {
                let gif = self.gif_made(info, &settings, end - start);
                (gif.width, gif.height, gif.fps)
            }
            ExportMode::Fast => source,
            ExportMode::Precise => {
                let o = export::precise_out(info, &settings);
                (o.width, o.height, o.fps)
            }
            ExportMode::FitSize => {
                let plan = self.fit_plan()?.ok()?;
                (
                    plan.width,
                    plan.height,
                    if plan.fps_reduced {
                        sizefit::REDUCED_FPS
                    } else {
                        source.2
                    },
                )
            }
        };
        let bytes = if mode == ExportMode::Fast {
            self.current_estimate().0?.bytes
        } else {
            0
        };
        Some(timing::Job {
            format: settings.format,
            mode,
            encoder: settings.encoder,
            codec: settings.codec,
            seconds: end - start,
            source,
            output,
            bytes,
            two_pass: mode == ExportMode::FitSize && settings.encoder == Encoder::Cpu,
        })
    }

    /// The picture of the GIF of `seconds`; with a size limit, of its first try.
    fn gif_made(&self, info: &MediaInfo, settings: &Settings, seconds: f64) -> export::GifPlan {
        let plan = export::gif_plan(info, settings.gif);
        if settings.mode != ExportMode::FitSize {
            return plan;
        }
        let limit = (settings.size_limit_mb * sizefit::MB) as u64;
        export::gif_fit(info, plan, seconds, limit, export::GIF_BYTES_PER_PIXEL)
            .map_or(plan, |fit| fit.plan)
    }

    /// «Около 40 с · кодирует NVIDIA», recomputed [`TIME_DEBOUNCE`] after the
    /// settings last changed; `None` when there is nothing to estimate.
    pub(super) fn time_text(&mut self, ctx: &egui::Context) -> Option<String> {
        let job = self.time_job();
        let line = &mut self.time_line;
        if line.job != job {
            line.job = job;
            line.since = Some(Instant::now());
        }
        let job = line.job?;
        if let Some(since) = line.since {
            let left = TIME_DEBOUNCE.saturating_sub(since.elapsed());
            if left.is_zero() {
                line.shown = timing::estimate(&job, &self.config.encode_speeds);
                line.since = None;
            } else {
                ctx.request_repaint_after(left);
            }
        }
        let estimate = line.shown.as_ref()?;
        Some(timing::line(estimate, job.mode, job.encoder))
    }

    pub(super) fn poll_export(&mut self, ctx: &egui::Context) {
        let ExportState::Running {
            rx,
            stage,
            climb,
            started,
            estimate,
            ..
        } = &mut self.export
        else {
            return;
        };
        let (started, estimate) = (*started, estimate.clone());
        let mut finished = None;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ExportMsg::Stage(s) => {
                    climb.to(jobs::stage_fraction(&s));
                    *stage = s;
                }
                ExportMsg::Finished(result) => finished = Some(result),
            }
        }
        // Copying is not stopped halfway: nothing to ask about either.
        if matches!(stage, Stage::Copying { .. }) {
            self.cancel_confirm = false;
        }
        if finished.is_some() {
            self.cancel_confirm = false;
            let key = self.export_key();
            if let Some(again) = &mut self.again {
                again.took = Some(started.elapsed().as_secs_f64());
                again.key = key;
            }
        }
        match finished {
            Some(Ok(done)) => {
                if let Some(encoder) = done.failed_encoder {
                    self.remember_failed_encoder(self.config.codec, encoder);
                }
                // How long it really took corrects the next estimates of its
                // kind; not when another encoder took over halfway.
                if let Some(estimate) = &estimate
                    && !done.fell_back
                {
                    timing::learn(
                        &mut self.config.encode_speeds,
                        estimate,
                        started.elapsed().as_secs_f64(),
                    );
                    self.time_line = TimeLine::default();
                }
                self.tell_finished(ctx, std::slice::from_ref(&done.path), None);
                // The full window's card says it itself.
                if let Some(warning) = &done.warning
                    && self.mode != Mode::Full
                {
                    self.notice = Some((warning.clone(), false, Instant::now()));
                }
                // Only the finished file, under its final name.
                if self.config.auto_copy_to_clipboard {
                    self.copy_to_clipboard(ctx, done.path.clone());
                }
                let saved = done.path.clone();
                let report = CopyReport::of(&done.copies);
                // «Убрать исходник в корзину»: only when every folder has the
                // file, it is as long as asked for, and it is not the source.
                if let Some(source) = self.doc.as_ref().map(|d| d.media.info.path.clone()) {
                    let results: Vec<PathBuf> = std::iter::once(done.path.clone())
                        .chain(
                            done.copies
                                .iter()
                                .filter_map(|c| c.result.as_ref().ok().cloned()),
                        )
                        .collect();
                    let made_lately = self.config.recent_outputs.clone();
                    let check = trash::Check {
                        enabled: self.config.trash_source_after_export,
                        source: &source,
                        results: &results,
                        all_folders: report.is_none(),
                        duration_ok: done.length_ok,
                        made_lately: &made_lately,
                    };
                    for made in &results {
                        self.config.remember_output(made);
                    }
                    self.dispose_source(check, dialog::TrashFrom::Export);
                }
                if self.mode == Mode::Full {
                    let mut view = outcome::DoneView::of(&done, &self.config, self.again.as_ref());
                    // The question about the source is asked in the card too.
                    view.ask = self
                        .trash_asks
                        .iter()
                        .position(|a| a.from == dialog::TrashFrom::Export)
                        .and_then(|k| self.trash_asks.remove(k));
                    self.done_view = Some(view);
                } else {
                    // A failed folder has its own card, else there is «Готово».
                    self.copy_report = report;
                }
                self.last_done = Some(done);
                self.export = ExportState::Idle;
                // With a failed folder the compact window stays to say so;
                // with the trash question up, it waits for the answer.
                if self.mode == Mode::Compact && self.copy_report.is_none() {
                    if self.trash_asks.is_empty() {
                        self.after_compact_save(ctx, saved);
                    } else {
                        self.after_trash = Some(saved);
                    }
                }
            }
            Some(Err(failure)) if failure.cancelled => self.export = ExportState::Idle,
            Some(Err(failure)) => {
                self.tell_finished(ctx, &[], Some(&failure.message));
                self.export = ExportState::Failed(failure);
            }
            None => {}
        }
    }

    /// Files are made (or one failed): with the window in the background the
    /// taskbar button blinks and a system notification says so (Settings →
    /// Export → «Уведомлять»); the sound, when on, plays either way.
    pub(super) fn tell_finished(
        &mut self,
        ctx: &egui::Context,
        made: &[PathBuf],
        failed: Option<&str>,
    ) {
        if failed.is_none() && self.config.sound_on_export {
            self.taskbar.beep();
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if !self.config.notify_on_export || focused {
            return;
        }
        self.taskbar.flash();
        let (title, text) = match (made, failed) {
            ([path], None) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let size = std::fs::metadata(path).map_or(0, |m| m.len());
                let dir = path
                    .parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default();
                if self.jobs.left_alone(path) {
                    (name, tr!("jobs.fits", size = size_text(size)))
                } else {
                    (tr!("notify.done", name = name, size = size_text(size)), dir)
                }
            }
            (made, None) => {
                let size: u64 = made
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len())
                    .sum();
                (
                    trn!("notify.done_many", made.len() as u64, count = made.len()),
                    size_text(size),
                )
            }
            (_, Some(reason)) => (
                t("notify.failed").to_string(),
                reason.lines().next().unwrap_or_default().to_string(),
            ),
        };
        self.taskbar.notify(&title, &text);
        ctx.request_repaint();
    }

    /// The source of a finished export or conversion: to the Recycle Bin when
    /// every condition holds (asking first, unless told not to), otherwise
    /// kept, and the result says why.
    pub(super) fn dispose_source(&mut self, check: trash::Check, from: dialog::TrashFrom) {
        match trash::verdict(&check, trash::bin_available) {
            Ok(()) => {
                let ask = dialog::TrashAsk {
                    source: check.source.to_path_buf(),
                    size: std::fs::metadata(check.source).map_or(0, |m| m.len()),
                    from,
                };
                if self.config.trash_confirm {
                    self.trash_asks.push_back(ask);
                } else {
                    self.trash_now(ask);
                }
            }
            Err(keep) => self.set_trash_note(from, keep.note()),
        }
    }

    pub(super) fn set_trash_note(&mut self, from: dialog::TrashFrom, note: Option<String>) {
        let Some(note) = note else { return };
        match from {
            dialog::TrashFrom::Export => self.trash_note = Some(note),
            // Said by itself (see files.rs).
            dialog::TrashFrom::List => {}
            dialog::TrashFrom::Job(k) => {
                if let Some(item) = self.jobs.items.get_mut(k) {
                    item.note = Some(match item.note.take() {
                        Some(before) => format!("{before}\n{note}"),
                        None => note,
                    });
                }
            }
        }
    }

    /// Moves the source to the Recycle Bin. When it was open, it closes; its
    /// card in «Недавние» then shows it gone.
    pub(super) fn trash_now(&mut self, ask: dialog::TrashAsk) {
        let note = match trash::move_to_trash(&ask.source) {
            Ok(()) => {
                self.file_gone(&ask.source);
                t("trash.moved").to_string()
            }
            Err(reason) => tr!("trash.failed", reason = reason),
        };
        self.set_trash_note(ask.from, Some(note));
    }

    /// A cut was saved in the compact window: the next file, or done.
    pub(super) fn after_compact_save(&mut self, ctx: &egui::Context, saved: PathBuf) {
        let name = saved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.open_next_in_queue(ctx) {
            self.notice = Some((tr!("queue.saved_next", name = name), true, Instant::now()));
            return;
        }
        match self.config.after_save {
            AfterSave::Close => self.close_window(ctx),
            AfterSave::Notice => {
                let lasts =
                    std::time::Duration::from_secs_f32(self.config.notice_seconds.clamp(1.0, 60.0));
                self.done_notice = Some((
                    saved,
                    Instant::now() + lasts,
                    self.config.auto_copy_to_clipboard,
                ));
            }
        }
    }

    pub(super) fn fit_plan(&self) -> Option<Result<sizefit::Plan, sizefit::Refusal>> {
        let doc = self.doc.as_ref()?;
        // A GIF fits a size by its own steps (see `gif_fit_status`).
        let gif = self.config.output_format == config::OutputFormat::Gif;
        (self.config.mode == ExportMode::FitSize && !gif).then(|| {
            let settings = Settings {
                mode: ExportMode::FitSize,
                encoder: Encoder::Cpu,
                ..self.export_settings(doc)
            };
            export::fit_plan(&doc.media.info, &settings, doc.sel.0, doc.sel.1)
        })
    }

    /// The expected size of the current selection with the current settings,
    /// and whether it is still being refined.
    pub(super) fn current_estimate(&self) -> (Option<Estimate>, bool) {
        let Some(doc) = self.doc.as_ref() else {
            return (None, false);
        };
        let settings = self.export_settings(doc);
        let sizes = doc.media.sizes.get();
        let est = estimate::estimate(&estimate::Input {
            info: &doc.media.info,
            settings: &settings,
            start: doc.sel.0,
            end: doc.sel.1,
            sizes,
            keyframe: lock(&doc.media.index).keyframe_at_or_before(doc.sel.0),
        });
        let refining = sizes.is_none()
            && !doc
                .media
                .sizes_failed
                .load(std::sync::atomic::Ordering::Relaxed);
        (est, refining)
    }

    pub(super) fn compact_can_save(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.sel.1 > d.sel.0)
            && self.folders_ready()
            && matches!(self.export, ExportState::Idle)
            && !matches!(self.fit_plan(), Some(Err(_)))
    }
}
