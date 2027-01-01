//! Keys and what is dropped on the window.

use super::*;

/// What is being dragged over the window, if anything: `Some(true)` for
/// a video (or a row of the file list), `Some(false)` for any other file.
pub(super) fn dragged_over(ctx: &egui::Context) -> Option<bool> {
    if egui::DragAndDrop::has_payload_of_type::<DraggedVideo>(ctx) {
        return Some(true);
    }
    ctx.input(|i| {
        let files = &i.raw.hovered_files;
        // No path known (not every system tells): taken for a video.
        (!files.is_empty()).then(|| {
            files
                .iter()
                .any(|f| f.path.as_deref().is_none_or(browse::is_video))
        })
    })
}

impl App {
    /// Whether a shortcut does something now: in this window, with a file. In
    /// the compact window not while exporting (except closing it, which stops
    /// the export); in the full one only what needs the export to be over waits.
    pub(super) fn action_allowed(&self, action: Action) -> bool {
        let idle = matches!(self.export, ExportState::Idle);
        let doc = self.doc.is_some();
        match action {
            // Behind a card of the update nothing is pressed.
            _ if self.updater.wants_card() || self.updater.notes_up => false,
            // Nor behind a question about a file of the list or before an export.
            _ if self.list_asks() || self.export_asks() => false,
            Action::CompactClose => self.mode == Mode::Compact,
            Action::CompactSave => self.mode == Mode::Compact && idle && doc,
            _ if self.mode == Mode::Jobs => false,
            _ if !idle && self.mode == Mode::Compact => false,
            Action::Export if !self.can_start_export() => false,
            Action::OpenFile | Action::PrevFile | Action::NextFile if !self.can_open() => false,
            Action::OpenSettings => self.mode == Mode::Full,
            // Behind the settings window nothing else is pressed.
            _ if self.settings_open => false,
            Action::TogglePanels => self.mode == Mode::Full,
            Action::OpenFile => self.tools.is_ok(),
            _ => doc,
        }
    }

    /// Every shortcut goes through here. None works while a new one is being
    /// recorded or while a text field has the keyboard.
    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        // A segmented switch with the keyboard keeps only ← and → for itself.
        let tabs = widgets::tabs_have_focus(ctx);
        if self.recording.is_some()
            || self.mode == Mode::Jobs
            || (ctx.egui_wants_keyboard_input() && !tabs)
        {
            return;
        }
        let binds = &self.config.keybinds;
        let for_tabs = |a: Action| tabs && binds.get(a).is_some_and(keys::is_plain_arrow);
        let can_undo = self.can_undo(ctx);
        let presses = keys::take(ctx, binds, |a| {
            self.action_allowed(a) && !for_tabs(a) && (can_undo || !a.is_undo())
        });
        for press in presses {
            if press.with_pause {
                // K held with L or J: one frame on or back, repeating while held.
                self.stop_shuttle();
                self.step(if press.action == Action::PlayForward {
                    1
                } else {
                    -1
                });
            } else {
                self.run_action(ctx, press.action);
            }
            // Each press is a step of its own, also two in one frame.
            self.note_cut();
        }
    }

    pub(super) fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        let cursor = self.doc.as_ref().map_or(0.0, |d| d.cursor);
        let sel = self.doc.as_ref().map_or((0.0, 0.0), |d| d.sel);
        match action {
            Action::PlayPause => self.toggle_play(),
            Action::PlayForward => self.shuttle_forward(),
            Action::PlayBackward => self.shuttle_backward(),
            Action::Pause => self.pause_shuttle(),
            Action::FileInfo => self.info_open = !self.info_open,
            Action::PrevFile => self.switch_file(ctx, false),
            Action::NextFile => self.switch_file(ctx, true),
            Action::PrevFrame => self.step(-self.frame_step()),
            Action::NextFrame => self.step(self.frame_step()),
            Action::JumpBack => self.seek(cursor - self.config.jump_seconds),
            Action::JumpForward => self.seek(cursor + self.config.jump_seconds),
            Action::SetStart => self.set_in(),
            Action::SetEnd => self.set_out(),
            Action::Undo => self.undo_cut(false),
            Action::Redo | Action::RedoOther => self.undo_cut(true),
            Action::GoToStart => self.seek(sel.0),
            Action::GoToEnd => self.seek(sel.1),
            Action::Loop => self.config.loop_playback = !self.config.loop_playback,
            Action::Export => self.start_export(ctx),
            Action::OpenFile => self.open_dialog(ctx),
            Action::TogglePanels => self.config.show_panels = !self.config.show_panels,
            Action::OpenSettings => self.settings_open = !self.settings_open,
            Action::MuteGame => self.toggle_track(0),
            Action::MuteMic => self.toggle_track(1),
            Action::CompactSave => {
                if self.done_notice.is_none() && self.compact_can_save() {
                    self.start_export(ctx);
                }
            }
            Action::CompactClose => match &self.export {
                ExportState::Running { .. } => self.escape_export(),
                ExportState::Failed(_) => {}
                ExportState::Idle => self.close_window(ctx),
            },
        }
    }

    /// Switches an audio track off or on, as a click on its name does.
    pub(super) fn toggle_track(&mut self, k: usize) {
        let Some(doc) = &mut self.doc else { return };
        let Some(track) = doc.tracks.get_mut(k) else {
            return;
        };
        track.enabled = !track.enabled;
        let label = doc
            .media
            .info
            .audio
            .get(k)
            .map(|s| s.label(k))
            .unwrap_or_default();
        let state = if track.enabled {
            t("track.on")
        } else {
            t("track.off")
        };
        self.notice = Some((format!("{label}: {state}"), true, Instant::now()));
        self.player.set_gains(&doc.gains());
    }

    /// "Играть или пауза (Пробел)": a hover text with the current shortcut.
    pub(super) fn hint(&self, text: &str, action: Action) -> String {
        keys::hint(text, &self.config.keybinds, action)
    }

    /// While a shortcut is being recorded, the next key press is it.
    pub(super) fn record_keybind(&mut self, ctx: &egui::Context) {
        let Some(action) = self.recording else { return };
        // The shortcut rows are on screen: in their section, or found by the search.
        let shown = self.settings_section() == settings::Section::Keys
            || !self.settings_query.trim().is_empty();
        if !self.settings_open || self.mode != Mode::Full || !shown {
            self.recording = None;
            return;
        }
        let Some(recorded) = keys::record(ctx) else {
            // Only modifiers held: the field shows them, «Shift + …».
            self.recording_held = keys::held(ctx);
            return;
        };
        self.recording = None;
        self.recording_held = None;
        match recorded {
            keys::Recorded::Cancel => {}
            keys::Recorded::Clear => self.config.keybinds.set(action, None),
            keys::Recorded::Bind(bind) => match self.config.keybinds.holder(&bind, action) {
                Some(other) => self.bind_conflict = Some((action, bind, other)),
                None => self.config.keybinds.set(action, Some(bind)),
            },
        }
    }

    /// A file dropped anywhere on the window opens, if it is a video.
    pub(super) fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let Some(path) = dropped.into_iter().next() else {
            return;
        };
        if !browse::is_video(&path) {
            self.notice = Some((
                tr!("open.unsupported", name = file_name(&path)),
                false,
                Instant::now(),
            ));
        } else {
            self.open(ctx, path);
        }
    }

    /// A row of the file panel let go outside the panel opens that video.
    pub(super) fn drop_dragged_row(&mut self, ctx: &egui::Context) {
        browser::paint_drag(ctx);
        if !ctx.input(|i| i.pointer.any_released()) {
            return;
        }
        let outside = ctx
            .pointer_latest_pos()
            .is_some_and(|p| !self.browser_rect.is_some_and(|r| r.contains(p)));
        if let Some(dragged) = egui::DragAndDrop::take_payload::<DraggedVideo>(ctx)
            && outside
            && self.tools.is_ok()
        {
            self.open(ctx, dragged.0.clone());
        }
    }
}
