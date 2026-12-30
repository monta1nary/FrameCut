//! The window of the files being compressed.

use super::*;

/// The compressing list cannot get smaller than this.
pub(super) const JOBS_MIN: [f32; 2] = [360.0, 160.0];

impl App {
    pub(super) fn handle_job_actions(&mut self, ctx: &egui::Context, actions: Vec<jobs::Action>) {
        for action in actions {
            match action {
                jobs::Action::Reveal(p) => {
                    let _ = process::reveal_in_file_manager(&p);
                }
                jobs::Action::Open(p) => {
                    let _ = process::open_with_default_app(&p);
                }
                jobs::Action::Copy(paths) => self.copy_files_to_clipboard(ctx, paths),
                jobs::Action::OpenPrecise(path) => {
                    self.set_mode(ctx, Mode::Full);
                    self.set_export_mode(ExportMode::Precise);
                    self.open(ctx, path);
                }
                jobs::Action::Dismiss => {
                    if self.mode == Mode::Jobs {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    } else {
                        self.jobs = Jobs::default();
                    }
                }
            }
        }
    }

    /// The compressing list over the editor.
    pub(super) fn jobs_window(&mut self, ctx: &egui::Context) {
        if self.jobs.is_empty() || self.jobs_hidden {
            return;
        }
        let mut actions = Vec::new();
        let mut open = true;
        let shown = egui::Window::new(self.jobs.title())
            .title_bar(false)
            .fade_in(false)
            .fade_out(false)
            // Top right, clear of the timeline and the save button.
            .anchor(
                egui::Align2::RIGHT_TOP,
                [
                    -16.0,
                    if self.mode == Mode::Compact {
                        48.0
                    } else {
                        56.0
                    },
                ],
            )
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.set_width(380.0 - 2.0 * f32::from(ui.style().spacing.window_margin.left));
                open = !widgets::window_header(ui, self.jobs.title(), Some(&mut self.jobs_folded));
                let jobs = &mut self.jobs;
                if let Some(a) =
                    anim::reveal(ui, egui::Id::unique("jobs-list"), !self.jobs_folded, |ui| {
                        jobs.ui(ui, 220.0)
                    })
                {
                    actions = a;
                }
            });
        if let Some(shown) = shown {
            anim::layer(
                ctx,
                egui::Id::unique("jobs-window"),
                shown.response.layer_id,
                false,
            );
        }
        if !open {
            // Hidden only; the work goes on and the list comes back with new files.
            self.jobs_hidden = true;
        }
        self.handle_job_actions(ctx, actions);
    }

    /// The whole window when only compressing.
    pub(super) fn jobs_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.jobs.is_empty() {
            widgets::text(ui, t("jobs.none"), theme::font(theme::SIZE_BODY), MUTED);
            return;
        }
        if let Some(at) = self.jobs_close_at {
            let left = at.saturating_duration_since(Instant::now());
            ui.horizontal(|ui| {
                widgets::text(
                    ui,
                    tr!("jobs.closing_in", seconds = left.as_secs() + 1),
                    theme::font(theme::SIZE_BODY),
                    TEXT,
                );
                if widgets::link(ui, t("jobs.keep_open")).clicked() {
                    self.jobs_close_at = None;
                }
            });
        }
        let actions = self.jobs.ui(ui, ui.available_height() - 36.0);
        self.handle_job_actions(&ctx, actions);
    }

    /// Moves the compressing on, and closes its window once everything is done.
    pub(super) fn poll_jobs(&mut self, ctx: &egui::Context) {
        let Ok(tools) = self.tools.clone() else {
            if self.jobs.busy() {
                self.jobs.cancel_all();
                self.notice = Some((t("jobs.no_ffmpeg").into(), false, Instant::now()));
            }
            return;
        };
        let known = lock(&self.encoders).clone();
        let was_busy = self.jobs.busy();
        let finished = self.jobs.poll(&tools, &self.config, known.as_ref(), ctx);
        // Every file failed: nothing to put on the clipboard, but it is told.
        if was_busy && !self.jobs.busy() && finished.is_none() && self.jobs.any_failed() {
            self.tell_finished(ctx, &[], Some(t("jobs.some_failed")));
        }
        for (codec, encoder) in std::mem::take(&mut self.jobs.failed_encoders) {
            self.remember_failed_encoder(codec, encoder);
        }
        // «Убрать MKV после конвертации»: the same conditions and question.
        for c in std::mem::take(&mut self.jobs.converted) {
            let results = [c.made.clone()];
            let made_lately = self.config.recent_outputs.clone();
            let check = trash::Check {
                enabled: self.config.trash_source_after_remux,
                source: &c.source,
                results: &results,
                all_folders: true,
                duration_ok: c.warning.is_none(),
                made_lately: &made_lately,
            };
            self.config.remember_output(&c.made);
            self.dispose_source(check, dialog::TrashFrom::Job(c.index));
        }
        if let Some(finished) = finished {
            for made in &finished.made {
                self.config.remember_output(made);
            }
            let failed = self
                .jobs
                .any_failed()
                .then(|| t("jobs.some_failed").to_string());
            // A file that fitted as it was is as ready to send as the made ones.
            let ready = [finished.made, finished.fit].concat();
            self.tell_finished(ctx, &ready, failed.as_deref());
            if self.config.auto_copy_to_clipboard {
                self.copy_files_to_clipboard(ctx, ready);
            }
        }
        if self.mode == Mode::Jobs
            && !self.jobs.is_empty()
            && !self.jobs.needs_window()
            && !self.jobs.any_failed()
            && self.trash_asks.is_empty()
        {
            if self.jobs_close_at.is_none() {
                let lasts =
                    std::time::Duration::from_secs_f32(self.config.notice_seconds.clamp(1.0, 60.0));
                self.jobs_close_at = Some(Instant::now() + lasts);
            }
            if let Some(at) = self.jobs_close_at {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ctx.request_repaint_after(next_second(left));
            }
        }
    }
}
