//! The window: its mode, title and least size, what it lets go of while it is
//! minimized, and how it closes.

use super::*;

/// After this long minimized without input or work, what can be made again is let go.
pub(super) const IDLE_UNLOAD: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(300)
} else {
    std::time::Duration::from_secs(5 * 60)
};

/// A thread that wakes the window once, some time ([`IDLE_UNLOAD`]) after the
/// last input (or since it was minimized), so that it can let go of what it
/// holds. The window itself asks for no frames while idle; the thread sleeps
/// until then, and after waking it until the window is used again.
pub(super) struct IdleTimer {
    pub(super) shared: Arc<(Mutex<LastUse>, std::sync::Condvar)>,
}

pub(super) struct LastUse {
    pub(super) at: Instant,
    /// The window was woken for it.
    pub(super) woken: bool,
}

impl IdleTimer {
    pub(super) fn start(ctx: &egui::Context, after: std::time::Duration) -> Self {
        let last = LastUse {
            at: Instant::now(),
            woken: false,
        };
        let shared = Arc::new((Mutex::new(last), std::sync::Condvar::new()));
        let (state, ctx) = (Arc::downgrade(&shared), ctx.clone());
        let _ = std::thread::Builder::new()
            .name("idle timer".into())
            .spawn(move || {
                // Ends with the window: the timer is dropped with the app.
                while let Some(shared) = state.upgrade() {
                    let (last, wake) = &*shared;
                    // Held from the look at it to the wait, so that no use of
                    // the window in between is missed.
                    let mut last = lock(last);
                    if last.woken {
                        // Woken already: sleep until the window is used again.
                        let _ = wake.wait_timeout(last, std::time::Duration::from_secs(3600));
                        continue;
                    }
                    let left = after.saturating_sub(last.at.elapsed());
                    if !left.is_zero() {
                        let _ = wake.wait_timeout(last, left);
                        continue;
                    }
                    last.woken = true;
                    drop(last);
                    ctx.request_repaint();
                }
            });
        Self { shared }
    }

    /// Input or work at `at`: the time counts from there.
    pub(super) fn active(&self, at: Instant) {
        let was_woken = {
            let mut last = lock(&self.shared.0);
            last.at = at;
            std::mem::replace(&mut last.woken, false)
        };
        // Otherwise it wakes up by itself in time.
        if was_woken {
            self.shared.1.notify_all();
        }
    }
}

/// «FrameCut», or «FrameCut — Настройки» with the dialog `dialog` open.
pub(super) fn title_with(dialog: Option<&str>) -> String {
    match dialog {
        Some(name) => tr!("window.title_with", app = APP_NAME, name = name),
        None => APP_NAME.to_string(),
    }
}

/// Sizes of the editor's panels while they are dragged.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct PanelSizes {
    pub(super) left_w: f32,
    pub(super) right_w: f32,
    pub(super) bottom_h: f32,
    pub(super) timeline_h: Option<f32>,
}

impl PanelSizes {
    pub(super) fn of(config: &Config) -> Self {
        Self {
            left_w: config.panel_left_w,
            right_w: config.panel_right_w,
            bottom_h: config.bottom_h,
            timeline_h: config.timeline_h,
        }
    }

    /// Widths of both side panels in a window `window_w` wide: what was set,
    /// but narrower when the middle would get less than its minimum, never
    /// under what their content needs. The set widths stay for a wider window.
    pub(super) fn side_widths(&self, window_w: f32, mins: &minimums::Minimums) -> (f32, f32) {
        let (ls, rs) = (mins.left_span(), mins.right_span());
        let (l, r) = (ls.clamp(self.left_w), rs.clamp(self.right_w));
        let room = (window_w - mins.beside(true, true)).max(ls.min + rs.min);
        if l + r <= room {
            return (l, r);
        }
        // Each gives up the same share of what it has above its minimum.
        let (sl, sr) = (l - ls.min, r - rs.min);
        let k = ((l + r - room) / (sl + sr)).min(1.0);
        ((l - sl * k).round(), (r - sr * k).round())
    }

    /// Width of the export panel shown without the left one.
    pub(super) fn right_alone(&self, window_w: f32, mins: &minimums::Minimums) -> f32 {
        let rs = mins.right_span();
        rs.clamp(self.right_w)
            .min((window_w - mins.beside(false, true)).max(rs.min))
            .round()
    }
}

/// Thumbnails are asked for once sizes stop changing for this long.
pub(super) const RESIZE_SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

impl App {
    pub(super) fn bring_up(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// The window's title: «FrameCut», with the dialog that is open
    /// («FrameCut — Настройки»); the jobs window's own in that mode.
    pub(super) fn window_title(&self) -> String {
        if self.mode == Mode::Jobs {
            return self.jobs.window_title().to_string();
        }
        let dialog = if self.settings_open {
            Some(t("settings.title"))
        } else if self.info_open {
            Some(t("info.title"))
        } else {
            None
        };
        title_with(dialog)
    }

    /// Sends the title when it changed (a dialog, the mode, the language).
    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let title = self.window_title();
        if title != self.title_sent {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title_sent = title;
        }
    }

    pub(super) fn set_mode(&mut self, ctx: &egui::Context, mode: Mode) {
        if self.mode == mode {
            return;
        }
        trace!("ui: mode {:?} -> {mode:?}", self.mode);
        self.mode = mode;
        // It belongs to the file list.
        self.rename_ask = None;
        self.size_seen = None;
        self.mode_changed = Some(Instant::now());
        match mode {
            Mode::Full => {
                self.send_min_size(ctx);
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            Mode::Compact => {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                self.send_min_size(ctx);
                let size = egui::Vec2::from(self.config.compact_size).max(self.minimums().compact);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            }
            Mode::Jobs => {
                self.player.stop();
                self.doc = None;
                self.opening = None;
                // A file still being probed is given up.
                let _ = self.openings.next();
                self.queue.clear();
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                self.send_min_size(ctx);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(JOBS_SIZE.into()));
            }
        }
    }

    /// Closes the window, unless files are still being compressed: then only
    /// their list stays.
    pub(super) fn close_window(&mut self, ctx: &egui::Context) {
        self.done_notice = None;
        if !self.held.is_empty() {
            // It is coming up for another launch's files.
            return;
        }
        if self.mode != Mode::Jobs && self.jobs.needs_window() {
            // A minimized window does not take a new size: once it is back.
            if self.hidden {
                self.close_due = true;
            } else {
                self.set_mode(ctx, Mode::Jobs);
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// The taskbar button shows how far the export or the compressing is.
    pub(super) fn taskbar_upkeep(&mut self, ctx: &egui::Context) {
        let progress = match &self.export {
            ExportState::Running { climb, .. } => Some(climb.shown),
            _ => self.jobs.progress(),
        };
        self.taskbar
            .progress(progress.filter(|_| self.config.notify_on_export));
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if let Some(after) = self.taskbar.upkeep(focused) {
            ctx.request_repaint_after(after);
        }
    }

    /// The window's ✕ while files are compressed elsewhere keeps their list open.
    pub(super) fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.mode != Mode::Jobs
            && self.jobs.needs_window()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.hidden {
                // Closed from the taskbar: the list comes up, to say why.
                self.bring_up(ctx);
            }
            self.close_window(ctx);
        }
    }

    /// Keeps the compact window's size for the next time, once it settles.
    /// Least sizes of the window and panels for what is open; until the first
    /// frame has measured them, the old fixed ones.
    pub(super) fn minimums(&self) -> minimums::Minimums {
        self.mins.map_or(
            minimums::Minimums {
                left_w: config::PANEL_LEFT_W.default,
                right_w: config::PANEL_RIGHT_W.default,
                center_w: theme::CENTER_MIN_W,
                bar_w: FULL_MIN[0],
                full: FULL_MIN.into(),
                compact: COMPACT_MIN.into(),
            },
            |(_, m)| m,
        )
    }

    /// Measures what the open file needs (once per kind of file), raises panel
    /// widths saved under it and tells the system the window's least size.
    pub(super) fn update_minimums(&mut self, ctx: &egui::Context) {
        let content = self
            .doc
            .as_ref()
            .map_or_else(minimums::Content::default, |doc| minimums::Content {
                hours: doc.media.info.duration >= 3600.0,
                audio_tracks: doc.media.info.audio.len(),
                lang: i18n::current(),
            });
        if self.mins.is_none_or(|(seen, _)| seen != content) {
            let m = ctx.fonts_mut(|fonts| minimums::Minimums::measure(fonts, content));
            trace!("ui: least sizes {m:?}");
            self.mins = Some((content, m));
            // A width saved narrower than its panel's content now needs grows to it.
            self.config.panel_left_w = self.config.panel_left_w.max(m.left_w);
            self.config.panel_right_w = self.config.panel_right_w.max(m.right_w);
            self.sizes.left_w = self.sizes.left_w.max(m.left_w);
            self.sizes.right_w = self.sizes.right_w.max(m.right_w);
        }
        self.send_min_size(ctx);
    }

    /// The window's least size for its mode, told to the system when it changed.
    pub(super) fn send_min_size(&mut self, ctx: &egui::Context) {
        let m = self.minimums();
        let least = match self.mode {
            Mode::Full => m.full,
            Mode::Compact => m.compact,
            Mode::Jobs => JOBS_MIN.into(),
        };
        if self.min_sent != Some(least) {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(least));
            self.min_sent = Some(least);
            // The system keeps the least size only while the edges are
            // dragged: a window opened smaller (a size saved by an older
            // version) grows to it here.
            let (inner, maximized) = ctx.input(|i| {
                (
                    i.viewport().inner_rect,
                    i.viewport().maximized.unwrap_or(false),
                )
            });
            if let Some(inner) = inner
                && !maximized
                && (inner.width() < least.x || inner.height() < least.y)
            {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(inner.size().max(least)));
            }
        }
    }

    /// After [`IDLE_UNLOAD`] minimized, with no input, no playback and no
    /// export: the decoding prepared ahead (its ffmpeg processes), the
    /// pictures kept in memory and the thumbnails' textures go. A window in
    /// view keeps them, so that Play starts at once. Once it is back, they
    /// are made again: playback is prepared in the background before Play.
    pub(super) fn unload_when_idle(&mut self, ctx: &egui::Context) {
        // A minimized window gets no input: egui still has the events of the
        // last frame shown, which say nothing.
        let input = ctx.input(|i| i.viewport().minimized != Some(true));
        let working = self.player.is_playing()
            || matches!(self.export, ExportState::Running { .. })
            || self.jobs.busy()
            || self.doc.as_ref().is_some_and(|d| d.reverse.is_some());
        if input || working {
            self.last_active = Instant::now();
            self.idle_timer.active(self.last_active);
            if self.unloaded {
                // Back: playback is prepared again from the next frame, in the background.
                self.unloaded = false;
                ctx.request_repaint();
            }
        }
        let idle = self.last_active.elapsed();
        if self.unloaded || idle < IDLE_UNLOAD {
            return;
        }
        trace!(
            "ui: idle for {} s, letting the decoders and pictures go",
            idle.as_secs()
        );
        self.unloaded = true;
        self.player.stop();
        if let Some(doc) = &mut self.doc {
            doc.pictures.clear();
            doc.settled.reset();
            doc.media.thumbs.unload();
        }
        self.list_thumbs.forget();
    }

    /// The window was just minimized: from now on only what must not wait
    /// for it goes on (see [`eframe::App::logic`]).
    pub(super) fn hide(&mut self) {
        trace!("ui: minimized");
        self.hidden = true;
        // Time without a frame counts from here, not from the last input.
        self.last_active = Instant::now();
        self.idle_timer.active(self.last_active);
        // Playing backward shows pictures only: nobody sees them.
        if self.shuttle.is_some_and(|s| !s.forward) {
            self.stop_shuttle();
        }
    }

    /// The window is back: what waited for it.
    pub(super) fn unhide(&mut self, ctx: &egui::Context) {
        trace!("ui: back from minimized");
        self.hidden = false;
        // What was said meanwhile is there to read.
        if let Some((_, _, since)) = &mut self.notice {
            *since = Instant::now();
        }
        if std::mem::take(&mut self.close_due) {
            self.close_window(ctx);
        }
        for command in std::mem::take(&mut self.held) {
            self.handle_command(ctx, command);
        }
    }

    /// Minimized: closes the window when it was to close by itself, as it
    /// does in view.
    pub(super) fn close_hidden(&mut self, ctx: &egui::Context) {
        if let Some((_, until, _)) = &self.done_notice {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.close_window(ctx);
            } else {
                ctx.request_repaint_after(left);
            }
        }
        // The files it stayed for are done; a failed one waits to be read.
        if self.close_due && !self.jobs.needs_window() && !self.jobs.any_failed() {
            self.close_due = false;
            self.close_window(ctx);
        }
    }

    /// Keeps where the window is, for the next start: in the full and the
    /// compact mode each its own place.
    pub(super) fn remember_place(&mut self) {
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(600);
        let Some(hwnd) = self.hwnd else { return };
        if self.mode_changed.is_some_and(|t| t.elapsed() < SETTLE) {
            return;
        }
        let Some((now, maximized, minimized)) = crate::winframe::read(hwnd) else {
            return;
        };
        let slot = match self.mode {
            Mode::Full => &mut self.config.window_full,
            Mode::Compact => &mut self.config.window_compact,
            Mode::Jobs => return,
        };
        let next = crate::winframe::remembered(*slot, now, maximized, minimized);
        if next != *slot {
            *slot = next;
        }
    }

    pub(super) fn remember_compact_size(&mut self, ctx: &egui::Context) {
        if self.mode != Mode::Compact {
            return;
        }
        let (rect, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.inner_rect,
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
            )
        });
        let Some(rect) = rect.filter(|_| !maximized && !minimized) else {
            return;
        };
        let size = [rect.width().round(), rect.height().round()];
        let least = self.minimums().compact;
        if size[0] < least.x.floor()
            || size[1] < least.y.floor()
            || size == self.config.compact_size
        {
            self.size_seen = None;
            return;
        }
        match self.size_seen {
            Some((seen, since)) if seen == size => {
                if since.elapsed() > std::time::Duration::from_millis(700) {
                    self.config.compact_size = size;
                    self.size_seen = None;
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
            _ => {
                self.size_seen = Some((size, Instant::now()));
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
    }

    /// What may move this frame (see [`anim`]). `cpu`: how long the last
    /// frame took; a long run of slow ones turns the transitions off until
    /// the next start, and says so in the log.
    pub(super) fn set_motion(&mut self, ctx: &egui::Context, cpu: Option<f32>) {
        let busy = self.player.is_playing()
            || matches!(self.export, ExportState::Running { .. })
            || self.jobs.busy();
        let (focused, minimized) = ctx.input(|i| {
            (
                i.viewport().focused.unwrap_or(true),
                i.viewport().minimized.unwrap_or(false),
            )
        });
        let mut enabled = self.config.animations && !self.anim_watch.tripped;
        if focused && !self.anim_front {
            self.system_anim = anim::system_allows();
        }
        self.anim_front = focused;
        let mut gate = anim::Gate::of(enabled, focused && !minimized, busy);
        gate.cards &= self.system_anim;
        if gate.ui && self.anim_watch.frame(cpu, ctx.input(|i| i.time)) {
            enabled = false;
            // Seconds since 1970, as the export logs name themselves.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let line = format!(
                "[{stamp}] interface animations off until restart: frames over {:.0} ms for {:.0} s in a row",
                anim::SLOW_FRAME * 1000.0,
                anim::SLOW_FOR
            );
            trace!("ui: {line}");
            let dir = config::log_dir();
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("interface.log"))
            {
                use std::io::Write;
                let _ = writeln!(f, "{line}");
            }
        }
        anim::set_gate(ctx, if enabled { gate } else { anim::Gate::default() });
        // egui's own fades (tooltips, menus) follow the setting.
        if self.egui_anim != Some(enabled) {
            self.egui_anim = Some(enabled);
            let time = if enabled { theme::ANIM_EGUI_S } else { 0.0 };
            ctx.style_mut_of(egui::Theme::Dark, |s| s.animation_time = time);
        }
    }
}
