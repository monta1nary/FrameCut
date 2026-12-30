//! «Инфо о файле»: what the file is, row by row, and what to do for it to
//! play in Discord and browsers. Opened by the button over the preview or
//! Ctrl+I.

use eframe::egui::{
    Align, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Sense, Stroke, vec2,
};
use framecut_core::fileinfo::{self, Advice, Health, PacingState};

use super::*;
use crate::icons::{self, Icon};

/// The window's width.
const INFO_W: f32 = 620.0;
/// The labels' column.
const LABEL_W: f32 = 180.0;

impl App {
    pub(super) fn info_window(&mut self, ctx: &egui::Context) {
        if !self.info_open {
            return;
        }
        let Some(doc) = &self.doc else {
            self.info_open = false;
            return;
        };
        let info = doc.media.info.clone();
        let pacing = match doc.media.pacing.get() {
            Some(p) => PacingState::Known(*p),
            None => PacingState::Finding,
        };
        if pacing == PacingState::Finding {
            // The sample of the frames is read in the background.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let size = std::fs::metadata(&info.path).ok().map(|m| m.len());
        let report = fileinfo::report(&info, pacing, size);
        let name = info
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let full = info.path.display().to_string();
        let can_convert = framecut_core::remux::offered_for(&info.path);
        let (mut close, mut copy, mut convert, mut precise) = (false, false, false, false);
        dialog::card_sized(ctx, "file-info", INFO_W, |ui, w| {
            dialog::title(ui, t("info.title"));
            let font = theme::font(theme::SIZE_BODY);
            widgets::text(ui, widgets::fit_end(ui, &name, &font, w), font, MUTED)
                .on_hover_text(&full);
            let area = egui::ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() * 0.6).max(200.0))
                .auto_shrink([false, true]);
            widgets::scroll_area(ui, "file-info-rows", area, theme::CARD, |ui, cw| {
                ui.set_width(cw);
                for section in &report.sections {
                    ui.add_space(theme::GAP_ROW);
                    widgets::section_title(ui, &section.title);
                    for row in &section.rows {
                        info_row(ui, cw, row);
                    }
                }
            });
            ui.add_space(theme::GAP_TIGHT);
            Frame::new()
                .fill(theme::BG)
                .stroke(Stroke::new(1.0, theme::CARD_EDGE))
                .corner_radius(CornerRadius::same(theme::R))
                .inner_margin(Margin::same(theme::PAD_CARD as i8))
                .show(ui, |ui| {
                    ui.set_width(w - 2.0 * theme::PAD_CARD);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::GAP_MARK;
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                        let (icon, color) = if report.advice == Advice::Compatible {
                            (Icon::Check, theme::OK)
                        } else {
                            (Icon::Info, MUTED)
                        };
                        if report.advice == Advice::Compatible {
                            widgets::dot(ui.painter(), r.center(), color);
                        } else {
                            icons::paint(ui.painter(), icon, r.center(), 14.0, color);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = theme::GAP;
                            widgets::text(
                                ui,
                                t("info.compatibility"),
                                theme::semibold(theme::SIZE_BODY),
                                TEXT,
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&report.advice_text)
                                        .font(theme::font(theme::SIZE_BODY))
                                        .color(theme::TEXT_SOFT),
                                )
                                .wrap(),
                            );
                            match report.advice {
                                Advice::Remux if can_convert => {
                                    convert = widgets::button(ui, t("info.convert")).clicked()
                                }
                                Advice::Precise if self.config.mode != ExportMode::Precise => {
                                    precise = widgets::button(ui, t("info.precise")).clicked();
                                }
                                _ => {}
                            }
                        });
                    });
                });
            dialog::buttons(ui, w, |ui| {
                close = dialog::main_button(ui, t("common.close")).clicked();
                copy = widgets::secondary_button(ui, t("common.copy")).clicked();
            });
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                close = true;
            }
        });
        if copy {
            ctx.copy_text(fileinfo::summary(&info, &report));
            self.notice = Some((t("info.copied").into(), true, Instant::now()));
        }
        if convert {
            self.info_open = false;
            self.convert_to_mp4(std::slice::from_ref(&info.path));
        }
        if precise {
            self.set_export_mode(ExportMode::Precise);
            self.info_open = false;
        }
        if close {
            self.info_open = false;
        }
    }
}

/// "Кодек        ● HEVC (Main 10)": the label in its column, the value with
/// its dot.
fn info_row(ui: &mut Ui, width: f32, row: &fileinfo::Row) {
    ui.allocate_ui_with_layout(
        vec2(width, 22.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (label, _) = ui.allocate_exact_size(vec2(LABEL_W, 20.0), Sense::hover());
            let font = theme::font(theme::SIZE_BODY);
            let shown = widgets::fit_end(ui, &row.label, &font, LABEL_W - 12.0);
            ui.painter().text(
                label.left_center(),
                egui::Align2::LEFT_CENTER,
                shown,
                font.clone(),
                MUTED,
            );
            if let Some(health) = row.health {
                let (dot, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                let color = match health {
                    Health::Fine => theme::OK,
                    Health::Caution => theme::WARN,
                };
                widgets::dot(
                    ui.painter(),
                    egui::pos2(dot.left() + 4.0, dot.center().y),
                    color,
                );
            }
            let room = ui.available_width();
            let shown = widgets::fit_end(ui, &row.value, &font, room);
            let r = widgets::text(ui, shown, font, TEXT);
            if r.rect.width() + 1.0
                < ui.painter()
                    .layout_no_wrap(row.value.clone(), theme::font(theme::SIZE_BODY), TEXT)
                    .size()
                    .x
            {
                r.on_hover_text(&row.value);
            }
        },
    );
}
