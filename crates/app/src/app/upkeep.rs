//! What is done now and then: saving the settings, keeping the caches small, the
//! background check for updates, and the notice over the window.

use super::*;

/// «Проверить обновления»: not asked yet, the request on its way, or its answer.
pub(super) enum UpdateCheck {
    Idle,
    Running(mpsc::Receiver<Result<update::Outcome, update::Error>>),
    Done(Result<update::Outcome, update::Error>),
}

/// The background update check, when it is due: one request to GitHub, the
/// same as «Проверить обновления» sends. `None` when switched off, not due
/// or no repository is set.
pub(super) fn background_update_check(
    ctx: &egui::Context,
    config: &Config,
) -> Option<mpsc::Receiver<Result<update::Outcome, update::Error>>> {
    if !update::due(
        config.check_updates,
        config.update_checked,
        update::now_secs(),
    ) {
        return None;
    }
    let repository = update::repository()?;
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    process::spawn_background("update check", move || {
        let _ = tx.send(update::check(&repository, env!("CARGO_PKG_VERSION")));
        ctx.request_repaint();
    });
    Some(rx)
}

/// Settings are written once they have not changed for this long.
pub(super) const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(400);

/// Bytes the disk cache may take, from Settings → General → Data.
pub(super) fn cache_limit(config: &Config) -> u64 {
    config.cache_limit_mb as u64 * 1024 * 1024
}

impl App {
    /// Switches the interface to `lang` at once and keeps the choice. Explorer's
    /// menu, when it opens this copy, is written again in the new language;
    /// the least window sizes are measured anew on the next frame (their
    /// content names the language).
    pub(crate) fn set_language(&mut self, lang: i18n::Lang) {
        if self.config.language == Some(lang) && i18n::current() == lang {
            return;
        }
        i18n::set(lang);
        self.config.language = Some(lang);
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let ours =
            shellmenu::registered_exe(shellmenu::CLASSES).is_some_and(|t| same_program(&t, &exe));
        if ours
            && let Err(e) =
                shellmenu::register(shellmenu::CLASSES, &exe, &config::menu_sizes(&self.config))
        {
            self.notice = Some((e, false, Instant::now()));
        }
        self.look_up_shell_menu(&exe);
    }

    /// The background check's answer: a newer release is remembered for the
    /// link in the bottom row; failures go to the journal only.
    pub(super) fn poll_auto_update(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.auto_update else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.auto_update = None;
                return;
            }
        };
        self.auto_update = None;
        match result {
            Ok(outcome) => {
                applog::info(format_args!(
                    "update check: latest release {}",
                    outcome.release().version
                ));
                self.note_check(outcome, ctx);
            }
            // Offline, rate limited: quietly, and again at the next start.
            Err(e) => applog::warn(format_args!("update check failed: {e}")),
        }
    }

    pub(super) fn show_notice(&mut self, ctx: &egui::Context) {
        let Some((text, ok, at)) = &self.notice else {
            return;
        };
        let at = *at;
        let lasts = if *ok { 4.0 } else { 8.0 };
        if at.elapsed().as_secs_f64() > lasts {
            self.notice = None;
            return;
        }
        // A problem stays longer and says so; good news is plain.
        let text = if *ok {
            text.clone()
        } else {
            tr!("common.error", error = text)
        };
        let key = egui::Id::unique("notice");
        let shown = egui::Area::new(key)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 52.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::SIDE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .corner_radius(theme::R)
                    .inner_margin(egui::Margin::symmetric(
                        theme::PAD_CARD as i8,
                        theme::GAP as i8,
                    ))
                    .show(ui, |ui| {
                        ui.set_max_width(640.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .font(theme::font(theme::SIZE_BODY))
                                    .color(TEXT),
                            )
                            .selectable(false),
                        );
                    })
            });
        anim::layer(ctx, key, shown.response.layer_id, false);
        if shown.response.clicked() {
            self.notice = None;
        }
        // Woken to take it away, not before.
        ctx.request_repaint_after(
            std::time::Duration::from_secs_f64(lasts).saturating_sub(at.elapsed()),
        );
    }

    /// What the settings window keeps going around it: the Explorer menu in
    /// step with the «Сжать до» sizes, the menu's state and the update check.
    pub(super) fn settings_upkeep(&mut self, ctx: &egui::Context, sizes_before: &[f64]) {
        let exe = std::env::current_exe();
        if config::menu_sizes(&self.config) != sizes_before
            && self.shell_state == Some(shellmenu::State::Current)
        {
            self.menu_dirty = true;
        }
        // The menu shows the sizes: keep it in step, once the value is set.
        if self.menu_dirty
            && !ctx.input(|i| i.pointer.any_down())
            && let Ok(exe) = &exe
        {
            self.menu_dirty = false;
            let _ = shellmenu::register(shellmenu::CLASSES, exe, &config::menu_sizes(&self.config));
            self.shell_state = None;
        }
        if self.shell_state.is_none()
            && let Ok(exe) = &exe
        {
            self.look_up_shell_menu(exe);
        }
    }

    /// What the program's caches take on disk (looked up once per opening of the settings).
    /// What the disk cache takes; `None` while it is being counted.
    pub(super) fn cache_bytes(&mut self, ctx: &egui::Context) -> Option<u64> {
        if self.cache_clearing.is_some() {
            return None;
        }
        let used = self.cache_used.get_or_insert_with(|| {
            let slot = Arc::new(OnceLock::new());
            let (out, ctx) = (slot.clone(), ctx.clone());
            process::spawn_background("cache size", move || {
                let _ = out.set(crate::cache_root().map_or(0, |root| cache::total(&root)));
                ctx.request_repaint();
            });
            slot
        });
        used.get().copied()
    }

    /// Empties the disk cache but for the open video's folder; it is all made
    /// again when needed.
    pub(super) fn clear_caches(&mut self, ctx: &egui::Context) {
        let Some(root) = crate::cache_root() else {
            return;
        };
        self.list_thumbs.forget();
        let keep = self.doc.as_ref().and_then(|d| d.media.cache_dir.clone());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        process::spawn_background("cache clear", move || {
            let _ = tx.send(cache::clear(&root, keep.as_deref()));
            ctx.request_repaint();
        });
        self.cache_clearing = Some(rx);
    }

    /// The end of «Очистить», and a new limit from the settings.
    pub(super) fn cache_upkeep(&mut self) {
        if let Some(rx) = &self.cache_clearing {
            match rx.try_recv() {
                Ok(freed) => {
                    self.cache_clearing = None;
                    self.cache_used = None;
                    self.notice = Some((
                        tr!("set.cache_cleared", size = size_text(freed)),
                        true,
                        Instant::now(),
                    ));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cache_clearing = None;
                    self.notice =
                        Some((tr!("set.cache_failed", error = "?"), false, Instant::now()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.config.cache_limit_mb != self.cache_limit_applied {
            self.cache_limit_applied = self.config.cache_limit_mb;
            let limit = cache_limit(&self.config);
            self.list_thumbs.set_limit(limit);
            if let Some(root) = crate::cache_root() {
                let keep = self.doc.as_ref().and_then(|d| d.media.cache_dir.clone());
                process::spawn_background("cache limit", move || {
                    cache::enforce_limit(&root, limit, keep.as_deref());
                });
            }
            self.cache_used = None;
        }
    }

    /// The window or a panel is being resized: no new thumbnails yet. Wakes
    /// up when they may be asked for.
    pub(super) fn thumbs_held(&self, ctx: &egui::Context) -> bool {
        if self.splitting {
            return true;
        }
        match self.resized_at.map(|t| t.elapsed()) {
            Some(since) if since < RESIZE_SETTLE => {
                ctx.request_repaint_after(RESIZE_SETTLE - since);
                true
            }
            _ => false,
        }
    }

    /// Writes the settings once they settle: a slider dragged or a name
    /// typed is one write, not one per frame.
    pub(super) fn save_config(&mut self, ctx: &egui::Context) {
        if self.config == self.saved_config {
            self.config_pending = None;
            return;
        }
        let since = match &self.config_pending {
            Some((pending, at)) if *pending == self.config => at.elapsed(),
            _ => {
                self.config_pending = Some((self.config.clone(), Instant::now()));
                std::time::Duration::ZERO
            }
        };
        if since < SAVE_AFTER {
            ctx.request_repaint_after(SAVE_AFTER - since);
            return;
        }
        self.write_config();
    }

    /// Writes the settings now, if they changed.
    pub(super) fn write_config(&mut self) {
        if self.config == self.saved_config {
            return;
        }
        if let Some(path) = &self.config_path {
            let _ = self.config.save(path);
        }
        self.saved_config = self.config.clone();
        self.config_pending = None;
    }
}
