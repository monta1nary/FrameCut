//! The side panels: files and fragments on the left, export settings on the right.

use eframe::egui::{Align, Layout, PopupCloseBehavior, Rect, Sense, UiBuilder, vec2};
use framecut_core::config::{self, AudioMode, OutputFormat, PreciseSettings, VideoCodec};
use framecut_core::probe::MediaInfo;

use super::view::{
    format_name, format_tabs, frame, limit_dot, mode_tabs, modes_for, plan_notes, plan_text,
};
use super::*;
use crate::icons::{self, Icon};
use crate::theme::{DIM, SIDE};
use crate::widgets::Summary;

/// The lines of the fragment's card, all as high as its checkbox, so that
/// the first and the last are as far from its edges.
const FRAGMENT_LINE_H: f32 = 22.0;
/// How high the fragments block came out: the file list ends over it.
const FRAGMENTS_H: &str = "fragments-block-height";
/// The size, status and bar at the bottom of the export panel, over the
/// button (or what is in its place): room for all its lines at once, so
/// that the button stays where it is when one comes or goes.
const SUMMARY_H: f32 = 194.0;
/// The bar and the room left under the expected size, and those with
/// «Подогнать под лимит» under them, the gaps included.
const LIMIT_H: f32 = 32.0;
const LIMIT_LINK_H: f32 = 54.0;
/// The settings over them keep at least this much.
const SETTINGS_MIN_H: f32 = 80.0;
/// A card in the button's place gets at least this much, however low the window.
const CARD_MIN_H: f32 = 120.0;

fn codec_name(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::H265 => "H.265",
        VideoCodec::Av1 => "AV1",
    }
}

/// «H.264», «H.265», «AV1»; AV1 greyed out when nothing here encodes it.
/// Where the chosen one plays is said on hover.
fn codec_combo(ui: &mut Ui, id: &str, codec: &mut VideoCodec, width: f32, known: Option<&Known>) {
    let about = match codec {
        VideoCodec::H264 => t("codec.h264"),
        VideoCodec::H265 => t("codec.h265"),
        VideoCodec::Av1 => t("codec.av1_hint"),
    };
    egui::ComboBox::from_id_salt(id)
        .icon(widgets::combo_icon)
        .width(width)
        .truncate()
        .selected_text(codec_name(*codec))
        .show_ui(ui, |ui| {
            ui.selectable_value(codec, VideoCodec::H264, t("codec.h264"));
            ui.selectable_value(codec, VideoCodec::H265, t("codec.h265"));
            let av1 = encoders::codec_available(VideoCodec::Av1, known);
            let r = ui.add_enabled(
                av1,
                egui::Button::selectable(*codec == VideoCodec::Av1, t("codec.av1")),
            );
            let r = r
                .on_hover_text(t("codec.av1_hint"))
                .on_disabled_hover_text(t("av1.unavailable"));
            if r.clicked() {
                *codec = VideoCodec::Av1;
            }
        })
        .response
        .on_hover_text(about);
}

/// «Авто (NVIDIA NVENC)», «Процессор (CPU)», «NVIDIA NVENC»; a video card
/// encoder that did not pass the check is marked so.
pub(super) fn encoder_label(
    choice: EncoderChoice,
    codec: VideoCodec,
    known: Option<&Known>,
) -> String {
    match Encoder::of(choice) {
        None => {
            let to = encoders::resolve(choice, codec, known).encoder;
            match known {
                None => t("enc.auto").to_string(),
                Some(_) => tr!("enc.auto_is", name = encoder_name(to)),
            }
        }
        Some(e) if e != Encoder::Cpu && known.is_some_and(|k| !k.detection.has(codec, e)) => {
            tr!("enc.missing", name = encoder_name(e))
        }
        Some(e) => encoder_name(e).to_string(),
    }
}

/// An encoder's name; the processor in the interface's language.
pub(super) fn encoder_name(e: Encoder) -> &'static str {
    if e == Encoder::Cpu {
        t("enc.cpu")
    } else {
        e.label()
    }
}

/// Room between two columns of settings.
const GAP: f32 = 12.0;
/// The «+» next to the presets: a square as high as the fields.
const PLUS_W: f32 = theme::FIELD_H;
/// Narrower than this, two-column rows go one under the other.
const TWO_COLUMNS_FROM: f32 = 300.0;
/// The row with a field's name, so neighbouring fields line up.
const LABEL_H: f32 = 20.0;
/// Track names left of their volume.
const TRACK_NAME_W: f32 = 80.0;
/// Between the cards of the export panel.
const CARD_GAP: f32 = 10.0;

/// "60", "29,97": a frame rate as people write it.
pub(super) fn fps_text(fps: f64) -> String {
    let s = format!("{fps:.2}");
    s.trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ",")
}

/// A field `width` wide under its name (12 px, muted), the name in a row of
/// its own height so that fields side by side line up.
fn column<R>(ui: &mut Ui, width: f32, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 4.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, LABEL_H), Sense::hover());
        if !label.is_empty() {
            let mut head = ui.new_child(
                UiBuilder::new()
                    .max_rect(row)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            widgets::field_label(&mut head, label);
        }
        add(ui)
    })
    .inner
}

/// Whether the file `file` («имя (2).mp4») is called otherwise than the name
/// field says: fields filled in, characters replaced, a number added.
fn name_differs(field: &str, file: &str, ext: &str) -> bool {
    file.strip_suffix(ext).and_then(|f| f.strip_suffix('.')) != Some(field.trim())
}

/// Between «Пресет», «Кодек» and «+».
const PRESET_GAP: f32 = 8.0;

/// Widths of «Пресет» and «Кодек» in a line `width` wide that ends with
/// «+»: 55 to 45; without a codec the preset takes it all.
fn preset_widths(width: f32, codec: bool) -> (f32, f32) {
    let rest = (width - PLUS_W - PRESET_GAP).max(0.0);
    if !codec {
        return (rest, 0.0);
    }
    let both = (rest - PRESET_GAP).max(0.0);
    let preset = (both * 0.55).round();
    (preset, both - preset)
}

/// Width of each of two columns sharing `width`.
fn half(width: f32) -> f32 {
    ((width - GAP) / 2.0).floor()
}

/// Two settings side by side in equal columns 12 apart, or one under the
/// other when `width` is under 300. Both get `state` in turn.
fn pair<S>(
    ui: &mut Ui,
    width: f32,
    state: &mut S,
    left: impl FnOnce(&mut Ui, f32, &mut S),
    right: impl FnOnce(&mut Ui, f32, &mut S),
) {
    if width < TWO_COLUMNS_FROM {
        left(ui, width, state);
        right(ui, width, state);
        return;
    }
    let col = half(width);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        left(ui, col, state);
        right(ui, col, state);
    });
}

/// A side panel: a rounded block, off the window's side and bottom edges.
/// The scroll bar's column of the right one is in its margin, so that its
/// content is as far from both sides.
fn block(left: bool) -> egui::Frame {
    let edge = theme::PANEL_EDGE as i8;
    let column = if left { 0.0 } else { theme::SCROLL_COLUMN };
    frame(SIDE, theme::PAD_SIDE, theme::PAD_SIDE, theme::PAD_SIDE)
        .inner_margin(egui::Margin {
            left: theme::PAD_SIDE as i8,
            right: (theme::PAD_SIDE - column) as i8,
            top: theme::PAD_SIDE as i8,
            bottom: theme::PAD_SIDE as i8,
        })
        .corner_radius(theme::R_CARD)
        .outer_margin(egui::Margin {
            left: if left { edge } else { 0 },
            right: if left { 0 } else { edge },
            top: 0,
            bottom: edge,
        })
}

impl App {
    /// Files of a folder, the fragments, «Показать в проводнике», `width`
    /// wide. Returns where it was drawn.
    pub(super) fn left_panel(
        &mut self,
        ui: &mut Ui,
        status: Option<&SizeStatus>,
        width: f32,
    ) -> Rect {
        let can_open = self.tools.is_ok() && self.can_open();
        let current = self.doc.as_ref().map(|d| d.media.info.path.clone());
        let export_dir = self.config.usable_export_dir().map(Path::to_path_buf);
        let mut reveal = false;
        let shown = egui::Panel::left("files")
            .exact_size(theme::PANEL_EDGE + width)
            .resizable(false)
            .show_separator_line(false)
            .frame(block(true))
            .show(ui, |ui| {
                // Under the list: the fragments, and the line with the link,
                // which end where the block's margin starts.
                let gap = ui.spacing().item_spacing.y;
                let foot = 17.0 + gap + 20.0;
                let block_id = egui::Id::unique(FRAGMENTS_H);
                let block_h = match &self.doc {
                    Some(_) => ui.data(|d| d.get_temp(block_id)).unwrap_or(0.0),
                    None => 0.0,
                };
                let reserve = gap + block_h + foot;
                self.browser.compact =
                    self.config.list_density == framecut_core::config::ListDensity::Compact;
                self.browser.thumbs = self.config.list_thumbs;
                let action = self.browser.ui(
                    ui,
                    &mut self.list_thumbs,
                    current.as_deref(),
                    export_dir.as_deref(),
                    can_open,
                    reserve,
                );
                if let Some(doc) = &self.doc {
                    let top = ui.cursor().top();
                    widgets::divider(ui, 10.0);
                    ui.horizontal(|ui| {
                        widgets::text(
                            ui,
                            t("panels.fragments"),
                            theme::semibold(theme::SIZE_BODY),
                            TEXT,
                        );
                        widgets::text(ui, "1", theme::font(theme::SIZE_BODY), MUTED);
                    });
                    ui.add_space(2.0);
                    // One fragment: the selection. Export takes one at a time.
                    let status = status.map(|s| s.size.as_str());
                    fragment_card(ui, doc.sel, doc.media.info.duration, status);
                    ui.add_space(6.0);
                    ui.add_enabled_ui(false, |ui| {
                        widgets::link(ui, t("panels.add_from_selection"), false)
                    })
                    .response
                    .on_disabled_hover_text(t("panels.add_soon"));
                    let h = ui.cursor().top() - top;
                    if (h - block_h).abs() > 0.5 {
                        ui.data_mut(|d| d.insert_temp(block_id, h));
                        // Laid out anew at once: nothing is seen moving.
                        ui.ctx()
                            .request_discard("the fragments block has another height");
                    }
                }
                let left = ui.available_height() - foot;
                if left > 0.0 {
                    ui.add_space(left);
                }
                widgets::divider(ui, 8.0);
                let target = current.is_some() || self.browser.dir().is_some();
                reveal = ui
                    .add_enabled_ui(target, |ui| {
                        widgets::link(ui, t("common.show_in_explorer"), false)
                    })
                    .inner
                    .on_hover_text(t("panels.reveal_hint"))
                    .clicked();
                action
            });
        let rect = shown.response.rect - block(true).outer_margin;
        self.browser_rect = Some(rect);
        self.config.browse_dir = self.browser.dir().map(Path::to_path_buf);
        if reveal {
            match (&current, self.browser.dir()) {
                (Some(path), _) => {
                    let _ = process::reveal_in_file_manager(path);
                }
                (None, Some(dir)) => {
                    let _ = process::open_with_default_app(dir);
                }
                (None, None) => {}
            }
        }
        match shown.inner {
            Some(browser::Action::Open(path)) => {
                let ctx = ui.ctx().clone();
                self.open(&ctx, path);
            }
            Some(browser::Action::Copy(path)) => self.copy_to_clipboard(ui.ctx(), path),
            Some(browser::Action::Remux(path)) => self.convert_to_mp4(&[path]),
            None => {}
        }
        rect
    }

    /// Export settings over the size and the «Экспорт» button, `width` wide;
    /// with no file (`status` is `None`) only a line saying to open one and the
    /// button that cannot be pressed. Returns where it was drawn.
    pub(super) fn right_panel(
        &mut self,
        ui: &mut Ui,
        status: Option<&SizeStatus>,
        width: f32,
    ) -> Rect {
        let mut fit = false;
        let slot_h = self.slot_height(ui.ctx());
        let shown = egui::Panel::right("export-settings")
            .exact_size(width + theme::PANEL_EDGE)
            .resizable(false)
            .show_separator_line(false)
            .frame(block(false))
            .show(ui, |ui| {
                // Everything lines up with the cards: the panel less its
                // margins and the scroll bar's column.
                let width = (ui.available_width() - theme::SCROLL_COLUMN).max(1.0);
                ui.spacing_mut().interact_size.y = theme::FIELD_H;
                // The title and the summary stay; the settings between them scroll.
                widgets::text(
                    ui,
                    t("export.button"),
                    theme::semibold(theme::SIZE_BODY),
                    TEXT,
                );
                ui.add_space(4.0);
                let Some(status) = status else {
                    let cap = (ui.available_height() - SETTINGS_MIN_H).max(CARD_MIN_H);
                    let slot_h = slot_h.min(cap);
                    let gap = ui.spacing().item_spacing.y;
                    let room = (ui.available_height() - gap - slot_h).max(0.0);
                    let (middle, _) = ui.allocate_exact_size(vec2(width, room), Sense::hover());
                    let note = ui.painter().layout(
                        t("panels.open_first").to_string(),
                        theme::font(theme::SIZE_BODY),
                        theme::DIM,
                        width,
                    );
                    let at = middle.center() - note.size() / 2.0;
                    ui.painter().galley(at, note, theme::DIM);
                    self.export_slot(ui, width, slot_h, cap, false);
                    return;
                };
                // A card pushes the settings up, as far as they go.
                let room = ui.available_height() - SUMMARY_H;
                let cap = (room - SETTINGS_MIN_H).max(CARD_MIN_H);
                let slot_h = slot_h.min(cap);
                let settings_h = (room - slot_h).max(SETTINGS_MIN_H);
                let area = egui::ScrollArea::vertical()
                    .max_height(settings_h)
                    .auto_shrink([false, false]);
                widgets::scroll_area(ui, "export-settings", area, SIDE, |ui, _| {
                    ui.spacing_mut().item_spacing.y = CARD_GAP;
                    self.export_settings_ui(ui, status);
                });
                fit = self.summary_ui(ui, width, status, slot_h);
                self.export_slot(ui, width, slot_h, cap, status.can_export);
            });
        if fit {
            self.set_export_mode(ExportMode::FitSize);
        }
        shown.response.rect - block(false).outer_margin
    }

    /// «Пресет [Свои настройки ▾] Кодек [H.264 ▾] [+]» in one line, the
    /// names over the fields: saved precise settings, the codec (MP4 only:
    /// `codec` is `None` for WebM), and saving the current ones under a name.
    fn preset_row_ui(&mut self, ui: &mut Ui, width: f32, codec: Option<Option<&Known>>) {
        let current = self.config.current_precise_preset();
        let mut apply = None;
        let mut remove = None;
        let (preset_w, codec_w) = preset_widths(width, codec.is_some());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = PRESET_GAP;
            let selected = current.map_or(t("presets.custom").to_string(), |k| {
                self.config.precise_presets[k].name.clone()
            });
            column(ui, preset_w, t("presets.label"), |ui| {
                egui::ComboBox::from_id_salt("precise-preset")
                    .icon(widgets::combo_icon)
                    .width(preset_w)
                    .truncate()
                    .selected_text(&selected)
                    .show_ui(ui, |ui| {
                        ui.set_min_width(220.0);
                        if self.config.precise_presets.is_empty() {
                            widgets::text(
                                ui,
                                t("presets.none"),
                                theme::font(theme::SIZE_CAPTION),
                                MUTED,
                            );
                        }
                        for (k, p) in self.config.precise_presets.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.selectable_label(current == Some(k), &p.name).clicked() {
                                    apply = Some(k);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if widgets::icon_button(
                                        ui,
                                        Icon::Close,
                                        icons::HIT,
                                        t("presets.delete"),
                                    )
                                    .clicked()
                                    {
                                        remove = Some(k);
                                    }
                                });
                            });
                        }
                    })
                    .response
                    .on_hover_text(&selected);
            });
            if let Some(known) = codec {
                column(ui, codec_w, t("panels.codec"), |ui| {
                    codec_combo(ui, "codec", &mut self.config.codec, codec_w, known)
                });
            }
            let plus = column(ui, PLUS_W, "", |ui| {
                widgets::icon_box_button(
                    ui,
                    Icon::Plus,
                    vec2(PLUS_W, theme::FIELD_H),
                    t("presets.save_hint"),
                )
            });
            if plus.clicked() {
                self.preset_name = current
                    .map(|k| self.config.precise_presets[k].name.clone())
                    .unwrap_or_default();
            }
            egui::Popup::from_toggle_button_response(&plus)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .gap(6.0)
                .show(|ui| {
                    ui.set_width(240.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    widgets::caption(ui, t("presets.new"));
                    let field = widgets::text_field(
                        ui,
                        &mut self.preset_name,
                        240.0,
                        widgets::Field {
                            hint: t("presets.name"),
                            ..widgets::Field::default()
                        },
                    );
                    if !field.has_focus() && self.preset_name.is_empty() {
                        field.request_focus();
                    }
                    let name = self.preset_name.trim().to_string();
                    if let Some(k) = self.config.precise_preset_named(&name) {
                        widgets::text(
                            ui,
                            tr!(
                                "presets.replaces",
                                name = self.config.precise_presets[k].name
                            ),
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    }
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        let save = ui
                            .add_enabled_ui(!name.is_empty(), |ui| {
                                widgets::button(ui, t("compact.save"))
                            })
                            .inner;
                        if save.clicked() || enter && !name.is_empty() {
                            self.config.save_precise_preset(&name);
                            self.preset_name.clear();
                            ui.close();
                        }
                        if widgets::button(ui, t("common.cancel")).clicked() {
                            ui.close();
                        }
                    });
                });
        });
        if let Some(k) = apply {
            self.config.apply_precise_preset(k);
            self.custom_fps = false;
        }
        if let Some(k) = remove {
            self.config.remove_precise_preset(k);
        }
    }

    /// «Как у исходника» in the title of the video card: whether anything
    /// differs from the source, and what it goes back to.
    fn as_source(&self, info: &MediaInfo) -> (bool, String) {
        let Some(doc) = &self.doc else {
            return (false, String::new());
        };
        let source = export::precise_out(
            info,
            &Settings {
                precise: PreciseSettings::default(),
                ..self.export_settings(doc)
            },
        );
        let hint = tr!(
            "precise.reset_hint",
            width = source.width,
            height = source.height,
            fps = fps_text(source.fps),
            mbps = fps_text(source.video_kbps as f64 / 1000.0),
            audio = if info.audio.is_empty() {
                String::new()
            } else {
                tr!("precise.reset_audio", kbps = source.audio_kbps)
            }
        );
        (self.config.precise != PreciseSettings::default(), hint)
    }

    /// Size, frame rate, bitrates and sound of the precise mode.
    fn precise_ui(&mut self, ui: &mut Ui, info: &MediaInfo, width: f32) {
        let Some(doc) = &self.doc else { return };
        let settings = self.export_settings(doc);
        let as_source = Settings {
            precise: PreciseSettings::default(),
            ..settings.clone()
        };
        let source = export::precise_out(info, &as_source);
        let out = export::precise_out(info, &settings);
        let source_short = export::source_short_side(info);
        let source_fps = info.video.fps();
        let mut state = (&mut self.custom_fps, &mut self.config.precise);

        pair(
            ui,
            width,
            &mut state,
            |ui, col, (_, p)| {
                column(ui, col, t("precise.resolution"), |ui| {
                    let selected = match p
                        .short_side
                        .filter(|&s| export::resolution_allowed(source_short, s))
                    {
                        Some(s) => format!("{s}p"),
                        None => t("precise.original_n").to_string(),
                    };
                    egui::ComboBox::from_id_salt("precise-size")
                        .icon(widgets::combo_icon)
                        .width(col)
                        .truncate()
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut p.short_side,
                                None,
                                tr!("precise.original_res", short = source_short),
                            );
                            // Up to the source's own size, as the sound's
                            // list offers every rate: only a larger picture,
                            // which would only blow it up, is not offered.
                            let (sw, sh) = info.video.display_size();
                            for (s, allowed) in export::resolution_choices(sw, sh) {
                                ui.add_enabled_ui(allowed, |ui| {
                                    ui.selectable_value(&mut p.short_side, Some(s), format!("{s}p"))
                                })
                                .response
                                .on_disabled_hover_text(t("precise.no_upscale"));
                            }
                        })
                        .response
                        .on_hover_text(tr!(
                            "precise.source_res",
                            width = source.width,
                            height = source.height
                        ));
                });
            },
            |ui, col, (custom_fps, p)| {
                column(ui, col, t("precise.fps"), |ui| {
                    let listed = |f: f64| config::FRAME_RATES.iter().any(|r| (r - f).abs() < 1e-6);
                    let custom = **custom_fps || p.fps.is_some_and(|f| !listed(f));
                    let selected = match p.fps {
                        _ if custom => t("precise.custom_f").to_string(),
                        Some(f) if f < source_fps - 0.01 => fps_text(f),
                        _ => t("precise.original_f").to_string(),
                    };
                    egui::ComboBox::from_id_salt("precise-fps")
                        .icon(widgets::combo_icon)
                        .width(col)
                        .truncate()
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            let original = !custom && p.fps.is_none_or(|f| f >= source_fps - 0.01);
                            if ui
                                .selectable_label(
                                    original,
                                    tr!("precise.original_fps", fps = fps_text(source_fps)),
                                )
                                .clicked()
                            {
                                p.fps = None;
                                **custom_fps = false;
                            }
                            for f in config::FRAME_RATES {
                                let on = !custom && p.fps.is_some_and(|v| (v - f).abs() < 1e-6);
                                let r = ui.add_enabled_ui(f < source_fps - 0.01, |ui| {
                                    ui.selectable_label(on, fps_text(f))
                                });
                                if r.inner.clicked() {
                                    p.fps = Some(f);
                                    **custom_fps = false;
                                }
                                r.response
                                    .on_disabled_hover_text(t("precise.no_more_frames"));
                            }
                            if ui.selectable_label(custom, t("precise.custom_f")).clicked() {
                                **custom_fps = true;
                                p.fps = Some(out.fps);
                            }
                        })
                        .response
                        .on_hover_text(tr!("precise.source_fps", fps = fps_text(source_fps)));
                    if custom {
                        let mut f = p.fps.unwrap_or(out.fps);
                        let number = widgets::Number {
                            min: config::FPS_RANGE.0,
                            max: config::FPS_RANGE.1,
                            decimals: 3,
                            step: 1.0,
                            suffix: t("unit.fps_suffix").trim(),
                        };
                        widgets::number_field(ui, "precise-fps-custom", &mut f, col, number)
                            .on_hover_text(tr!("precise.fps_cap", fps = fps_text(source_fps)));
                        p.fps = Some(f);
                    }
                });
            },
        );

        let has_audio = !info.audio.is_empty();
        pair(
            ui,
            width,
            &mut state,
            |ui, col, (_, p)| {
                column(ui, col, t("precise.video_mbps"), |ui| {
                    let mut mbps = p.video_mbps.unwrap_or(out.video_kbps as f64 / 1000.0);
                    let number = widgets::Number {
                        min: config::VIDEO_MBPS_RANGE.0,
                        max: config::VIDEO_MBPS_RANGE.1,
                        decimals: 2,
                        step: 0.5,
                        suffix: "",
                    };
                    let r = widgets::number_field(ui, "precise-mbps", &mut mbps, col, number);
                    if r.changed() {
                        p.video_mbps = Some(mbps);
                    }
                    r.on_hover_text(t("precise.video_hint"));
                });
            },
            |ui, col, (_, p)| {
                if !has_audio {
                    return;
                }
                ui.allocate_ui_with_layout(vec2(col, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(col);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let (row, _) = ui.allocate_exact_size(vec2(col, LABEL_H), Sense::hover());
                    let mut head = ui.new_child(
                        UiBuilder::new()
                            .max_rect(row)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    widgets::checkbox(&mut head, &mut p.audio, t("precise.audio_kbps"), MUTED)
                        .on_hover_text(t("precise.audio_hint"));
                    ui.add_enabled_ui(p.audio, |ui| {
                        let selected = p
                            .audio_kbps
                            .map_or(t("precise.original_m").to_string(), |k| k.to_string());
                        egui::ComboBox::from_id_salt("precise-audio")
                            .icon(widgets::combo_icon)
                            .width(col)
                            .truncate()
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut p.audio_kbps,
                                    None,
                                    tr!("precise.original_kbps", kbps = source.audio_kbps),
                                );
                                for k in config::AUDIO_BITRATES {
                                    ui.selectable_value(&mut p.audio_kbps, Some(k), k.to_string());
                                }
                            })
                            .response
                            .on_hover_text(tr!("precise.aac_hint", kbps = source.audio_kbps));
                    })
                    .response
                    .on_disabled_hover_text(t("precise.audio_off"));
                });
            },
        );
    }

    /// «Кодировщик»: the default of the settings, or another one for this
    /// export only, with what happens if it is not there. `how` it encodes
    /// is said on hover.
    fn encoder_ui(&mut self, ui: &mut Ui, w: f32, known: Option<&Known>, how: Option<&str>) {
        let codec = self.config.codec;
        let chosen = self.encoder_choice();
        let mut picked = chosen;
        let mut about: Vec<String> = how.map(String::from).into_iter().collect();
        // «Авто» on the processor: why no video card.
        if chosen == EncoderChoice::Auto
            && self.resolved_encoder().encoder == Encoder::Cpu
            && let Some(k) = known
        {
            if k.detection.notes.is_empty() {
                about.push(t("panels.no_hw").into());
            } else {
                about.push(t("panels.hw_broken").into());
                about.extend(k.detection.notes.iter().cloned());
            }
        }
        column(ui, w, t("panels.encoder"), |ui| {
            egui::ComboBox::from_id_salt("encoder")
                .icon(widgets::combo_icon)
                .width(w)
                .truncate()
                .selected_text(encoder_label(chosen, codec, known))
                .show_ui(ui, |ui| {
                    for choice in EncoderChoice::ALL {
                        let there = match Encoder::of(choice) {
                            None | Some(Encoder::Cpu) => true,
                            Some(e) => known.is_some_and(|k| k.detection.has(codec, e)),
                        };
                        let r = ui.add_enabled(
                            there,
                            egui::Button::selectable(
                                choice == picked,
                                encoder_label(choice, codec, known),
                            ),
                        );
                        let r = if there {
                            r
                        } else {
                            r.on_disabled_hover_text(t("panels.encoder_missing"))
                        };
                        if r.clicked() {
                            picked = choice;
                        }
                    }
                })
                .response
                .on_hover_ui(|ui| {
                    // The choice itself too: a narrow panel may cut it.
                    ui.label(encoder_label(chosen, codec, known));
                    for line in &about {
                        ui.label(line);
                    }
                });
        });
        if picked != chosen {
            self.encoder_override = (picked != self.config.encoder).then_some(picked);
        }
        let resolved = self.resolved_encoder();
        let nvidia_old = self.nvidia_too_old().filter(|_| {
            resolved.encoder == Encoder::Cpu
                && (resolved.missing == Some(Encoder::Nvenc) || chosen == EncoderChoice::Auto)
        });
        if known.is_none() {
            ui.horizontal(|ui| {
                widgets::spinner(ui);
                widgets::hint(ui, t("panels.checking_gpu"));
            });
        } else if let Some(version) = nvidia_old {
            // The driver, not the card: what to do about it, and ffmpeg's own
            // words only in the journal and the report.
            widgets::text(
                ui,
                tr!(
                    "nvidia.driver_old",
                    version = version,
                    needed = framecut_core::nvidia::needed_driver()
                ),
                theme::font(theme::SIZE_CAPTION),
                TEXT,
            );
            if resolved.missing == Some(Encoder::Nvenc) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if widgets::link_sized(ui, t("nvidia.to_cpu"), false, theme::SIZE_CAPTION)
                        .on_hover_text(t("nvidia.to_cpu_hint"))
                        .clicked()
                    {
                        self.encoder_override = (self.config.encoder != EncoderChoice::Cpu)
                            .then_some(EncoderChoice::Cpu);
                    }
                    if widgets::link_sized(ui, t("nvidia.more"), false, theme::SIZE_CAPTION)
                        .on_hover_text(t("nvidia.more_hint"))
                        .clicked()
                    {
                        self.config.settings_section = super::settings::Section::Export.id().into();
                        self.settings_open = true;
                    }
                });
            }
        } else if codec == VideoCodec::Av1
            && resolved.encoder == Encoder::Cpu
            && known.is_some_and(|k| {
                encoders::CODECS
                    .iter()
                    .any(|c| k.detection.best(*c).is_some())
            })
        {
            // A video card that encodes, only not AV1.
            widgets::text(
                ui,
                t("av1.card_cannot"),
                theme::font(theme::SIZE_CAPTION),
                TEXT,
            );
        } else if let Some(missing) = resolved.missing {
            widgets::text(
                ui,
                tr!("panels.encoder_cpu_instead", name = missing.label()),
                theme::font(theme::SIZE_CAPTION),
                TEXT,
            );
        }
        if self.encoder_override.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if widgets::link_sized(ui, t("common.reset"), false, theme::SIZE_CAPTION)
                    .on_hover_text(format!(
                        "{}\n{}",
                        t("panels.encoder_once"),
                        t("panels.encoder_reset_hint")
                    ))
                    .clicked()
                {
                    self.encoder_override = None;
                }
                if widgets::link_sized(ui, t("panels.encoder_default"), false, theme::SIZE_CAPTION)
                    .on_hover_text(t("panels.encoder_default_hint"))
                    .clicked()
                {
                    self.config.settings_section = super::settings::Section::Export.id().into();
                    self.settings_open = true;
                }
            });
        }
    }

    /// A GIF's frame rate and width. «Под размер» may lower both (its hint says so).
    fn gif_ui(&mut self, ui: &mut Ui, w: f32) {
        let rates: Vec<String> = config::GIF_FPS.iter().map(u32::to_string).collect();
        let tabs: Vec<widgets::Tab> = rates
            .iter()
            .map(|r| widgets::Tab::new(r, t("gif.fps_hint")))
            .collect();
        widgets::field_label(ui, t("gif.fps"));
        let mut k = config::GIF_FPS
            .iter()
            .position(|&f| f == self.config.gif_fps)
            .unwrap_or(1);
        if widgets::segmented_tabs(ui, &mut k, &tabs, Some(w)).changed() {
            self.config.gif_fps = config::GIF_FPS[k];
        }
        let widths: Vec<String> = config::GIF_WIDTHS
            .iter()
            .map(|&px| {
                if px == 0 {
                    t("gif.original").to_string()
                } else {
                    px.to_string()
                }
            })
            .collect();
        let tabs: Vec<widgets::Tab> = widths
            .iter()
            .map(|l| widgets::Tab::new(l, t("gif.width_hint")))
            .collect();
        widgets::field_label(ui, t("gif.width"));
        let mut k = config::GIF_WIDTHS
            .iter()
            .position(|&px| px == self.config.gif_width)
            .unwrap_or(1);
        if widgets::segmented_tabs(ui, &mut k, &tabs, Some(w)).changed() {
            self.config.gif_width = config::GIF_WIDTHS[k];
        }
    }

    /// «Имя файла»: the name the next export gets, without its extension
    /// (on the right, from the format). While not typed in it shows the
    /// typed name or the template filled in (`rendered`: the template's
    /// alone); what is typed is kept for this and
    /// the next exports (the same fields are filled in) until «Вернуть
    /// шаблон». Emptied, it goes back to the template.
    fn name_field_ui(&mut self, ui: &mut Ui, w: f32, rendered: &str, container: export::Container) {
        let id = egui::Id::unique("export-name-field");
        let typing = ui.memory(|m| m.has_focus(id));
        if !typing {
            self.name_edit = self
                .config
                .export_name
                .clone()
                .unwrap_or_else(|| rendered.to_string());
        }
        let ext = format!(".{}", container.extension());
        let field = widgets::text_field(
            ui,
            &mut self.name_edit,
            w,
            widgets::Field {
                suffix: &ext,
                id: Some(id),
                hint: rendered,
                ..widgets::Field::default()
            },
        )
        .on_hover_text(format!(
            "{}\n{}\n{}",
            t("panels.name_hint"),
            tr!("panels.name_fields", fields = export::field_list(false)),
            t("panels.name_rule")
        ));
        if field.changed() {
            let text = self.name_edit.trim();
            self.config.export_name =
                (!text.is_empty() && text != rendered).then(|| text.to_string());
        }
    }

    /// A card of the export panel that folds; the settings remember which are
    /// folded by `id`. Folded, it says what is chosen in it (`summary`).
    /// Returns how far it is open.
    fn card(
        &mut self,
        ui: &mut Ui,
        id: &str,
        title: &str,
        summary: &Summary,
        side: impl FnOnce(&mut Ui),
        add: impl FnOnce(&mut Self, &mut Ui, f32),
    ) -> anim::Fold {
        let mut open = self.config.card_open(id);
        let fold = widgets::section(ui, id, title, &mut open, summary, side, |ui, w| {
            add(self, ui, w)
        });
        self.config.set_card_open(id, open);
        fold
    }

    /// «Точный · H.264», «Обычный · 15 к/с · 480»: WebM's codec is in the
    /// format's name, and the fast mode copies what there is.
    fn mode_summary(&self, mode: ExportMode) -> String {
        let format = self.config.output_format;
        let modes = modes_for(format);
        let name = modes.iter().find(|m| m.0 == mode).unwrap_or(&modes[0]).1;
        let mut parts = vec![t(name).to_string()];
        match format {
            OutputFormat::Mp4 if mode != ExportMode::Fast => {
                parts.push(codec_name(self.config.codec).into());
            }
            OutputFormat::Gif => {
                let fps = self.config.gif_fps;
                parts.push(tr!("unit.fps_short", value = fps));
                parts.push(match self.config.gif_width {
                    0 => t("gif.original").to_string(),
                    px => tr!("unit.px", value = px),
                });
            }
            _ => {}
        }
        parts.join(" · ")
    }

    /// «1080p · 60 к/с · 8 Мбит/с»: what «Видео» comes to.
    fn video_summary(&self, info: &MediaInfo) -> String {
        let Some(doc) = &self.doc else {
            return String::new();
        };
        let out = export::precise_out(info, &self.export_settings(doc));
        let mbps = i18n::decimal_trimmed(f64::from(out.video_kbps) / 1000.0, 1);
        [
            format!("{}p", out.width.min(out.height)),
            tr!("unit.fps_short", value = i18n::decimal_trimmed(out.fps, 2)),
            tr!("unit.mbps", value = mbps),
        ]
        .join(" · ")
    }

    /// «В одну дорожку · 2 из 3», «раздельно · …», «без звука»; for a file
    /// with one track, only whether it is on.
    fn audio_summary(&self) -> String {
        let Some(doc) = &self.doc else {
            return String::new();
        };
        let all = doc.media.info.audio.len();
        let on = doc.tracks.iter().take(all).filter(|s| s.enabled).count();
        let precise = self.config.mode == ExportMode::Precise;
        if on == 0 || (precise && !self.config.precise.audio) {
            return t("plan.no_audio").into();
        }
        let count = tr!("panels.sum_tracks", on = on, all = all);
        if all < 2 {
            return count;
        }
        let how = match self.config.audio_mode {
            AudioMode::Mix => t("panels.sum_mix"),
            AudioMode::Separate => t("panels.sum_separate"),
        };
        format!("{how} · {count}")
    }

    /// «≈ 18,4 МБ · Clips»: the expected size and the folder, or how many.
    fn result_summary(&self, status: &SizeStatus) -> String {
        let ticked = self.ticked_dirs();
        let folder = match ticked.as_slice() {
            [] => t("folders.none_ticked").to_string(),
            [one] => one.file_name().map_or_else(
                || one.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            many => folders(many.len()),
        };
        format!("{} · {folder}", status.size)
    }

    /// Why a file of this length would not fit the limit even in «Под
    /// размер», with the longest numbers a cut of it can give.
    fn longest_refusal(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let info = &doc.media.info;
        let limit = self.config.size_limit_mb;
        let settings = self.export_settings(doc);
        let refusal = estimate::fit_refusal(info, &settings, 0.0, info.duration, limit)?;
        Some(export::explain_refusal(refusal, limit))
    }

    /// Lines kept under the mode for what may be said about some cut of this
    /// file: that it is too long for the limit, or for a GIF.
    fn cut_warning_rows(&self, ui: &Ui, w: f32) -> usize {
        let Some(doc) = &self.doc else { return 0 };
        let mut texts = Vec::new();
        if self.config.show_size_limit
            && let Some(why) = self.longest_refusal()
        {
            texts.push(tr!("size.not_even_fit", why = why));
        }
        if self.config.output_format == OutputFormat::Gif
            && doc.media.info.duration > export::GIF_LONG_SECS
        {
            texts.push(t("gif.long").to_string());
        }
        let rows = texts.iter().map(|text| widgets::note_rows(ui, text, w));
        rows.max().unwrap_or(0)
    }

    /// Under the limit in «Под размер»: the bitrate and size it comes to,
    /// what was lowered for it or that it will look bad; or why it cannot be.
    /// As high for every cut of the file.
    fn fit_notes_ui(&mut self, ui: &mut Ui, w: f32, status: &SizeStatus) {
        let Some(doc) = &self.doc else { return };
        let info = &doc.media.info;
        let limit = self.config.size_limit_mb;
        let gif = self.config.output_format == OutputFormat::Gif;
        let rows = |text: &str| widgets::note_rows(ui, text, w);
        // The longest of each that this file can give.
        let (body, notes) = if gif {
            let long = info.duration > export::GIF_LONG_SECS;
            (1, if long { rows(t("gif.long")) } else { 0 })
        } else {
            let (width, height) = info.video.display_size();
            let longest = sizefit::Plan {
                limit_bytes: 0,
                target_bytes: 0,
                total_kbps: 0.0,
                audio_kbps_per_track: 320,
                audio_tracks: export::audio_outputs(info, &self.export_settings(doc)),
                video_kbps: 99_999,
                width,
                height,
                fps: info.video.fps(),
                scaled: true,
                fps_reduced: true,
                low_quality: false,
                capped: false,
                expected_bytes: (limit * sizefit::MB) as u64,
            };
            let capped = sizefit::Plan {
                scaled: false,
                fps_reduced: false,
                capped: true,
                ..longest
            };
            (
                rows(&plan_text(&longest, info.duration, limit)),
                rows(&plan_notes(&longest, info).join(" "))
                    .max(rows(&plan_notes(&capped, info).join(" ")))
                    .max(rows(t("size.low_quality"))),
            )
        };
        let refusal = self.longest_refusal().map_or(0, |why| rows(&why));
        let both = (body + notes).max(refusal);
        match &status.plan {
            Some(plan) => {
                ui.spacing_mut().item_spacing.y = 0.0;
                widgets::note(ui, plan, body, w, MUTED);
                // The resolution and the rate are in the lines above.
                match &status.warning {
                    Some(bad) => widgets::note(ui, bad, both - body, w, TEXT),
                    None => widgets::note(ui, &status.plan_notes, both - body, w, MUTED),
                }
            }
            None => {
                let why = status.warning.as_deref().unwrap_or_default();
                widgets::note(ui, why, both, w, TEXT);
            }
        }
    }

    fn export_settings_ui(&mut self, ui: &mut Ui, status: &SizeStatus) {
        let detection = lock(&self.encoders).clone();
        let Some(doc) = &self.doc else { return };
        let info = doc.media.info.clone();
        let dir = self.config.usable_export_dir().map(Path::to_path_buf);
        // What the next cut will be called.
        let container = export::container_for(&info, &self.export_settings(doc));
        let plan = self.planned_name(doc, None, dir.as_deref(), container);
        // The setting's template alone, without a name typed over it.
        let template_name = self
            .planned_name(
                doc,
                Some(&self.config.name_template),
                dir.as_deref(),
                container,
            )
            .name;
        let target = match &dir {
            Some(d) => export::output_path_base(d, &plan.name, container, Path::exists),
            None => export::output_path_base(Path::new(""), &plan.name, container, |_| false),
        };
        let file_name = file_name(&target);
        let taken = dir.as_ref().is_some_and(|d| {
            d.join(format!("{}.{}", plan.name, container.extension()))
                .exists()
        });
        // MP4, WebM or GIF: the last one chosen.
        let format = self.config.output_format;
        self.card(
            ui,
            "format",
            t("panels.format"),
            &Summary::new(format_name(format)),
            |_| {},
            |app, ui, w| {
                format_tabs(ui, &mut app.config.output_format, Some(w));
            },
        );
        // Only what the chosen mode uses: no greyed-out leftovers.
        let mut mode = self.config.mode;
        let modes = modes_for(format);
        let title = if mode == ExportMode::Fast || format != OutputFormat::Mp4 {
            t("panels.mode")
        } else {
            t("panels.mode_format")
        };
        let warn = |ui: &mut Ui| {
            if let Some(warning) = &status.codec_warning {
                widgets::text(ui, warning, theme::font(theme::SIZE_CAPTION), TEXT);
            }
        };
        // What comes and goes with the cut: folded, a sign in the title.
        let mode_summary = Summary {
            text: self.mode_summary(mode),
            warning: status
                .warning
                .clone()
                .filter(|_| mode != ExportMode::FitSize),
        };
        let fold = self.card(
            ui,
            "mode",
            title,
            &mode_summary,
            |_| {},
            |app, ui, w| {
                mode_tabs(ui, &mut mode, modes, Some(w));
                match (format, mode) {
                    (OutputFormat::Gif, _) => app.gif_ui(ui, w),
                    (OutputFormat::WebM, ExportMode::Precise) => app.preset_row_ui(ui, w, None),
                    (OutputFormat::WebM, _) => {}
                    (_, ExportMode::Precise) => {
                        app.preset_row_ui(ui, w, Some(detection.as_ref()));
                        app.encoder_ui(ui, w, detection.as_ref(), None);
                    }
                    (_, ExportMode::FitSize) => {
                        column(ui, w, t("panels.codec"), |ui| {
                            codec_combo(
                                ui,
                                "fit-codec",
                                &mut app.config.codec,
                                w,
                                detection.as_ref(),
                            )
                        });
                        let how = if app.av1_on_cpu().is_some() {
                            t("panels.cpu_av1_one_pass")
                        } else if app.resolved_encoder().encoder == Encoder::Cpu {
                            t("panels.cpu_two_pass")
                        } else {
                            t("panels.gpu_one_pass")
                        };
                        app.encoder_ui(ui, w, detection.as_ref(), Some(how));
                    }
                    (_, ExportMode::Fast) => {}
                }
                warn(ui);
                // Drawn for the mode of this frame, as the card under it.
                if app.config.mode != ExportMode::FitSize {
                    let text = status.warning.as_deref().unwrap_or_default();
                    let rows = app.cut_warning_rows(ui, w);
                    let rows = rows.max(widgets::note_rows(ui, text, w));
                    widgets::note(ui, text, rows, w, TEXT);
                }
            },
        );
        // A warning is not folded away with its card.
        if status.codec_warning.is_some() {
            anim::unfold(ui, "mode-warning", fold.back(), 0.0, warn);
        }
        // A GIF has no precise settings: its width and rate are above.
        match mode {
            ExportMode::Precise if format != OutputFormat::Gif => {
                let (differs, hint) = self.as_source(&info);
                let mut reset = false;
                let summary = Summary::new(self.video_summary(&info));
                self.card(
                    ui,
                    "video",
                    t("panels.video"),
                    &summary,
                    |ui| {
                        reset = ui
                            .add_enabled_ui(differs, |ui| {
                                widgets::action_link(ui, t("precise.reset"))
                            })
                            .inner
                            .on_hover_text(&hint)
                            .on_disabled_hover_text(&hint)
                            .clicked();
                    },
                    |app, ui, w| app.precise_ui(ui, &info, w),
                );
                if reset {
                    self.config.precise = PreciseSettings::default();
                    self.custom_fps = false;
                }
            }
            ExportMode::Precise => {}
            ExportMode::FitSize => {
                let limit = export::format_mb(self.config.size_limit_mb);
                let summary = Summary {
                    text: tr!("unit.mb", value = limit),
                    warning: status.warning.clone(),
                };
                self.card(
                    ui,
                    "size",
                    t("panels.file_size"),
                    &summary,
                    |_| {},
                    |app, ui, w| {
                        widgets::field_label(ui, t("panels.limit_mb"));
                        limit_switch(
                            ui,
                            &mut app.config,
                            &mut app.custom_limit,
                            w,
                            widgets::TABS_H,
                        );
                        app.fit_notes_ui(ui, w, status);
                    },
                );
            }
            ExportMode::Fast => {}
        }

        // A GIF has no sound: no tracks to choose.
        if !info.audio.is_empty() && format != OutputFormat::Gif {
            let track_hints: Vec<String> = (0..info.audio.len())
                .map(|k| match k {
                    0 => self.hint(t("panels.track_hint"), Action::MuteGame),
                    1 => self.hint(t("panels.track_hint"), Action::MuteMic),
                    _ => t("panels.track_hint").into(),
                })
                .collect();
            let mut gains = false;
            let unit = self.config.volume_unit;
            let mut open = self.config.card_open("audio");
            let summary = Summary::new(self.audio_summary());
            let audio_mode = &mut self.config.audio_mode;
            let Some(doc) = &mut self.doc else { return };
            let peaks: Vec<Option<f32>> = {
                let waveform = lock(&doc.media.waveform);
                (0..info.audio.len())
                    .map(|k| {
                        waveform
                            .tracks
                            .get(k)
                            .map(|t| t.loudest())
                            .filter(|&p| p > 0.0)
                    })
                    .collect()
            };
            widgets::section(
                ui,
                "audio",
                t("panels.audio"),
                &mut open,
                &summary,
                |_| {},
                |ui, _| {
                    if info.audio.len() >= 2 {
                        widgets::radio_value(ui, audio_mode, AudioMode::Mix, t("panels.mix"))
                            .on_hover_text(t("panels.mix_hint"));
                        widgets::radio_value(
                            ui,
                            audio_mode,
                            AudioMode::Separate,
                            t("panels.separate"),
                        )
                        .on_hover_text(t("panels.separate_hint"));
                    }
                    // Name 80 wide, the slider in between, the value in its own column.
                    for (k, stream) in info.audio.iter().enumerate() {
                        let Some(setting) = doc.tracks.get_mut(k) else {
                            continue;
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (name_rect, _) =
                                ui.allocate_exact_size(vec2(TRACK_NAME_W, 22.0), Sense::hover());
                            let mut name = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(name_rect)
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            let color = if setting.enabled { TEXT } else { DIM };
                            if widgets::text_truncated(
                                &mut name,
                                stream.label(k),
                                theme::font(theme::SIZE_BODY),
                                color,
                            )
                            .interact(Sense::click())
                            .on_hover_text(&track_hints[k])
                            .clicked()
                            {
                                setting.enabled = !setting.enabled;
                                gains = true;
                            }
                            let mut gain = setting.volume;
                            if widgets::volume(
                                ui,
                                ("panel-volume", k),
                                &mut gain,
                                ui.available_width(),
                                !setting.enabled,
                                unit,
                                peaks[k],
                                true,
                            )
                            .changed()
                            {
                                setting.volume = gain.clamp(0.0, framecut_core::gain::max_gain());
                                gains = true;
                            }
                        });
                        // Louder than the source: the peaks would go past full
                        // scale; the export's limiter holds them, at a cost.
                        if setting.enabled
                            && framecut_core::gain::may_clip(setting.volume, peaks[k])
                        {
                            widgets::hint(ui, t("panels.volume_clips"));
                        }
                    }
                    let why = t("panels.audio_soon");
                    let mut off = false;
                    for label in [t("panels.level_mic"), t("panels.duck_game")] {
                        ui.add_enabled_ui(false, |ui| widgets::checkbox(ui, &mut off, label, TEXT))
                            .inner
                            .on_disabled_hover_text(why);
                    }
                },
            );
            if gains {
                self.player.set_gains(&doc.gains());
            }
            self.config.set_card_open("audio", open);
        }

        // What the name field shows, as the names above were made from it.
        let in_field = self
            .config
            .export_name
            .clone()
            .unwrap_or_else(|| template_name.clone());
        // A template with the cut's times makes a new name on every step, and
        // now and then one that is taken: room for the line about it.
        let name_line =
            self.config.export_name.is_none() && export::names_the_cut(&self.config.name_template);
        let summary = Summary::new(self.result_summary(status));
        let fold = self.card(
            ui,
            "result",
            t("panels.result"),
            &summary,
            |_| {},
            |app, ui, w| {
                widgets::field_label(ui, t("panels.file_name"));
                app.name_field_ui(ui, w, &template_name, container);
                // Only when the file is called something else than the field says.
                if name_differs(&in_field, &file_name, container.extension()) {
                    let font = theme::font(theme::SIZE_CAPTION);
                    let saved_as = tr!("panels.saved_as", file = file_name);
                    let shown = widgets::fit_end(ui, &saved_as, &font, w);
                    let mut about = vec![match &dir {
                        Some(d) => d.join(&file_name).display().to_string(),
                        None => file_name.clone(),
                    }];
                    if plan.changed {
                        about.push(t("panels.bad_chars").into());
                    }
                    if taken {
                        about.push(t("panels.file_exists").into());
                    }
                    widgets::text(ui, shown, font, MUTED).on_hover_text(about.join("\n"));
                } else if name_line {
                    let font = theme::font(theme::SIZE_CAPTION);
                    let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
                    ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
                }
                if app.config.export_name.is_some()
                    && widgets::action_link(ui, t("panels.back_to_template"))
                        .on_hover_text(tr!(
                            "panels.back_to_template_hint",
                            template = app.config.name_template.as_str()
                        ))
                        .clicked()
                {
                    app.config.export_name = None;
                    app.name_edit.clear();
                }
                ui.add_space(2.0);
                app.folders_ui(ui, w);
                ui.add_space(2.0);
                widgets::checkbox(
                    ui,
                    &mut app.config.auto_copy_to_clipboard,
                    t("panels.auto_copy"),
                    TEXT,
                )
                .on_hover_text(t("panels.auto_copy_hint"));
                widgets::checkbox(
                    ui,
                    &mut app.config.trash_source_after_export,
                    t("export.trash_source"),
                    TEXT,
                )
                .on_hover_text(t("set.trash_source_desc"));
            },
        );
        // Why «Экспорт» waits is not folded away either.
        if !self.folders_ready() {
            anim::unfold(ui, "result-folders", fold.back(), 0.0, |ui| {
                widgets::text(
                    ui,
                    t("folders.pick_one"),
                    theme::font(theme::SIZE_CAPTION),
                    TEXT,
                );
            });
        }
        self.set_export_mode(mode);
    }

    /// "≈ 18,4 МБ", whether it fits, the bar, the room left and the time;
    /// `slot_h` is left under it for «Экспорт».
    /// Returns whether «Подогнать под лимит» was clicked.
    fn summary_ui(&mut self, ui: &mut Ui, width: f32, s: &SizeStatus, slot_h: f32) -> bool {
        // A line with a light shadow rising from it: the settings pass under.
        let top = ui.cursor().min.y + 4.0;
        let across = ui.max_rect().x_range();
        let rise = Rect::from_x_y_ranges(across, (top - 10.0)..=top);
        widgets::gradient(ui.painter(), rise, egui::Color32::TRANSPARENT, theme::LIFT);
        theme::hline(ui.painter(), across, top, theme::LINE);
        ui.add_space(16.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        widgets::tabular_text(ui, &s.size, theme::semibold(theme::SIZE_TITLE), TEXT)
            .on_hover_text(&s.hover);
        let mut fit = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if s.limit.is_some() {
                limit_dot(ui, s.fits);
            }
            let before = s.before.trim_start_matches(" · ");
            let text = match &s.limit {
                Some(limit) => format!("{before}{limit}{}", s.after),
                None => s.after.trim_start_matches(" · ").to_string(),
            };
            widgets::tabular_truncated(ui, text, theme::font(theme::SIZE_BODY), MUTED);
        });
        // The bar, the room left and the link in one place, as high with and
        // without them: the time under them does not move with the cut.
        let below = ui.cursor().min.y;
        if let (Some(used), Some(spare)) = (s.used, s.spare) {
            widgets::progress(ui, used as f32, width);
            let text = if spare >= 0.0 {
                tr!("size.spare", size = size_text(spare as u64))
            } else {
                tr!("size.excess", size = size_text((-spare) as u64))
            };
            widgets::tabular_text(ui, text, theme::font(theme::SIZE_CAPTION), MUTED);
            if let Some(Ok(())) = &s.fit_link
                && !s.fits
            {
                fit = widgets::link_sized(ui, t("size.fit_link"), true, theme::SIZE_CAPTION)
                    .on_hover_text(t("size.fit_link_hint"))
                    .clicked();
            }
        }
        let link = self.config.mode != ExportMode::FitSize && self.config.show_size_limit;
        let place = if link { LIMIT_LINK_H } else { LIMIT_H };
        ui.add_space((below + place - ui.cursor().min.y).max(0.0));
        // «Около 40 с · кодирует NVIDIA»; while saving, how long is left.
        let saving = self.saving_line();
        if let Some(text) = saving.or_else(|| self.time_text(ui.ctx())) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), Icon::Clock, r.center(), 13.0, MUTED);
                widgets::tabular_truncated(ui, text, theme::font(theme::SIZE_CAPTION), MUTED)
                    .on_hover_text(t("timing.hint"));
            });
        }
        let left = ui.available_height() - slot_h - 2.0;
        if left > 0.0 {
            ui.add_space(left);
        }
        fit
    }
}

/// The card of the only fragment, the selection: as high as what is in it.
fn fragment_card(ui: &mut Ui, (start, end): (f64, f64), duration: f64, size: Option<&str>) {
    let card = egui::Frame::new()
        .fill(theme::ROW_SEL)
        .corner_radius(theme::R)
        .inner_margin(egui::Margin::symmetric(12, 8));
    card.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.spacing_mut().interact_size.y = FRAGMENT_LINE_H;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let accent = theme::acc(ui.ctx());
            widgets::text(ui, "1", theme::semibold(theme::SIZE_BODY), accent);
            widgets::tabular_text(
                ui,
                format!("{} – {}", timecode(start), timecode(end)),
                theme::font(theme::SIZE_BODY),
                TEXT,
            );
        });
        // The size stays in its place while the length changes.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let font = theme::font(theme::SIZE_CAPTION);
            let longest = seconds_text(duration);
            widgets::tabular_cell(
                ui,
                &seconds_text(end - start),
                &longest,
                font.clone(),
                MUTED,
            );
            if let Some(size) = size {
                widgets::tabular_text(ui, format!(" · {size}"), font, MUTED);
            }
        });
        let mut on = true;
        ui.add_enabled_ui(false, |ui| {
            widgets::checkbox(ui, &mut on, t("panels.include"), MUTED)
        })
        .response
        .on_disabled_hover_text(t("panels.multi_soon"));
    });
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Role, pos2};
    use framecut_core::config::Config;
    use framecut_core::i18n::Lang;

    use super::super::uitest::Screen;
    use super::*;

    /// The files panel in the smallest window that shows it and in a big
    /// one, at each scale of the interface and in each language: everything
    /// of the fragment is inside its card, as far from the top as from the
    /// bottom, and the block fits under a long list of files.
    #[test]
    fn the_fragments_card_holds_all_that_is_in_it() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for length in [60, 4000] {
                    let mut s = Screen::new(
                        vec2(1920.0, 1080.0),
                        Config {
                            show_panels: true,
                            panel_left_w: 160.0,
                            panel_right_w: 160.0,
                            mode: ExportMode::FitSize,
                            size_limit_mb: 1.0,
                            ..Config::default()
                        },
                    );
                    s.open_video_of(length);
                    let mins = s.app.minimums();
                    let whole = f64::from(length);
                    for scale in [50, 75, 100, 125, 150, 175, 200] {
                        s.app.config.ui_scale = scale;
                        for (size, files) in [
                            (vec2(mins.both_from(), mins.full.y), 0),
                            (vec2(mins.both_from(), mins.full.y), 200),
                            (vec2(1920.0, 1080.0), 200),
                        ] {
                            s.resize(size);
                            s.app.browser.fill(files);
                            // A size, one that no settings can fit, none.
                            for cut in [(0.0, 5.0), (0.0, whole), (whole / 2.0, whole / 2.0)] {
                                s.app.doc.as_mut().unwrap().sel = cut;
                                s.draw();
                                let about =
                                    format!("{lang:?} {scale} % {size:?} {files} files {cut:?}");
                                fragment_fits(&s, &about);
                            }
                        }
                    }
                }
            });
        }
    }

    fn fragment_fits(s: &Screen, about: &str) {
        let panel = s.app.browser_rect.expect(about);
        let in_panel = |x: &&(String, Rect, Rect)| panel.contains(x.1.center());
        let times = s.texts.iter().filter(in_panel);
        let times = times.clone().find(|x| x.0.contains(" – ")).expect(about).1;
        let card = s.around(times, theme::R).expect(about);
        let include = s.one(Role::CheckBox, t("panels.include")).rect;
        let inside = card.shrink2(vec2(12.0, 8.0)).expand(0.5);
        assert!(inside.contains_rect(include), "{about}: {include} {card}");
        // The number, the times, the length, the size, the checkbox's name:
        // each whole and inside.
        let lines: Vec<_> = s
            .texts
            .iter()
            .filter(in_panel)
            .filter(|x| card.contains(x.1.center()))
            .collect();
        assert_eq!(lines.len(), 5, "{about}: {lines:?}");
        for (text, rect, seen) in &lines {
            assert!(inside.contains_rect(*rect), "{about}: {text} {rect} {card}");
            assert_eq!(rect, seen, "{about}: {text}");
        }
        // The first line as far from the top as the last from the bottom.
        let (above, below) = (
            times.center().y - card.top(),
            card.bottom() - include.center().y,
        );
        assert!((above - below).abs() < 1.0, "{about}: {above} {below}");
        // Under it both links, the lower one at the panel's bottom.
        let add = s.one(Role::Link, t("panels.add_from_selection")).rect;
        let show = s.one(Role::Link, t("common.show_in_explorer")).rect;
        assert!(add.top() >= card.bottom(), "{about}: {add} {card}");
        assert!(show.top() >= add.bottom() + 17.0, "{about}: {show} {add}");
        let left = panel.bottom() - theme::PAD_SIDE - show.bottom();
        assert!((-0.5..2.0).contains(&left), "{about}: {show} {panel}");
    }

    /// The export panel of an open file, in the precise mode.
    fn screen(width: f32) -> Screen {
        let config = Config {
            mode: ExportMode::Precise,
            panel_right_w: width,
            ..Config::default()
        };
        let mut s = Screen::new(vec2(1600.0, 2400.0), config);
        s.open_video();
        s.draw();
        s
    }

    #[test]
    fn preset_and_codec_share_a_line() {
        for width in [200.0, 297.0, 460.0] {
            let (preset, codec) = preset_widths(width, true);
            assert!((preset + codec + PLUS_W + 2.0 * PRESET_GAP - width).abs() < 0.01);
            assert!((preset / (preset + codec) - 0.55).abs() < 0.01);
            assert_eq!(
                preset_widths(width, false),
                (width - PLUS_W - PRESET_GAP, 0.0)
            );
        }
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                // The least width the panel goes to, and the most.
                for width in [0.0, 520.0] {
                    let mut s = screen(width);
                    let long = "Очень длинное название пресета, которое никуда не поместится";
                    s.app.config.precise.video_mbps = Some(3.0);
                    s.app.config.save_precise_preset(long);
                    s.draw();
                    let preset = s.one(Role::ComboBox, long).rect;
                    let codec = s.one(Role::ComboBox, "H.264").rect;
                    let plus = s.one(Role::Button, t("presets.save_hint")).rect;
                    // The frame rate is the list on the right of the first line.
                    let fps = s
                        .all(Role::ComboBox, t("precise.original_f"))
                        .into_iter()
                        .map(|c| c.rect)
                        .max_by(|a, b| (a.right() - a.top()).total_cmp(&(b.right() - b.top())))
                        .unwrap();
                    let what = format!("{lang:?} {width}: {preset:?} {codec:?} {plus:?} {fps:?}");
                    for r in [codec, plus] {
                        assert!((r.top() - preset.top()).abs() < 0.6, "{what}");
                        assert!((r.height() - preset.height()).abs() < 0.6, "{what}");
                    }
                    assert!(preset.right() < codec.left(), "{what}");
                    assert!(codec.right() < plus.left(), "{what}");
                    assert!((plus.right() - fps.right()).abs() <= 1.5, "{what}");
                    // Room for the longest codec name beside its arrow.
                    assert!(codec.width() >= 80.0, "{what}");
                    // «Как у исходника»: in the title above, to the same edge.
                    let source = s.one(Role::Link, t("precise.reset")).rect;
                    assert!(
                        (source.right() - fps.right()).abs() <= 1.5,
                        "{source:?} {what}"
                    );
                    let title = s.one(Role::Button, t("panels.video")).rect;
                    assert!(title.contains_rect(source), "{title:?} {source:?}");
                }
            });
        }
    }

    #[test]
    fn a_card_folds_by_its_title_and_stays_folded() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            let title = |s: &Screen| s.one(Role::Button, t("panels.video")).rect;
            let open_h = title(&s);
            assert_eq!(s.all(Role::ComboBox, t("precise.original_f")).len(), 1);
            // The far end of the line, left of «Как у исходника», will do.
            let link = s.one(Role::Link, t("precise.reset"));
            assert!(!link.enabled);
            s.click(pos2(link.rect.left() - 20.0, open_h.center().y));
            assert_eq!(s.app.config.folded_cards, ["video"]);
            assert!(s.all(Role::ComboBox, t("precise.original_f")).is_empty());
            s.click(title(&s).left_center() + vec2(18.0, 0.0));
            assert!(s.app.config.folded_cards.is_empty());
            // «Как у исходника» greyed out, then not: never folds.
            s.click(s.one(Role::Link, t("precise.reset")).rect.center());
            assert!(s.app.config.folded_cards.is_empty());
            s.app.config.precise.video_mbps = Some(3.0);
            s.draw();
            s.click(s.one(Role::Link, t("precise.reset")).rect.center());
            assert_eq!(s.app.config.precise, PreciseSettings::default());
            assert!(s.app.config.folded_cards.is_empty());
            // Every card of this mode folds to its title alone.
            for (id, name) in [
                ("format", "panels.format"),
                ("mode", "panels.mode_format"),
                ("audio", "panels.audio"),
                ("result", "panels.result"),
            ] {
                let r = s.one(Role::Button, t(name)).rect;
                s.click(r.center());
                assert!(!s.app.config.card_open(id), "{id}");
            }
            assert!(s.all(Role::ComboBox, "H.264").is_empty());
            assert!(s.all(Role::CheckBox, t("panels.auto_copy")).is_empty());
        });
    }

    /// Everything below «Видео» goes with it, a little every frame, while
    /// what is in it keeps its place and width.
    #[test]
    fn a_card_runs_open_and_shut() {
        const FRAME: f64 = 0.016;
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            let video = |s: &Screen| s.one(Role::Button, t("panels.video")).rect;
            let audio = |s: &Screen| s.one(Role::Button, t("panels.audio")).rect.top();
            let export = |s: &Screen| s.one(Role::Button, t("export.button")).rect;
            let lists = |s: &Screen| -> Vec<Rect> {
                let all = s.all(Role::ComboBox, t("precise.original_f"));
                all.into_iter().map(|c| c.rect).collect()
            };
            let head = video(&s).left_center() + vec2(18.0, 0.0);
            // The summary at one height: its line about the time comes by the
            // clock, and with «Подогнать под лимит» it is longer than its place.
            s.app.config.size_limit_mb = 1000.0;
            s.draw();
            let (open, inside, button) = (audio(&s), lists(&s), export(&s));
            s.click(head);
            let shut = audio(&s);
            assert!(open - shut > 100.0, "{open} {shut}");
            assert!(lists(&s).is_empty());
            s.click(head);
            assert_eq!(audio(&s), open, "without motion: at once");

            s.app.config.animations = true;
            s.app.system_anim = true;
            // Cubic ease-out over 160 ms: no frame goes further than this.
            let most = (open - shut) * 3.0 * 0.016 / 0.16 + 1.0;
            let run = |s: &mut Screen, to: f32, frames: usize| {
                let mut at = audio(s);
                let mut steps = Vec::new();
                for _ in 0..frames {
                    s.frame_after(FRAME, Vec::new());
                    let next = audio(s);
                    let step = next - at;
                    assert!(step.abs() <= most, "{step} of {most}");
                    assert!(step * (to - at) >= 0.0, "back by {step}");
                    let now = lists(s);
                    assert!(now.is_empty() || now == inside, "{now:?} {inside:?}");
                    assert_eq!(export(s), button, "the button stays");
                    steps.push(step.abs());
                    at = next;
                }
                steps
            };
            // Shut: nothing moves on the click itself, the last steps are the least.
            s.press(head);
            assert_eq!(audio(&s), open);
            let steps = run(&mut s, shut, 12);
            assert_eq!(audio(&s), shut);
            assert!(steps[0] > steps[5] && steps[9] < 2.0, "{steps:?}");
            assert_eq!(steps[10..], [0.0, 0.0], "{steps:?}");
            // Open again.
            s.press(head);
            assert_eq!(audio(&s), shut);
            run(&mut s, open, 12);
            assert_eq!(audio(&s), open);
            // Turned round after four frames: from where it is.
            s.frame_after(FRAME, vec![egui::Event::PointerMoved(head)]);
            let button = |pressed| egui::Event::PointerButton {
                pos: head,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            s.frame_after(FRAME, vec![button(true), button(false)]);
            run(&mut s, shut, 4);
            let midway = audio(&s);
            assert!(midway < open && midway > shut);
            s.frame_after(FRAME, vec![button(true), button(false)]);
            assert!(s.app.config.card_open("video"));
            assert!((audio(&s) - midway).abs() <= most, "{midway} {}", audio(&s));
            run(&mut s, open, 12);
            assert_eq!(audio(&s), open);
            // Windows' own animations are off: at once.
            s.app.system_anim = false;
            s.press(head);
            assert_eq!(audio(&s), shut);
        });
    }

    /// Folded since the start: folded on the first frame, and the first
    /// opening runs like any other.
    #[test]
    fn a_card_folded_since_the_start_opens_smoothly() {
        i18n::scoped(Lang::Ru, || {
            let config = Config {
                mode: ExportMode::Precise,
                folded_cards: vec!["video".into()],
                ..Config::default()
            };
            let mut s = Screen::new(vec2(1600.0, 2400.0), config);
            s.app.config.animations = true;
            s.open_video();
            s.app.system_anim = true;
            let audio = |s: &Screen| s.one(Role::Button, t("panels.audio")).rect.top();
            let shut = audio(&s);
            assert!(s.all(Role::ComboBox, t("precise.original_f")).is_empty());
            s.press(s.one(Role::Button, t("panels.video")).rect.left_center() + vec2(18.0, 0.0));
            assert_eq!(audio(&s), shut, "the click only measures");
            s.frame_after(0.016, Vec::new());
            let first = audio(&s) - shut;
            s.frame_after(0.144, Vec::new());
            let all = audio(&s) - shut;
            assert!(
                all > 100.0 && (first / all - 0.271).abs() < 0.02,
                "{first} of {all}"
            );
        });
    }

    #[test]
    fn tab_passes_folded_cards_by() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            s.app.config.animations = true;
            // Tab hides the side panels until it is given another key.
            s.app.config.keybinds.set(Action::TogglePanels, None);
            let video = s.one(Role::Button, t("panels.video")).rect;
            // How many stops are inside: whatever is in the panel between the
            // two titles, or cut off already.
            let round = |s: &mut Screen| {
                let inside: Vec<Rect> = s
                    .controls()
                    .into_iter()
                    .filter(|r| {
                        let audio = s.one(Role::Button, t("panels.audio")).rect;
                        r.left() > 1100.0 && r.top() > video.bottom() && r.top() < audio.top()
                    })
                    .collect();
                let at: Vec<Rect> = (0..150).filter_map(|_| s.tab()).collect();
                let title = |r: &&Rect| (r.top() - video.top()).abs() < 1.0;
                assert!(at.iter().any(|r| title(&r)), "the title");
                at.iter().filter(|r| inside.contains(r)).count()
            };
            assert!(round(&mut s) > 0, "open: Tab goes in");
            s.app.system_anim = true;
            s.press(video.left_center() + vec2(18.0, 0.0));
            // While it folds as well (0.3 s, 2 ms a Tab).
            assert_eq!(round(&mut s), 0);
        });
    }

    /// Cuts of a file of `length` seconds, from one frame to all of it.
    fn cuts(length: f64) -> Vec<(f64, f64)> {
        let mut cuts = vec![(0.0, length), (0.0, 1.0 / 60.0), (length / 3.0, length)];
        for k in 1..11 {
            let part = length * f64::from(k * k) / 110.0;
            cuts.push((0.0, part));
            cuts.push((length - part * 1.013, length));
        }
        cuts
    }

    /// The handles moved: whatever can be pressed stays where it was.
    #[test]
    fn nothing_moves_while_the_cut_changes() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for (length, size) in [
                    (60, vec2(1920.0, 1080.0)),
                    (60, vec2(1300.0, 1000.0)),
                    (4000, vec2(1600.0, 1400.0)),
                    (4000, vec2(2300.0, 1400.0)),
                ] {
                    for (panels, format, mode) in [
                        (true, OutputFormat::Mp4, ExportMode::Precise),
                        (true, OutputFormat::Mp4, ExportMode::FitSize),
                        (true, OutputFormat::Mp4, ExportMode::Fast),
                        (true, OutputFormat::WebM, ExportMode::FitSize),
                        (true, OutputFormat::Gif, ExportMode::Fast),
                        (true, OutputFormat::Gif, ExportMode::FitSize),
                        (false, OutputFormat::Mp4, ExportMode::Precise),
                        (false, OutputFormat::Mp4, ExportMode::FitSize),
                    ] {
                        let config = Config {
                            mode,
                            output_format: format,
                            show_panels: panels,
                            size_limit_mb: 20.0,
                            show_size_limit: true,
                            show_keyframes: false,
                            ..Config::default()
                        };
                        let mut s = Screen::new(size, config);
                        s.open_video_of(length);
                        still(&mut s, f64::from(length));
                    }
                }
            });
        }
    }

    fn still(s: &mut Screen, length: f64) {
        let mut seen: Vec<(String, Rect)> = Vec::new();
        let mut time = None;
        for cut in cuts(length) {
            s.app.doc.as_mut().unwrap().sel = cut;
            s.draw();
            // The limit is a word in the sentence about it («влезает в 20 МБ»,
            // «превышает лимит 20 МБ»), so it goes with the sentence.
            let mut now = s.places();
            now.retain(|p| p.0 != "Link 20 МБ" && p.0 != "Link 20 MB");
            for (name, rect) in &now {
                // Names are not unique: one of that name in the same place.
                let known: Vec<Rect> = seen.iter().filter(|p| p.0 == *name).map(|p| p.1).collect();
                let near = |r: &Rect| {
                    (r.min - rect.min).length() < 0.6 && (r.max - rect.max).length() < 0.6
                };
                assert!(
                    known.is_empty() || known.iter().any(near),
                    "{name} at {rect:?} for {cut:?} of {length}, {:?} {:?}: {known:?}",
                    s.app.config.mode,
                    s.app.config.output_format
                );
            }
            let new = now.into_iter().filter(|p| !seen.iter().any(|q| q.0 == p.0));
            let new: Vec<_> = new.collect();
            seen.extend(new);
            // «Выбрано» ends at one place, whole and over nothing.
            let word = tr!("view.selected", time = "");
            let chosen = s.texts.iter().find(|x| x.0.starts_with(&word)).unwrap();
            let end = *time.get_or_insert(chosen.1.right());
            assert!((chosen.1.right() - end).abs() < 1.5, "{chosen:?} {end}");
            for (name, rect) in s.places() {
                assert!(!rect.shrink(1.0).intersects(chosen.1), "{name} {chosen:?}");
            }
        }
    }

    /// The panel's texts under and beside the changing ones stay too.
    #[test]
    fn the_time_and_the_size_line_keep_their_places() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            s.app.config.size_limit_mb = 20.0;
            let mut at: Vec<[f32; 2]> = Vec::new();
            for sel in [(0.0, 2.0), (0.0, 19.0), (0.0, 60.0)] {
                s.app.doc.as_mut().unwrap().sel = sel;
                s.draw();
                let first = |start: &str| {
                    let found = s.texts.iter().find(|x| x.0.starts_with(start));
                    found.map(|x| x.1)
                };
                let line = ["влезает", "впритык", "превышает"]
                    .iter()
                    .find_map(|w| first(w));
                let spare = first("Запас").or(first("Сверх")).unwrap();
                at.push([line.unwrap().left(), spare.top()]);
            }
            for p in &at {
                assert!((p[0] - at[0][0]).abs() < 1.5, "{at:?}");
                assert!((p[1] - at[0][1]).abs() < 1.5, "{at:?}");
            }
        });
    }

    /// Short of room «Выбрано» loses its frames; the two toggles stay, and are
    /// icons in a wide window too.
    #[test]
    fn the_frames_are_left_out_and_the_toggles_stay() {
        i18n::scoped(Lang::Ru, || {
            let shown = |width: f32| {
                let config = Config {
                    show_panels: false,
                    ..Config::default()
                };
                let mut s = Screen::new(vec2(width, 900.0), config);
                s.open_video();
                s.app.doc.as_mut().unwrap().sel = (0.0, 43.9);
                s.draw();
                let text = s.texts.iter().find(|x| x.0.starts_with("Выбрано"));
                let checks = !s.all(Role::CheckBox, t("view.keyframes")).is_empty();
                assert!(checks, "{width}: no toggles");
                assert!(!s.texts.iter().any(|x| x.0 == t("view.keyframes")));
                text.unwrap().0.clone()
            };
            let whole = "Выбрано 43,9 с (2634 кадра)".to_string();
            let bare = "Выбрано 43,9 с".to_string();
            for width in [1900.0, 1150.0] {
                assert_eq!(shown(width), whole);
            }
            assert_eq!(shown(850.0), bare);
        });
    }

    /// Folded, a card says what is chosen in it; open, it does not.
    #[test]
    fn a_folded_card_says_what_is_chosen() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            let fold = |s: &mut Screen, id: &str, on: bool| {
                s.app.config.set_card_open(id, !on);
                s.draw();
            };
            let has = |s: &Screen, text: &str| !s.all(Role::Label, text).is_empty();
            for (id, title, text) in [
                ("format", "panels.format", "MP4"),
                ("mode", "panels.mode_format", "Точный · H.264"),
                ("video", "panels.video", "1080p · 60 к/с · 8 Мбит/с"),
                ("audio", "panels.audio", "в одну дорожку · 2 из 2"),
            ] {
                assert!(!has(&s, text), "{id} open");
                let open = s.one(Role::Button, t(title)).rect;
                fold(&mut s, id, true);
                let said = s.one(Role::Label, text).rect;
                let head = s.one(Role::Button, t(title)).rect;
                assert!(head.contains_rect(said), "{id}: {head:?} {said:?}");
                assert!((head.right() - 14.0 - said.right()).abs() < 1.5, "{id}");
                // The title's line is as high; only the room under it differs.
                assert!((said.center().y - (open.top() + 24.0)).abs() < 1.5, "{id}");
                fold(&mut s, id, false);
                assert!(!has(&s, text), "{id} open again");
            }
            // At once, whatever changes it.
            for id in ["format", "mode", "video", "audio", "result", "size"] {
                fold(&mut s, id, true);
            }
            s.app.config.codec = VideoCodec::H265;
            s.app.config.audio_mode = AudioMode::Separate;
            s.app.config.precise.short_side = Some(720);
            s.app.config.precise.fps = Some(30.0);
            s.app.doc.as_mut().unwrap().tracks[1].enabled = false;
            s.app.config.export_dirs = vec![config::ExportDir {
                path: "D:/Видео/Clips".into(),
                selected: true,
            }];
            s.draw();
            assert!(has(&s, "Точный · H.265") && has(&s, "раздельно · 1 из 2"));
            assert!(s.dump().contains("720p · 30 к/с · "), "{}", s.dump());
            let size = s.app.size_status().unwrap().size;
            let result = s.app.result_summary(&s.app.size_status().unwrap());
            assert!(result.starts_with(&size), "{result}");
            assert!(has(&s, &result), "{result}: {}", s.dump());
            s.app.doc.as_mut().unwrap().tracks[0].enabled = false;
            s.app.config.mode = ExportMode::FitSize;
            s.app.config.size_limit_mb = 25.0;
            s.draw();
            assert!(has(&s, "без звука") && has(&s, "25 МБ"));
            s.app.config.output_format = OutputFormat::Gif;
            s.app.config.mode = ExportMode::Fast;
            s.draw();
            assert!(has(&s, "GIF") && s.dump().contains("Обычный · "));
        });
    }

    /// In the narrowest panel a long one ends with «…», in its line.
    #[test]
    fn a_long_summary_is_cut_in_its_line() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                let ids = ["format", "mode", "video", "audio", "result"];
                let root = tempfile::tempdir().unwrap();
                let long = root
                    .path()
                    .join("Очень длинное имя папки с нарезками за год");
                std::fs::create_dir(&long).unwrap();
                let mut s = screen(0.0);
                s.app.config.folded_cards = ids.map(String::from).to_vec();
                s.app.config.export_dirs = vec![config::ExportDir {
                    path: long,
                    selected: true,
                }];
                s.draw();
                let title = s.one(Role::Button, t("panels.result")).rect;
                let inside: Vec<_> = s
                    .texts
                    .iter()
                    .filter(|x| title.contains(x.1.center()))
                    .collect();
                assert_eq!(inside.len(), 2, "{inside:?}");
                let (name, said) = (inside[0], inside[1]);
                assert!(said.0.ends_with('…') && said.0.starts_with('≈'), "{said:?}");
                assert!(name.1.right() + 8.0 < said.1.left(), "{inside:?}");
                assert!(said.1.right() <= title.right() - 13.0, "{inside:?}");
                // Every title is as high.
                for name in ["panels.format", "panels.mode_format", "panels.audio"] {
                    let other = s.one(Role::Button, t(name)).rect;
                    assert_eq!(other.height(), title.height());
                }
            });
        }
    }

    /// The sign in a folded title: the cut will not fit.
    #[test]
    fn a_folded_card_still_warns() {
        i18n::scoped(Lang::Ru, || {
            let config = Config {
                mode: ExportMode::FitSize,
                size_limit_mb: 10.0,
                folded_cards: vec!["size".into()],
                ..Config::default()
            };
            let mut s = Screen::new(vec2(1600.0, 1400.0), config);
            s.open_video_of(9000);
            let warning = s.app.size_status().unwrap().warning.unwrap();
            let sign = s.one(Role::Image, &warning).rect;
            assert!(
                s.one(Role::Button, t("panels.file_size"))
                    .rect
                    .contains_rect(sign)
            );
            s.app.doc.as_mut().unwrap().sel = (0.0, 20.0);
            s.draw();
            assert!(s.all(Role::Image, &warning).is_empty());
        });
    }

    /// The summary comes as the card folds, and goes as it opens.
    #[test]
    fn a_summary_fades_with_the_fold() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            s.app.config.animations = true;
            s.app.system_anim = true;
            let said = |s: &Screen| s.all(Role::Label, "Точный · H.264").len();
            let head = s.one(Role::Button, t("panels.mode_format")).rect;
            s.press(head.left_center() + vec2(18.0, 0.0));
            s.frame_after(0.05, Vec::new());
            // Midway both are there: the summary and the lists.
            assert_eq!(said(&s), 1);
            assert_eq!(s.all(Role::ComboBox, "H.264").len(), 1);
            s.frame_after(0.3, Vec::new());
            s.frame_after(0.02, Vec::new());
            assert_eq!(said(&s), 1);
            assert!(s.all(Role::ComboBox, "H.264").is_empty());
            s.press(head.left_center() + vec2(18.0, 0.0));
            s.frame_after(0.3, Vec::new());
            s.frame_after(0.02, Vec::new());
            assert_eq!(said(&s), 0);
        });
    }

    #[test]
    fn the_result_starts_with_the_name() {
        i18n::scoped(Lang::Ru, || {
            let mut s = screen(400.0);
            let top = |s: &Screen, text: &str| s.one(Role::Label, text).rect.top();
            let name = top(&s, t("panels.file_name"));
            let folders = top(&s, t("folders.title"));
            let add = s.one(Role::Link, t("folders.add")).rect.top();
            let copy = s.one(Role::CheckBox, t("panels.auto_copy")).rect.top();
            assert!(name < folders && folders < add && add < copy);
            // Said again under the field only when it is another name.
            let prefix = t("panels.saved_as").replace("{file}", "");
            assert!(!s.dump().contains(prefix.trim()), "{}", s.dump());
            s.app.config.export_name = Some("{имя} - 1".into());
            s.draw();
            assert!(s.dump().contains(prefix.trim()), "{}", s.dump());
        });
    }

    #[test]
    fn a_name_is_repeated_only_when_it_changes() {
        assert!(!name_differs("clip", "clip.mp4", "mp4"));
        assert!(!name_differs(" clip.v2 ", "clip.v2.mp4", "mp4"));
        assert!(name_differs("clip", "clip (2).mp4", "mp4"), "a number");
        assert!(name_differs("{name}", "clip.mp4", "mp4"), "a field");
        assert!(name_differs("a:b", "a_b.mp4", "mp4"), "a character");
    }

    #[test]
    fn frame_rates_as_people_write_them() {
        assert_eq!(fps_text(60.0), "60");
        assert_eq!(fps_text(29.97), "29,97");
        assert_eq!(fps_text(23.976), "23,98");
        assert_eq!(fps_text(25.5), "25,5");
    }
}
