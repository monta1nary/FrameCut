//! Work from the Explorer menu that needs no editor: "Compress to N MB" (the
//! "fit to size" export) and «Конвертировать в MP4» (no re-encoding). Files go
//! one after another in the background; the list shows each one's progress
//! and result.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use eframe::egui::{self, Align, Layout, Ui};

use crate::theme::{self, MUTED, TEXT};
use crate::widgets;
use framecut_core::config::ExportMode;
use framecut_core::config::VideoCodec;
use framecut_core::config::{CompressTarget, Config};
use framecut_core::encoders::{self, Encoder, Known, Tuning};
use framecut_core::export::{
    self, Done, Failure, Job, Oversized, Pass, Settings, Stage, TrackSetting,
};
use framecut_core::i18n::{self, t};
use framecut_core::{CancelToken, FfTools, probe, remux, tr};

/// What is done with a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Fit into this many megabytes.
    Compress { limit_mb: f64 },
    /// Into an MP4 without re-encoding.
    Remux,
}

/// How a conversion went, for its line in the list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Remuxed {
    pub seconds: f64,
    pub audio_converted: bool,
}

pub enum State {
    Waiting,
    Running(Stage),
    Done {
        path: PathBuf,
        size: u64,
        reencodes: u8,
        remuxed: Option<Remuxed>,
    },
    Failed {
        message: String,
        log: Option<PathBuf>,
        /// Only encoding helps (a video MP4 cannot hold): «Точный» is offered.
        needs_encoding: bool,
    },
    /// Under the limit as it is: left alone. Its size.
    Fits(u64),
    /// Over the limit after the retries: the user decides.
    Oversized(Box<Oversized>, String),
    Cancelled,
}

impl State {
    fn failed(message: String) -> Self {
        State::Failed {
            message,
            log: None,
            needs_encoding: false,
        }
    }
}

pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    pub state: State,
    /// What became of the source afterwards («Исходник оставлен: …»).
    pub note: Option<String>,
    /// «Подробности» of a failure are open, with the end of the log.
    log_open: Option<String>,
}

impl Item {
    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

enum Msg {
    Stage(Stage),
    Exported(Result<Done, Failure>),
    Remuxed(Result<remux::Done, remux::Failure>),
}

/// What an over-the-limit result is offered as: it may be kept only when it
/// is smaller than the source, or compressing would have made the file bigger.
fn oversized_state(o: Box<Oversized>, message: String, source: Option<u64>) -> State {
    match source {
        Some(source) if o.size >= source => {
            if !export::discard_oversized(&o) {
                return State::failed(tr!("jobs.delete_failed", path = o.tmp.display()));
            }
            State::failed(tr!(
                "jobs.not_smaller",
                size = i18n::size(o.size),
                source = i18n::size(source)
            ))
        }
        _ => State::Oversized(o, message),
    }
}

/// A list that is done: what was made, and the files that fit as they were.
#[derive(Debug, Default, PartialEq)]
pub struct Finished {
    pub made: Vec<PathBuf>,
    pub fit: Vec<PathBuf>,
}

struct Worker {
    index: usize,
    /// The codec it encodes to, for remembering a failed video card.
    codec: VideoCodec,
    cancel: CancelToken,
    rx: mpsc::Receiver<Msg>,
    thread: Option<JoinHandle<()>>,
}

/// A conversion that finished: its source may go to the Recycle Bin.
pub struct Converted {
    pub index: usize,
    pub source: PathBuf,
    pub made: PathBuf,
    /// The result is not as long as the source.
    pub warning: Option<String>,
}

#[derive(Default)]
pub struct Jobs {
    pub items: Vec<Item>,
    worker: Option<Worker>,
    /// Finished outputs not yet put on the clipboard.
    unreported: Finished,
    /// Video card encoders that failed and were replaced by the processor,
    /// for the app to remember.
    pub failed_encoders: Vec<(VideoCodec, Encoder)>,
    /// Conversions finished since the app last looked.
    pub converted: Vec<Converted>,
}

/// What the list's buttons asked for.
pub enum Action {
    Reveal(PathBuf),
    Open(PathBuf),
    Copy(Vec<PathBuf>),
    /// Open the source in the editor with «Точный» chosen.
    OpenPrecise(PathBuf),
    /// The list was closed by the user.
    Dismiss,
}

/// The share of one file that is done.
pub fn stage_fraction(stage: &Stage) -> f64 {
    match stage {
        Stage::Preparing => 0.0,
        Stage::Encoding { fraction, .. } | Stage::Copying { fraction, .. } => *fraction,
        Stage::Finishing => 1.0,
    }
}

/// Where a compressed file goes: next to the original, or the export folder.
pub fn output_dir(config: &Config, source: &Path) -> PathBuf {
    let next_to = source.parent().map(Path::to_path_buf).unwrap_or_default();
    match config.compress_target {
        CompressTarget::NextToSource => next_to,
        CompressTarget::ExportDir => config
            .usable_export_dir()
            .map(Path::to_path_buf)
            .unwrap_or(next_to),
    }
}

/// «Без перекодирования · 2,1 с · 1,8 ГБ».
pub fn remux_summary(seconds: f64, size: u64) -> String {
    tr!(
        "remux.summary",
        time = i18n::seconds(seconds),
        size = i18n::size(size)
    )
}

impl Jobs {
    pub fn add(&mut self, paths: &[PathBuf], limit_mb: f64) {
        self.push(paths, Kind::Compress { limit_mb });
    }

    pub fn add_remux(&mut self, paths: &[PathBuf]) {
        self.push(paths, Kind::Remux);
    }

    fn push(&mut self, paths: &[PathBuf], kind: Kind) {
        for path in paths {
            self.items.push(Item {
                path: path.clone(),
                kind,
                state: State::Waiting,
                note: None,
                log_open: None,
            });
        }
    }

    /// Only conversions in the list: its titles say so.
    pub fn only_remux(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|i| i.kind == Kind::Remux)
    }

    /// The list's title: «Сжатие» or «Конвертация в MP4».
    pub fn title(&self) -> &'static str {
        if self.only_remux() {
            t("jobs.title_remux")
        } else {
            t("jobs.title")
        }
    }

    /// The window's title when the list is all there is.
    pub fn window_title(&self) -> &'static str {
        if self.only_remux() {
            t("jobs.window_title_remux")
        } else {
            t("jobs.window_title")
        }
    }

    /// Something is waiting or running.
    pub fn busy(&self) -> bool {
        self.items
            .iter()
            .any(|i| matches!(i.state, State::Waiting | State::Running(_)))
    }

    /// Something still needs the user: work, or a decision about a big file.
    pub fn needs_window(&self) -> bool {
        self.busy()
            || self
                .items
                .iter()
                .any(|i| matches!(i.state, State::Oversized(..)))
    }

    /// How far the whole list is, for the taskbar button; `None` when
    /// nothing is waiting or running.
    pub fn progress(&self) -> Option<f64> {
        if !self.busy() {
            return None;
        }
        let counted = self
            .items
            .iter()
            .filter(|i| !matches!(i.state, State::Cancelled))
            .count()
            .max(1);
        let done: f64 = self
            .items
            .iter()
            .map(|i| match &i.state {
                State::Running(stage) => stage_fraction(stage),
                State::Done { .. }
                | State::Fits(_)
                | State::Failed { .. }
                | State::Oversized(..) => 1.0,
                State::Waiting | State::Cancelled => 0.0,
            })
            .sum();
        Some(done / counted as f64)
    }

    /// `path` is a source that was under its limit: nothing was made of it.
    pub fn left_alone(&self, path: &Path) -> bool {
        let fits = |i: &Item| matches!(i.state, State::Fits(_)) && i.path == path;
        self.items.iter().any(fits)
    }

    pub fn any_failed(&self) -> bool {
        self.items
            .iter()
            .any(|i| matches!(i.state, State::Failed { .. }))
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn cancel_all(&mut self) {
        for item in &mut self.items {
            if matches!(item.state, State::Waiting) {
                item.state = State::Cancelled;
            }
        }
        if let Some(w) = &self.worker {
            w.cancel.cancel();
        }
    }

    /// Waits for the running export to clean up, for when the program exits.
    pub fn shut_down(&mut self) {
        self.cancel_all();
        if let Some(mut w) = self.worker.take()
            && let Some(t) = w.thread.take()
        {
            let _ = t.join();
        }
        for item in &mut self.items {
            if let State::Oversized(o, _) = &item.state {
                export::discard_oversized(o);
            }
        }
    }

    /// Advances the work. Returns what came of the whole batch once it is
    /// finished.
    pub fn poll(
        &mut self,
        tools: &FfTools,
        config: &Config,
        known: Option<&Known>,
        ctx: &egui::Context,
    ) -> Option<Finished> {
        if let Some(w) = &mut self.worker {
            let mut finished = None;
            while let Ok(msg) = w.rx.try_recv() {
                match msg {
                    Msg::Stage(s) => self.items[w.index].state = State::Running(s),
                    other => finished = Some(other),
                }
            }
            if let Some(result) = finished {
                let (index, codec) = (w.index, w.codec);
                if let Some(t) = w.thread.take() {
                    let _ = t.join();
                }
                self.worker = None;
                self.items[index].state = match result {
                    Msg::Exported(Ok(done)) => {
                        if let Some(encoder) = done.failed_encoder {
                            self.failed_encoders.push((codec, encoder));
                        }
                        let size = std::fs::metadata(&done.path).map_or(0, |m| m.len());
                        self.unreported.made.push(done.path.clone());
                        State::Done {
                            path: done.path,
                            size,
                            reencodes: done.fit.map_or(0, |f| f.reencodes),
                            remuxed: None,
                        }
                    }
                    Msg::Exported(Err(f)) if f.cancelled => State::Cancelled,
                    Msg::Exported(Err(f)) => match f.oversized {
                        Some(o) => {
                            let source = std::fs::metadata(&self.items[index].path);
                            oversized_state(o, f.message, source.ok().map(|m| m.len()))
                        }
                        None => State::Failed {
                            message: f.message,
                            log: f.log,
                            needs_encoding: false,
                        },
                    },
                    Msg::Remuxed(Ok(done)) => {
                        self.unreported.made.push(done.path.clone());
                        self.converted.push(Converted {
                            index,
                            source: self.items[index].path.clone(),
                            made: done.path.clone(),
                            warning: done.warning.clone(),
                        });
                        if let Some(w) = done.warning {
                            self.items[index].note = Some(w);
                        }
                        State::Done {
                            path: done.path,
                            size: done.size,
                            reencodes: 0,
                            remuxed: Some(Remuxed {
                                seconds: done.seconds,
                                audio_converted: done.audio_converted,
                            }),
                        }
                    }
                    Msg::Remuxed(Err(f)) if f.cancelled => State::Cancelled,
                    Msg::Remuxed(Err(f)) => State::Failed {
                        message: f.message,
                        log: f.log,
                        needs_encoding: f.needs_encoding,
                    },
                    Msg::Stage(_) => unreachable!("progress is not a result"),
                };
            }
        }
        // A file that fits as it is needs no work: on to the next.
        while self.worker.is_none()
            && let Some(index) = self
                .items
                .iter()
                .position(|i| matches!(i.state, State::Waiting))
        {
            if !self.fits_already(index) {
                self.start(index, tools, config, known, ctx);
            }
        }
        if !self.busy() && self.unreported != Finished::default() {
            return Some(std::mem::take(&mut self.unreported));
        }
        None
    }

    /// Under its limit as it is: said so and left alone.
    fn fits_already(&mut self, index: usize) -> bool {
        let item = &mut self.items[index];
        let Kind::Compress { limit_mb } = item.kind else {
            return false;
        };
        // One that cannot be read is told about by the work itself.
        let size = std::fs::metadata(&item.path).ok().filter(|m| m.is_file());
        let Some(size) = size.map(|m| m.len()).filter(|&n| n > 0) else {
            return false;
        };
        if !export::within_limit(size, limit_mb) {
            return false;
        }
        item.state = State::Fits(size);
        self.unreported.fit.push(item.path.clone());
        true
    }

    fn start(
        &mut self,
        index: usize,
        tools: &FfTools,
        config: &Config,
        known: Option<&Known>,
        ctx: &egui::Context,
    ) {
        let item = &mut self.items[index];
        item.state = State::Running(Stage::Preparing);
        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        let (tools, path) = (tools.clone(), item.path.clone());
        let (token, ctx) = (cancel.clone(), ctx.clone());
        // AV1 that nothing here encodes: H.264, the default, rather than a failure.
        let codec = if encoders::codec_available(config.codec, known) {
            config.codec
        } else {
            framecut_core::config::VideoCodec::H264
        };
        let read_failed = |e: anyhow::Error, token: &CancelToken| {
            (tr!("jobs.read_failed", error = e), token.is_cancelled())
        };
        let thread = match item.kind {
            Kind::Remux => {
                let to_aac = config.remux_audio_to_aac;
                std::thread::spawn(move || {
                    let result = probe::probe(&tools, &path, &token)
                        .map_err(|e| {
                            let (message, cancelled) = read_failed(e, &token);
                            remux::Failure {
                                message,
                                log: None,
                                cancelled,
                                needs_encoding: false,
                            }
                        })
                        .and_then(|info| {
                            let progress_ctx = ctx.clone();
                            let progress = tx.clone();
                            remux::run(
                                &tools,
                                &info,
                                to_aac,
                                &framecut_core::config::log_dir(),
                                &token,
                                move |fraction| {
                                    let stage = Stage::Encoding {
                                        fraction,
                                        remaining: None,
                                        pass: Pass::Only,
                                    };
                                    let _ = progress.send(Msg::Stage(stage));
                                    crate::anim::progress_came(&progress_ctx);
                                },
                            )
                        });
                    let _ = tx.send(Msg::Remuxed(result));
                    ctx.request_repaint();
                })
            }
            Kind::Compress { limit_mb } => {
                let dir = output_dir(config, &path);
                let audio_mode = config.audio_mode;
                // The default encoder of the settings: compressing has no panel of its own.
                let encoder = encoders::resolve(config.encoder, codec, known).encoder;
                let tuning = Tuning {
                    fit: true,
                    ..Tuning::for_encoder(config.gpu_quality, known, codec, encoder)
                };
                let fallback = config.hw_fallback;
                std::thread::spawn(move || {
                    let result = (|| {
                        let info = probe::probe(&tools, &path, &token).map_err(|e| {
                            let (message, cancelled) = read_failed(e, &token);
                            Failure {
                                message,
                                log: None,
                                cancelled,
                                leftover: None,
                                oversized: None,
                            }
                        })?;
                        let tracks = vec![TrackSetting::default(); info.audio.len()];
                        let job = Job {
                            start: 0.0,
                            end: info.duration,
                            settings: Settings {
                                // The Explorer menu compresses to MP4.
                                format: framecut_core::config::OutputFormat::Mp4,
                                gif: Default::default(),
                                mode: ExportMode::FitSize,
                                codec,
                                precise: Default::default(),
                                encoder,
                                tuning,
                                fallback,
                                audio_mode,
                                tracks,
                                size_limit_mb: limit_mb,
                            },
                            info,
                            dir,
                            log_dir: framecut_core::config::log_dir(),
                            work_dir: std::env::temp_dir(),
                            suffix: export::size_suffix(limit_mb),
                            name: None,
                            copy_to: Vec::new(),
                            replace: Vec::new(),
                        };
                        let progress_ctx = ctx.clone();
                        let progress = tx.clone();
                        export::run(&tools, &job, &token, move |stage| {
                            let _ = progress.send(Msg::Stage(stage));
                            crate::anim::progress_came(&progress_ctx);
                        })
                    })();
                    let _ = tx.send(Msg::Exported(result));
                    ctx.request_repaint();
                })
            }
        };
        self.worker = Some(Worker {
            index,
            codec,
            cancel,
            rx,
            thread: Some(thread),
        });
    }

    /// The list of files with their progress and results.
    pub fn ui(&mut self, ui: &mut Ui, list_height: f32) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut decisions: Vec<(usize, bool)> = Vec::new();
        let mut toggled_log: Option<usize> = None;
        let area = egui::ScrollArea::vertical()
            .max_height(list_height)
            .auto_shrink([false, true]);
        widgets::scroll_area(ui, "compress-jobs", area, theme::SIDE, |ui, _| {
            for (k, item) in self.items.iter().enumerate() {
                if k > 0 {
                    widgets::divider(ui, 4.0);
                }
                let row = match item.kind {
                    Kind::Compress { limit_mb } => tr!(
                        "jobs.row",
                        name = item.name(),
                        limit = export::format_mb(limit_mb)
                    ),
                    Kind::Remux => tr!("jobs.row_remux", name = item.name()),
                };
                ui.horizontal(|ui| {
                    widgets::text_truncated(ui, row, theme::font(theme::SIZE_BODY), TEXT)
                        .on_hover_text(item.path.display().to_string());
                });
                let mb = i18n::size;
                match &item.state {
                    State::Waiting => {
                        widgets::text(
                            ui,
                            t("jobs.waiting"),
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    }
                    State::Running(stage) => {
                        let (fraction, text) = match stage {
                            Stage::Preparing => (0.0, t("jobs.preparing").to_string()),
                            Stage::Encoding { fraction, pass, .. } => (
                                *fraction as f32,
                                match (item.kind, pass) {
                                    (Kind::Remux, _) => t("remux.no_reencoding").into(),
                                    (_, Pass::First) => t("jobs.pass1").into(),
                                    (_, Pass::Second) => t("jobs.pass2").into(),
                                    (_, Pass::Retry(n)) => tr!("jobs.retry", n = n),
                                    (_, Pass::Only) => String::new(),
                                },
                            ),
                            Stage::Finishing => (1.0, t("jobs.finishing").into()),
                            Stage::Copying { fraction, .. } => {
                                (*fraction as f32, t("jobs.copying").into())
                            }
                        };
                        widgets::progress_bar(ui, Some(fraction), ui.available_width());
                        let percent =
                            tr!("unit.percent", value = format!("{:.0}", fraction * 100.0));
                        let text = if text.is_empty() {
                            percent
                        } else {
                            format!("{percent} · {text}")
                        };
                        widgets::tabular_text(ui, text, theme::font(theme::SIZE_CAPTION), MUTED);
                    }
                    State::Done {
                        path,
                        size,
                        reencodes,
                        remuxed,
                    } => {
                        ui.horizontal(|ui| {
                            let r = ui.painter().clone();
                            let (dot, _) =
                                ui.allocate_exact_size(egui::vec2(8.0, 16.0), egui::Sense::hover());
                            widgets::dot(&r, dot.center(), theme::OK);
                            let done = match remuxed {
                                Some(m) => remux_summary(m.seconds, *size),
                                None => tr!("jobs.done", size = mb(*size)),
                            };
                            widgets::text(ui, done, theme::font(theme::SIZE_CAPTION), TEXT);
                            if *reencodes > 0 {
                                widgets::text(
                                    ui,
                                    tr!("jobs.reencoded", times = reencodes),
                                    theme::font(theme::SIZE_CAPTION),
                                    MUTED,
                                );
                            }
                        });
                        if remuxed.is_some_and(|m| m.audio_converted) {
                            widgets::text(
                                ui,
                                t("remux.audio_converted"),
                                theme::font(theme::SIZE_CAPTION),
                                MUTED,
                            );
                        }
                        let show = if remuxed.is_some() {
                            t("remux.reveal")
                        } else {
                            t("jobs.show")
                        };
                        file_links(ui, show, path, &mut actions);
                    }
                    State::Fits(size) => {
                        ui.horizontal(|ui| {
                            let r = ui.painter().clone();
                            let (dot, _) =
                                ui.allocate_exact_size(egui::vec2(8.0, 16.0), egui::Sense::hover());
                            widgets::dot(&r, dot.center(), theme::OK);
                            let fits = tr!("jobs.fits", size = mb(*size));
                            widgets::text(ui, fits, theme::font(theme::SIZE_CAPTION), TEXT);
                        });
                        file_links(ui, t("jobs.show"), &item.path, &mut actions);
                    }
                    State::Failed {
                        message,
                        log,
                        needs_encoding,
                    } => {
                        widgets::text(
                            ui,
                            tr!("common.error", error = message),
                            theme::font(theme::SIZE_CAPTION),
                            TEXT,
                        );
                        ui.horizontal(|ui| {
                            if *needs_encoding
                                && widgets::link_sized(
                                    ui,
                                    t("remux.open_precise"),
                                    theme::SIZE_CAPTION,
                                )
                                .clicked()
                            {
                                actions.push(Action::OpenPrecise(item.path.clone()));
                            }
                            if log.is_some() {
                                let label = if item.log_open.is_some() {
                                    t("export.hide_details")
                                } else {
                                    t("export.details")
                                };
                                if widgets::link_sized(ui, label, theme::SIZE_CAPTION).clicked() {
                                    toggled_log = Some(k);
                                }
                            }
                        });
                        if let Some(tail) = &item.log_open {
                            widgets::log_box(ui, tail, 140.0);
                        }
                    }
                    State::Oversized(o, message) => {
                        widgets::text(ui, message, theme::font(theme::SIZE_CAPTION), TEXT);
                        ui.horizontal(|ui| {
                            if widgets::link_sized(ui, t("export.keep_file"), theme::SIZE_CAPTION)
                                .clicked()
                            {
                                decisions.push((k, true));
                            }
                            if widgets::link_sized(ui, t("common.delete"), theme::SIZE_CAPTION)
                                .clicked()
                            {
                                decisions.push((k, false));
                            }
                            widgets::text(ui, mb(o.size), theme::font(theme::SIZE_CAPTION), MUTED);
                        });
                    }
                    State::Cancelled => {
                        widgets::text(
                            ui,
                            t("jobs.cancelled"),
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    }
                }
                if let Some(note) = &item.note {
                    widgets::text(ui, note, theme::font(theme::SIZE_CAPTION), MUTED);
                }
            }
        });
        if let Some(k) = toggled_log {
            let item = &mut self.items[k];
            item.log_open = match (&item.log_open, &item.state) {
                (Some(_), _) => None,
                (None, State::Failed { log: Some(log), .. }) => Some(widgets::log_tail(log)),
                (None, _) => None,
            };
        }
        for (k, keep) in decisions {
            let State::Oversized(o, _) =
                std::mem::replace(&mut self.items[k].state, State::Cancelled)
            else {
                continue;
            };
            self.items[k].state = if keep {
                match export::keep_oversized(&o, &self.items[k].path) {
                    Ok(export::Delivered { path, .. }) => {
                        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                        State::Done {
                            path,
                            size,
                            reencodes: 0,
                            remuxed: None,
                        }
                    }
                    Err(e) => State::failed(e),
                }
            } else if export::discard_oversized(&o) {
                State::Cancelled
            } else {
                State::failed(tr!("jobs.delete_failed", path = o.tmp.display()))
            };
        }
        // In a row of its own: a right-to-left layout alone takes all the height.
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.busy() {
                    if widgets::button(ui, t("common.cancel"))
                        .on_hover_text(t("jobs.cancel_all"))
                        .clicked()
                    {
                        self.cancel_all();
                    }
                } else {
                    if widgets::button(ui, t("common.close")).clicked() {
                        actions.push(Action::Dismiss);
                    }
                    let done: Vec<PathBuf> = self
                        .items
                        .iter()
                        .filter_map(|i| match &i.state {
                            State::Done { path, .. } => Some(path.clone()),
                            State::Fits(_) => Some(i.path.clone()),
                            _ => None,
                        })
                        .collect();
                    if done.len() > 1 && widgets::button(ui, t("jobs.copy_all")).clicked() {
                        actions.push(Action::Copy(done));
                    }
                }
            })
        });
        actions
    }
}

/// «Показать», «Открыть» and «Копировать» of a file in the list.
fn file_links(ui: &mut Ui, show: &str, path: &Path, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        if widgets::link_sized(ui, show, theme::SIZE_CAPTION).clicked() {
            actions.push(Action::Reveal(path.to_path_buf()));
        }
        if widgets::link_sized(ui, t("common.open"), theme::SIZE_CAPTION).clicked() {
            actions.push(Action::Open(path.to_path_buf()));
        }
        if widgets::link_sized(ui, t("common.copy"), theme::SIZE_CAPTION).clicked() {
            actions.push(Action::Copy(vec![path.to_path_buf()]));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_conversions_is_titled_so() {
        let mut jobs = Jobs::default();
        jobs.add_remux(&[PathBuf::from("a.mkv")]);
        assert!(jobs.only_remux());
        assert_eq!(jobs.title(), t("jobs.title_remux"));
        jobs.add(&[PathBuf::from("b.mp4")], 10.0);
        assert!(!jobs.only_remux());
        assert_eq!(jobs.title(), t("jobs.title"));
        assert!(jobs.busy());
    }

    fn no_tools() -> FfTools {
        FfTools {
            ffmpeg: "no-such-ffmpeg".into(),
            ffprobe: "no-such-ffprobe".into(),
        }
    }

    /// Polls until nothing is left to do.
    fn finish(jobs: &mut Jobs) -> Option<Finished> {
        let ctx = egui::Context::default();
        for _ in 0..1000 {
            let finished = jobs.poll(&no_tools(), &Config::default(), None, &ctx);
            if !jobs.busy() {
                return finished;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("still busy");
    }

    #[test]
    fn a_file_under_the_limit_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mb = 1024 * 1024;
        let file = |name: &str, bytes: usize| {
            let path = dir.path().join(name);
            std::fs::write(&path, vec![7; bytes]).unwrap();
            path
        };
        let (small, exact) = (file("мал.mp4", 3 * mb / 2), file("ровно.mp4", 2 * mb));
        let big = file("велик.mp4", 2 * mb + 1);
        let mut jobs = Jobs::default();
        jobs.add(&[small.clone(), big.clone(), exact.clone()], 2.0);
        let finished = finish(&mut jobs).unwrap();
        assert!(matches!(jobs.items[0].state, State::Fits(n) if n == 3 * mb as u64 / 2));
        assert!(matches!(jobs.items[2].state, State::Fits(n) if n == 2 * mb as u64));
        // Over it by a byte: compressed, which fails here without ffmpeg.
        assert!(matches!(jobs.items[1].state, State::Failed { .. }));
        // Ready to send, but not something the program made.
        assert_eq!(finished.fit, [small.clone(), exact]);
        assert!(finished.made.is_empty());
        assert_eq!(jobs.progress(), None);
        assert_eq!(std::fs::read(&small).unwrap(), vec![7; 3 * mb / 2]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
        // A conversion does not go by the size; a missing file is told about.
        let mut jobs = Jobs::default();
        jobs.add_remux(std::slice::from_ref(&small));
        jobs.add(&[dir.path().join("нет.mp4")], 2.0);
        assert_eq!(finish(&mut jobs), None);
        let failed = |i: &Item| matches!(i.state, State::Failed { .. });
        assert!(jobs.items.iter().all(failed));
    }

    #[test]
    fn a_result_bigger_than_its_source_is_never_kept() {
        let dir = tempfile::tempdir().unwrap();
        let over = |size: u64| {
            let tmp = dir.path().join("result.tmp");
            std::fs::write(&tmp, "x").unwrap();
            Box::new(Oversized {
                tmp,
                size,
                limit_bytes: 10,
                dir: dir.path().to_path_buf(),
                base: "clip_10MB".into(),
                copy_to: Vec::new(),
                failed: Vec::new(),
                order: Vec::new(),
                container: export::Container::Mp4,
                replace: Vec::new(),
            })
        };
        for size in [20, 21] {
            let state = oversized_state(over(size), "too big".into(), Some(20));
            assert!(matches!(state, State::Failed { .. }), "{size}");
            assert!(!dir.path().join("result.tmp").exists(), "{size}");
        }
        // Smaller than the source, though over the limit: the user decides.
        let state = oversized_state(over(19), "too big".into(), Some(20));
        assert!(matches!(state, State::Oversized(..)));
        assert!(dir.path().join("result.tmp").exists());
    }

    #[test]
    fn a_conversion_reads_as_its_summary() {
        let text = i18n::scoped(i18n::Lang::Ru, || remux_summary(2.1, 1_932_735_283));
        assert_eq!(text, "Без перекодирования · 2,1 с · 1,8 ГБ");
        let text = i18n::scoped(i18n::Lang::En, || remux_summary(2.1, 1_932_735_283));
        assert_eq!(text, "No re-encoding · 2.1 s · 1.8 GB");
    }
}
