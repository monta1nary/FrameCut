//! Opening files: from the command line, the dialog, the queue of the compact
//! window, and the files next to the open one.

use super::*;

/// A file chosen and being probed.
pub(super) struct Opening {
    pub(super) path: PathBuf,
    /// The answer with the number of the file it is about (see
    /// [`probecache::Openings`]): one about another file is dropped.
    pub(super) rx: mpsc::Receiver<(u64, anyhow::Result<MediaInfo>)>,
    /// When it was chosen: the performance log counts from here.
    pub(super) requested: Instant,
    /// Its version on disk, to keep ffprobe's answer for this run.
    pub(super) key: Option<probecache::FileKey>,
}

impl App {
    /// What a launch asked for: the first one's command line, or a later one's.
    pub(super) fn handle_command(&mut self, ctx: &egui::Context, command: Command) {
        trace!("ui: command {command:?}");
        match command {
            Command::Focus => {}
            Command::Open(paths) => {
                self.set_mode(ctx, Mode::Full);
                self.take_files(ctx, paths, true);
            }
            Command::Quick(paths) => {
                if self.mode == Mode::Jobs {
                    self.set_mode(ctx, Mode::Compact);
                }
                // In the editor a file opens at once, as when dropped; in the
                // compact window the one being cut is finished first.
                let now = self.mode == Mode::Full || !self.has_file();
                self.take_files(ctx, paths, now);
            }
            Command::Compress { limit_mb, paths } => {
                self.jobs.add(&paths, limit_mb);
                self.jobs_hidden = false;
                self.jobs_close_at = None;
            }
            Command::Remux(paths) => self.convert_to_mp4(&paths),
        }
        self.bring_up(ctx);
    }

    /// «Конвертировать в MP4»: into the background list, which shows over
    /// the editor (or alone, when started from Explorer).
    pub(super) fn convert_to_mp4(&mut self, paths: &[PathBuf]) {
        self.jobs.add_remux(paths);
        self.jobs_hidden = false;
        self.jobs_folded = false;
        self.jobs_close_at = None;
    }

    pub(super) fn has_file(&self) -> bool {
        self.doc.is_some() || self.opening.is_some()
    }

    /// Opens the first file (when allowed) and queues the rest.
    pub(super) fn take_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, open_now: bool) {
        let mut paths = paths.into_iter();
        if open_now
            && self.can_open()
            && self.tools.is_ok()
            && let Some(first) = paths.next()
        {
            self.open(ctx, first);
        }
        self.queue.extend(paths);
    }

    pub(super) fn open_next_in_queue(&mut self, ctx: &egui::Context) -> bool {
        match self.queue.pop_front() {
            Some(next) => {
                self.open(ctx, next);
                true
            }
            None => false,
        }
    }

    /// Opens `path`: ffprobe in the background (or its answer from earlier
    /// in this run), the window goes on. A file chosen before that is still
    /// being probed is given up, its ffprobe ended.
    pub(super) fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.can_open() {
            // The export's result is about the open file.
            if matches!(self.export, ExportState::Running { .. }) {
                self.notice = Some((t("result.wait").into(), true, Instant::now()));
            }
            return;
        }
        // Being renamed or removed: it is not read meanwhile.
        if self
            .file_work
            .as_ref()
            .is_some_and(|w| trash::same_written(w.path(), &path))
        {
            return;
        }
        let Ok(tools) = &self.tools else { return };
        let requested = Instant::now();
        crate::perf::log(format_args!("open: open_requested {}", path.display()));
        self.error = None;
        let (generation, cancel) = self.openings.next();
        let (tx, rx) = mpsc::channel();
        let key = probecache::FileKey::of(&path);
        if let Some(info) = key.as_ref().and_then(|k| self.probed.get(k)) {
            crate::perf::log("open: probe_done in 0 ms (mode: memory, cache_hits 1)");
            let _ = tx.send((generation, Ok(info.clone())));
            ctx.request_repaint();
        } else {
            let (tools, p, ctx2) = (tools.clone(), path.clone(), ctx.clone());
            std::thread::spawn(move || {
                crate::perf::log("open: probe_started");
                let started = Instant::now();
                let result = probe::probe(&tools, &p, &cancel);
                if cancel.is_cancelled() {
                    crate::perf::log("open: probe cancelled, another file was chosen");
                    return;
                }
                crate::perf::log(format_args!(
                    "open: probe_done in {:.0} ms (mode: {}, cache_misses 1)",
                    started.elapsed().as_secs_f64() * 1000.0,
                    match &result {
                        Ok(info) if info.duration_from_packets =>
                            "streams+format, length from packets",
                        Ok(_) => "streams+format",
                        Err(_) => "failed",
                    }
                ));
                let _ = tx.send((generation, result));
                ctx2.request_repaint();
            });
        }
        self.opening = Some(Opening {
            path,
            rx,
            requested,
            key,
        });
    }

    pub(super) fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(t("open.dialog_title"))
            .add_filter(t("open.filter_video"), &browse::VIDEO_EXTENSIONS)
            .add_filter(t("open.filter_all"), &["*"]);
        let start = if self.config.open_last_folder {
            self.config.open_dir.clone()
        } else {
            browse::default_dir()
        };
        if let Some(dir) = start.filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(ctx, path);
        }
    }

    pub(super) fn poll_opening(&mut self, ctx: &egui::Context) {
        let Some(opening) = &self.opening else {
            return;
        };
        let (generation, result) = match opening.rx.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.opening = None;
                return;
            }
        };
        let Some(Opening {
            path,
            requested,
            key,
            ..
        }) = self.opening.take()
        else {
            return;
        };
        if !self.openings.is_current(generation) {
            return;
        }
        self.openings.settle();
        if let (Some(key), Ok(info)) = (key, &result) {
            self.probed.insert(key, info.clone());
        }
        let result = result.map_err(|e| e.to_string());
        let (Ok(_), Ok(info)) = (&self.tools, &result) else {
            // ffprobe's own words say the most: an unfinished MP4, a codec it
            // does not know.
            let reason = match (&self.tools, &result) {
                (Err(_), _) => t("open.no_ffmpeg").to_string(),
                (Ok(_), Err(e)) if !e.trim().is_empty() => e.clone(),
                _ => t("open.unreadable").to_string(),
            };
            framecut_core::applog::warn(format_args!(
                "could not open {}: {reason}",
                path.display()
            ));
            self.error = Some(tr!("open.failed", path = path.display(), reason = reason));
            return;
        };
        let info = info.clone();
        if info.duration_from_packets {
            self.notice = Some((t("probe.duration_guessed").into(), false, Instant::now()));
        }
        trace!("ui: file probed: {}", path.display());
        self.player.stop();
        // The file left behind is found as it was when it is opened again.
        if let Some(doc) = &self.doc {
            self.kept.insert(doc.media.info.path.clone(), Kept::of(doc));
        }
        self.config
            .remember_recent(config::RecentFile::of(&path, info.duration));
        self.recent_missing = None;
        self.config.open_dir = path.parent().map(Path::to_path_buf);
        if let Some(folder) = path.parent()
            && self.browser.dir() != Some(folder)
        {
            self.browser.go(Some(folder.to_path_buf()));
        }
        let duration = info.duration;
        let tracks = vec![TrackSetting::default(); info.audio.len()];
        // A file is open: the first-start hint has done its job for this run.
        self.onboarding_hidden = true;
        self.forget_outcome();
        let Ok(tools) = &self.tools else { return };
        self.doc = Some(Doc {
            media: Media::new(tools, info, ctx, cache_limit(&self.config), requested),
            tracks,
            cursor: 0.0,
            sel: (0.0, duration),
            history: history::History::new((0.0, duration)),
            timeline: Timeline::new(duration),
            override_time: None,
            scrubbing: false,
            texture: None,
            shown: None,
            requested: None,
            pictures: VecDeque::new(),
            still_size: (0, 0),
            size_wanted: None,
            settled: player::Settle::default(),
            play_to: PlayTo::CutEnd,
            reverse: None,
            resume: None,
            rest: (-1, Instant::now()),
            quality: self.config.preview_quality,
            auto: preview::AutoQuality::default(),
        });
        // Opened before in this run: the cut with its changes, the playhead
        // and the tracks as they were left.
        if let Some(doc) = &mut self.doc
            && let Some(kept) = self
                .kept
                .get(&path)
                .and_then(|k| k.fitted(duration, doc.tracks.len()))
        {
            doc.cursor = kept.cursor;
            doc.sel = kept.sel;
            doc.tracks = kept.tracks;
            doc.history = kept.history;
            doc.timeline.follow(doc.cursor);
        }
        self.read_siblings_later(ctx);
        // Every file starts at 1×.
        self.speed = 1.0;
        self.shuttle = None;
        self.player.set_speed(1.0);
    }

    /// Reads the open file's folder for «Предыдущий/Следующий файл».
    pub(super) fn read_siblings(&mut self) {
        self.siblings_order = self.config.file_order;
        self.siblings = self
            .doc
            .as_ref()
            .and_then(|d| d.media.info.path.parent().map(Path::to_path_buf))
            .map(|dir| framecut_core::siblings::list(&dir, self.config.file_order))
            .unwrap_or_default();
    }

    /// [`Self::read_siblings`] in the background: opening a file does not
    /// wait for its folder to be read.
    pub(super) fn read_siblings_later(&mut self, ctx: &egui::Context) {
        self.siblings_order = self.config.file_order;
        let Some(dir) = self
            .doc
            .as_ref()
            .and_then(|d| d.media.info.path.parent().map(Path::to_path_buf))
        else {
            self.siblings.clear();
            self.siblings_rx = None;
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (order, ctx) = (self.config.file_order, ctx.clone());
        let _ = std::thread::Builder::new()
            .name("siblings".into())
            .spawn(move || {
                let _ = tx.send(framecut_core::siblings::list(&dir, order));
                ctx.request_repaint();
            });
        self.siblings_rx = Some(rx);
    }

    /// Takes the folder read by [`Self::read_siblings_later`] once it is there.
    pub(super) fn poll_siblings(&mut self) {
        let Some(rx) = &self.siblings_rx else { return };
        match rx.try_recv() {
            Ok(list) => {
                self.siblings = list;
                self.siblings_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.siblings_rx = None,
        }
    }

    /// The videos before and after the open one in its folder, as last read.
    pub(super) fn neighbours(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        match &self.doc {
            Some(doc) if self.opening.is_none() => {
                framecut_core::siblings::around(&self.siblings, &doc.media.info.path)
            }
            _ => (None, None),
        }
    }

    /// Opens the video before (or after) this one: the folder is read again
    /// first, so files added or removed meanwhile count.
    pub(super) fn switch_file(&mut self, ctx: &egui::Context, forward: bool) {
        if self.opening.is_some() {
            return;
        }
        self.siblings_rx = None;
        self.read_siblings();
        let (before, after) = self.neighbours();
        if let Some(path) = if forward { after } else { before } {
            trace!("ui: switching to {}", path.display());
            self.open(ctx, path);
        }
    }
}
