//! The compact window from the Explorer menu: the picture, a small timeline
//! and «Сохранить».

use eframe::egui::{Align, Layout, Rect, Sense, UiBuilder, pos2, vec2};

use super::view::{frame, mode_tabs};
use super::*;
use crate::icons::{self, Icon};
use crate::theme::{BG, SIDE};

pub(super) const HEADER_H: f32 = 40.0;
/// Play in the header: as big as the transport's, the header's whole height.
pub(super) const COMPACT_PLAY_R: f32 = widgets::PLAY_R;
/// Between the header's transport buttons: tighter than the editor's row.
pub(super) const COMPACT_GAP: f32 = 8.0;
/// «Сохранить» in the bottom row.
pub(super) const SAVE_W: f32 = 138.0;

/// Keys of the language tables: the label and its hover text.
pub(super) const MODES: [(ExportMode, &str, &str); 3] = [
    (ExportMode::Fast, "mode.fast_short", "mode.fast_short_hint"),
    (
        ExportMode::Precise,
        "mode.precise_short",
        "mode.precise_short_hint",
    ),
    (ExportMode::FitSize, "mode.fit_short", "mode.fit_short_hint"),
];

impl App {
    pub(super) fn compact(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let pad = theme::PAD_MINI;
        let status = self.size_status();
        egui::Panel::top("compact-top")
            .exact_size(HEADER_H)
            .frame(frame(BG, pad, 0.0, 0.0))
            .show_separator_line(false)
            .show(ui, |ui| self.compact_header(ui));
        if let Some(status) = &status {
            egui::Panel::bottom("compact-bottom")
                .exact_size(theme::BOTTOM_H_MINI)
                .frame(frame(SIDE, pad, 0.0, 0.0))
                .show_separator_line(false)
                .show(ui, |ui| self.compact_bar(ui, status));
            let look = timeline::Look {
                compact: true,
                keyframes: self.config.show_keyframes,
                fragments: false,
                height: None,
                hold_thumbs: self.thumbs_held(&ctx),
                wave: self.config.wave_mode,
                volume_unit: self.config.volume_unit,
                smooth: self.config.smooth_timeline,
            };
            egui::Panel::bottom("compact-timeline")
                .frame(frame(BG, pad, 10.0, 0.0))
                .show_separator_line(false)
                .resizable(false)
                .show(ui, |ui| {
                    self.timeline_ui(ui, look);
                    self.hint_row(ui, Some(status), true);
                });
        }
        self.update_playback(&ctx);
        self.update_resume(&ctx);
        self.update_reverse(&ctx);
        self.update_still(&ctx);
        self.prepare_playback(&ctx);
        egui::CentralPanel::default()
            .frame(frame(BG, pad, 0.0, 0.0))
            .show(ui, |ui| self.preview(ui));
    }

    /// Play, the time, the selection; on the right the full window and the queue.
    fn compact_header(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let playing = self.player.is_playing();
        let idle = matches!(self.export, ExportState::Idle);
        let mut toggle = false;
        let mut prev = false;
        let mut next_frame = false;
        let mut full = false;
        let mut next = false;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = COMPACT_GAP;
            if let Some(doc) = &self.doc {
                prev = widgets::transport_button(
                    ui,
                    Icon::PrevFrame,
                    icons::STEP_HIT,
                    false,
                    &self.hint(t("view.prev_frame"), Action::PrevFrame),
                )
                .clicked();
                toggle = widgets::play_button(ui, playing, COMPACT_PLAY_R)
                    .on_hover_text(self.hint(t("view.play_pause"), Action::PlayPause))
                    .clicked();
                next_frame = widgets::transport_button(
                    ui,
                    Icon::NextFrame,
                    icons::STEP_HIT,
                    false,
                    &self.hint(t("view.next_frame"), Action::NextFrame),
                )
                .clicked();
                ui.add_space(theme::GAP_ROW);
                widgets::tabular_text(
                    ui,
                    timecode(doc.cursor),
                    theme::light(theme::SIZE_TIMECODE),
                    TEXT,
                );
                widgets::tabular_text(
                    ui,
                    format!("/ {}", timecode(doc.media.info.duration)),
                    theme::font(theme::SIZE_CAPTION),
                    MUTED,
                );
            } else if let Some(opening) = &self.opening {
                let name = opening
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                widgets::text_truncated(
                    ui,
                    tr!("view.opening", name = name),
                    theme::font(theme::SIZE_BODY),
                    MUTED,
                );
            } else if let Err(missing) = &self.tools {
                widgets::text(
                    ui,
                    tr!("tools.missing", names = missing.join(", ")),
                    theme::font(theme::SIZE_BODY),
                    TEXT,
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP_BLOCK;
                full = ui
                    .add_enabled_ui(idle, |ui| widgets::link(ui, t("compact.full")))
                    .inner
                    .on_hover_text(t("compact.full_hint"))
                    .clicked();
                if !self.queue.is_empty() {
                    next = ui
                        .add_enabled_ui(idle, |ui| {
                            widgets::link(ui, &tr!("compact.next", count = self.queue.len()))
                        })
                        .inner
                        .on_hover_text(
                            self.queue
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect::<Vec<_>>()
                                .join("\n"),
                        )
                        .clicked();
                }
                if let Some(doc) = &self.doc {
                    let status = lock(&doc.media.status).clone();
                    if !status.is_empty() {
                        widgets::text(ui, &status, theme::font(theme::SIZE_CAPTION), MUTED);
                    }
                    // Short of room, without the number of frames: for every
                    // cut of this file alike.
                    let info = &doc.media.info;
                    let [full, _] = chosen_widths(ui, info.duration, info.video.frame_duration());
                    let frames = full <= ui.available_width();
                    let text = chosen_text(doc.sel.1 - doc.sel.0, frames);
                    widgets::tabular_text(ui, text, theme::font(theme::SIZE_BODY), MUTED);
                }
            });
        });
        if prev {
            self.step(-self.frame_step());
        }
        if toggle {
            self.toggle_play();
        }
        if next_frame {
            self.step(self.frame_step());
        }
        if next {
            self.open_next_in_queue(&ctx);
        }
        if full {
            self.set_mode(&ctx, Mode::Full);
        }
    }

    /// Mode tabs, the size and «Отмена» / «Сохранить».
    fn compact_bar(&mut self, ui: &mut Ui, status: &SizeStatus) {
        let full = ui.max_rect().expand2(vec2(theme::PAD_MINI, 0.0));
        theme::hline(ui.painter(), full.x_range(), full.top(), theme::LINE);
        let mut mode = self.config.mode;
        let can_save = self.compact_can_save();
        let row = ui.max_rect();
        // Right: «Сохранить» and «Отмена» left of it.
        let save_rect = Rect::from_min_size(
            pos2(
                row.right() - SAVE_W,
                row.center().y - widgets::BUTTON_H / 2.0,
            ),
            vec2(SAVE_W, widgets::BUTTON_H),
        );
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(save_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let save_hint = if self.folders_ready() {
            self.hint(t("compact.save"), Action::CompactSave)
        } else {
            t("folders.pick_one").into()
        };
        let save =
            widgets::primary_button(&mut right, t("compact.save"), save_rect.size(), can_save)
                .on_hover_text(save_hint)
                .clicked();
        let cancel_w = ui
            .painter()
            .layout_no_wrap(
                t("common.cancel").into(),
                theme::font(theme::SIZE_BODY),
                MUTED,
            )
            .size()
            .x;
        let cancel_rect = Rect::from_min_size(
            pos2(save_rect.left() - 20.0 - cancel_w, row.center().y - 12.0),
            vec2(cancel_w, 24.0),
        );
        let mut cancel_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(cancel_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let cancel = widgets::link(&mut cancel_ui, t("common.cancel"))
            .on_hover_text(self.hint(t("compact.close_hint"), Action::CompactClose))
            .clicked();
        // Left: tabs and the size, up to «Отмена».
        let left_rect = Rect::from_min_max(row.min, pos2(cancel_rect.left() - 16.0, row.max.y));
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        // WebM and GIF have modes of their own (no copying).
        let modes: &[(ExportMode, &str, &str)] = match self.config.output_format {
            framecut_core::config::OutputFormat::Mp4 => &MODES,
            other => super::view::modes_for(other),
        };
        mode_tabs(&mut left, &mut mode, modes, None);
        left.add_space(theme::GAP_SECTION);
        let room = left_rect.right() - left.cursor().left();
        left.scope(|ui| {
            ui.set_clip_rect(left_rect);
            self.size_line(ui, status, 14.0, false, room);
        });
        ui.allocate_rect(row, Sense::hover());
        self.set_export_mode(mode);
        let ctx = ui.ctx().clone();
        if cancel {
            match &self.export {
                ExportState::Running { cancel, .. } => cancel.cancel(),
                _ => self.close_window(&ctx),
            }
        }
        if save {
            self.start_export(&ctx);
        }
    }
}
