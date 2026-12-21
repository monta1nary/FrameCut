//! The side panels: files and fragments on the left, export settings on the right.

use eframe::egui::{Align, Layout, PopupCloseBehavior, Rect, Sense, UiBuilder, pos2, vec2};
use framecut_core::config::{self, AudioMode, OutputFormat, PreciseSettings, VideoCodec};
use framecut_core::probe::MediaInfo;

use super::view::{format_tabs, frame, mode_tabs, modes_for};
use super::*;
use crate::icons::{self, Icon};
use crate::theme::{ACC, DIM, SIDE};

/// Room under the file list: the fragments block and the bottom link.
const LEFT_RESERVE: f32 = 290.0;
/// The size, status, bar and button at the bottom of the export panel.
const SUMMARY_H: f32 = 226.0;
/// «Экспорт» at the bottom of the export panel.
const EXPORT_H: f32 = 44.0;

/// «H.264», «H.265», «AV1»; AV1 greyed out when nothing here encodes it,
/// and with a word on where it plays when chosen.
fn codec_combo(ui: &mut Ui, id: &str, codec: &mut VideoCodec, width: f32, known: Option<&Known>) {
    egui::ComboBox::from_id_salt(id)
        .icon(widgets::combo_icon)
        .width(width)
        .selected_text(match codec {
            VideoCodec::H264 => "H.264",
            VideoCodec::H265 => "H.265",
            VideoCodec::Av1 => "AV1",
        })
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
        });
    if *codec == VideoCodec::Av1 {
        widgets::hint(ui, t("codec.av1_hint"));
    }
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
impl App {
    /// Files of a folder, the fragments, «Показать в проводнике», `width`
    /// wide. Returns where it was drawn.
    pub(super) fn left_panel(
        &mut self,
        ui: &mut Ui,
        status: Option<&SizeStatus>,
        width: f32,
    ) -> Rect {
        let can_open = self.tools.is_ok() && matches!(self.export, ExportState::Idle);
        let current = self.doc.as_ref().map(|d| d.media.info.path.clone());
        let export_dir = self.config.usable_export_dir().map(Path::to_path_buf);
        let mut reveal = false;
        let shown = egui::Panel::left("files")
            .exact_size(width)
            .resizable(false)
            .show_separator_line(false)
            .frame(frame(
                SIDE,
                theme::PAD_SIDE,
                theme::PAD_SIDE,
                theme::PAD_SIDE,
            ))
            .show(ui, |ui| {
                let reserve = if self.doc.is_some() {
                    LEFT_RESERVE
                } else {
                    60.0
                };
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
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 78.0), Sense::hover());
                    ui.painter().rect_filled(
                        row,
                        egui::CornerRadius::same(theme::R),
                        theme::ROW_SEL,
                    );
                    let mut inner = ui.new_child(
                        UiBuilder::new()
                            .max_rect(row.shrink2(vec2(12.0, 6.0)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    inner.spacing_mut().item_spacing.y = 0.0;
                    let (start, end) = doc.sel;
                    inner.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        widgets::text(ui, "1", theme::semibold(theme::SIZE_BODY), ACC);
                        widgets::tabular_text(
                            ui,
                            format!("{} – {}", timecode(start), timecode(end)),
                            theme::font(theme::SIZE_BODY),
                            TEXT,
                        );
                    });
                    let size = status.map_or(String::new(), |s| format!(" · {}", s.size));
                    widgets::tabular_text(
                        &mut inner,
                        format!("{}{size}", seconds_text(end - start)),
                        theme::font(theme::SIZE_CAPTION),
                        MUTED,
                    );
                    let mut on = true;
                    inner
                        .add_enabled_ui(false, |ui| {
                            widgets::checkbox(ui, &mut on, t("panels.include"), MUTED)
                        })
                        .response
                        .on_disabled_hover_text(t("panels.multi_soon"));
                    ui.add_space(6.0);
                    ui.add_enabled_ui(false, |ui| {
                        widgets::link(ui, t("panels.add_from_selection"), false)
                    })
                    .response
                    .on_disabled_hover_text(t("panels.add_soon"));
                }
                let left = ui.available_height() - 40.0;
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
        let rect = shown.response.rect;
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
        let mut export = false;
        let mut fit = false;
        let shown = egui::Panel::right("export-settings")
            .exact_size(width)
            .resizable(false)
            .show_separator_line(false)
            .frame(frame(
                SIDE,
                theme::PAD_SIDE,
                theme::PAD_SIDE,
                theme::PAD_SIDE,
            ))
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
                    let room = (ui.available_height() - EXPORT_H).max(0.0);
                    let (middle, _) = ui.allocate_exact_size(vec2(width, room), Sense::hover());
                    let note = ui.painter().layout(
                        t("panels.open_first").to_string(),
                        theme::font(theme::SIZE_BODY),
                        theme::DIM,
                        width,
                    );
                    let at = middle.center() - note.size() / 2.0;
                    ui.painter().galley(at, note, theme::DIM);
                    widgets::primary_button(ui, t("export.button"), vec2(width, EXPORT_H), false)
                        .on_hover_text(t("panels.open_video_first"));
                    return;
                };
                let settings_h = (ui.available_height() - SUMMARY_H).max(80.0);
                let area = egui::ScrollArea::vertical()
                    .max_height(settings_h)
                    .auto_shrink([false, false]);
                widgets::scroll_area(ui, "export-settings", area, SIDE, |ui, _| {
                    ui.spacing_mut().item_spacing.y = CARD_GAP;
                    self.export_settings_ui(ui, status);
                });
                fit = self.summary_ui(ui, width, status, &mut export);
            });
        if fit {
            self.set_export_mode(ExportMode::FitSize);
        }
        if export {
            let ctx = ui.ctx().clone();
            self.start_export(&ctx);
        }
        shown.response.rect
    }

    /// «Пресет [Свои настройки ▾] [+]»: saved precise settings, and saving
    /// the current ones under a name.
    fn precise_presets_ui(&mut self, ui: &mut Ui, width: f32) {
        let current = self.config.current_precise_preset();
        let mut apply = None;
        let mut remove = None;
        let (head, _) = ui.allocate_exact_size(vec2(width, LABEL_H), Sense::hover());
        widgets::field_label(
            &mut ui.new_child(
                UiBuilder::new()
                    .max_rect(head)
                    .layout(Layout::left_to_right(Align::Center)),
            ),
            t("presets.label"),
        );
        ui.horizontal(|ui| {
            const ROW_GAP: f32 = 8.0;
            ui.spacing_mut().item_spacing.x = ROW_GAP;
            let selected = current.map_or(t("presets.custom").to_string(), |k| {
                self.config.precise_presets[k].name.clone()
            });
            egui::ComboBox::from_id_salt("precise-preset")
                .icon(widgets::combo_icon)
                .width(width - PLUS_W - ROW_GAP)
                .truncate()
                .selected_text(selected)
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
                });
            let plus = widgets::icon_box_button(
                ui,
                Icon::Plus,
                vec2(PLUS_W, theme::FIELD_H),
                t("presets.save_hint"),
            );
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
                        let save =
                            ui.add_enabled(!name.is_empty(), egui::Button::new(t("compact.save")));
                        if save.clicked() || enter && !name.is_empty() {
                            self.config.save_precise_preset(&name);
                            self.preset_name.clear();
                            ui.close();
                        }
                        if ui.button(t("common.cancel")).clicked() {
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

    /// Size, frame rate, bitrates and sound of the precise mode, and going
    /// back to the source's.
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
                    if p.video_mbps.is_none() {
                        widgets::hint(ui, t("precise.as_source"));
                    }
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
        let (custom_fps, p) = state;
        let reset = ui
            .add_enabled_ui(*p != PreciseSettings::default(), |ui| {
                widgets::action_link(ui, t("precise.reset"))
            })
            .inner
            .on_hover_text(tr!(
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
            ));
        if reset.clicked() {
            *p = PreciseSettings::default();
            *custom_fps = false;
        }
    }

    /// «Кодировщик»: the default of the settings, or another one for this
    /// export only, with what happens if it is not there.
    fn encoder_ui(&mut self, ui: &mut Ui, w: f32, known: Option<&Known>) {
        let codec = self.config.codec;
        let chosen = self.encoder_choice();
        let mut picked = chosen;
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
        } else if chosen == EncoderChoice::Auto
            && resolved.encoder == Encoder::Cpu
            && let Some(k) = known
        {
            let why = if k.detection.notes.is_empty() {
                t("panels.no_hw").to_string()
            } else {
                format!(
                    "{}\n{}",
                    t("panels.hw_broken"),
                    k.detection.notes.join("\n")
                )
            };
            widgets::hint(ui, t("panels.cpu_encodes")).on_hover_text(why);
        }
        if self.encoder_override.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                widgets::hint(ui, t("panels.encoder_once"));
                if widgets::link_sized(ui, t("common.reset"), false, theme::SIZE_CAPTION)
                    .on_hover_text(t("panels.encoder_reset_hint"))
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

    /// A GIF's frame rate and width. «Под размер» may lower both.
    fn gif_ui(&mut self, ui: &mut Ui, w: f32, fit: bool) {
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
        if fit {
            widgets::hint(ui, t("gif.fit_hint"));
        }
        widgets::hint(ui, t("gif.no_sound"));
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
        .on_hover_text(t("panels.name_hint"));
        if field.changed() {
            let text = self.name_edit.trim();
            self.config.export_name =
                (!text.is_empty() && text != rendered).then(|| text.to_string());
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
        widgets::section(ui, t("panels.format"), |ui, w| {
            format_tabs(ui, &mut self.config.output_format, Some(w));
            if format != OutputFormat::Mp4 {
                // Neither has a video card encoder ffmpeg drives here.
                widgets::hint(ui, t("format.cpu_only")).on_hover_text(t("format.cpu_only_hint"));
            }
        });
        // Only what the chosen mode uses: no greyed-out leftovers.
        let mut mode = self.config.mode;
        let modes = modes_for(format);
        let title = if mode == ExportMode::Fast || format != OutputFormat::Mp4 {
            t("panels.mode")
        } else {
            t("panels.mode_format")
        };
        widgets::section(ui, title, |ui, w| {
            mode_tabs(ui, &mut mode, modes, Some(w));
            match (format, mode) {
                (OutputFormat::Gif, _) => {
                    self.gif_ui(ui, w, mode == ExportMode::FitSize);
                }
                (OutputFormat::WebM, ExportMode::Precise) => self.precise_presets_ui(ui, w),
                (OutputFormat::WebM, ExportMode::FitSize) => {
                    widgets::hint(ui, t("panels.webm_two_pass"));
                }
                (OutputFormat::WebM, ExportMode::Fast) => {
                    widgets::hint(ui, t("panels.webm_quality"));
                }
                (_, ExportMode::Precise) => {
                    self.precise_presets_ui(ui, w);
                    column(ui, w, t("panels.codec"), |ui| {
                        codec_combo(ui, "codec", &mut self.config.codec, w, detection.as_ref())
                    });
                    self.encoder_ui(ui, w, detection.as_ref());
                }
                (_, ExportMode::FitSize) => {
                    column(ui, w, t("panels.codec"), |ui| {
                        codec_combo(
                            ui,
                            "fit-codec",
                            &mut self.config.codec,
                            w,
                            detection.as_ref(),
                        )
                    });
                    self.encoder_ui(ui, w, detection.as_ref());
                    let how = if self.av1_on_cpu().is_some() {
                        t("panels.cpu_av1_one_pass")
                    } else if self.resolved_encoder().encoder == Encoder::Cpu {
                        t("panels.cpu_two_pass")
                    } else {
                        t("panels.gpu_one_pass")
                    };
                    widgets::hint(ui, how);
                }
                (_, ExportMode::Fast) => {}
            }
            if let Some(warning) = &status.warning {
                widgets::text(ui, warning, theme::font(theme::SIZE_CAPTION), TEXT);
            }
        });
        // A GIF has no precise settings: its width and rate are above.
        match mode {
            ExportMode::Precise if format != OutputFormat::Gif => {
                widgets::section(ui, t("panels.video"), |ui, w| self.precise_ui(ui, &info, w));
            }
            ExportMode::Precise => {}
            ExportMode::FitSize => {
                widgets::section(ui, t("panels.file_size"), |ui, w| {
                    widgets::field_label(ui, t("panels.limit_mb"));
                    limit_switch(
                        ui,
                        &mut self.config,
                        &mut self.custom_limit,
                        w,
                        widgets::TABS_H,
                    );
                    if let Some(plan) = &status.plan {
                        widgets::text(ui, plan, theme::font(theme::SIZE_CAPTION), MUTED);
                    }
                });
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
            widgets::section(ui, t("panels.audio"), |ui, _| {
                if info.audio.len() >= 2 {
                    widgets::radio_value(ui, audio_mode, AudioMode::Mix, t("panels.mix"))
                        .on_hover_text(t("panels.mix_hint"));
                    widgets::radio_value(ui, audio_mode, AudioMode::Separate, t("panels.separate"))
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
                    if setting.enabled && framecut_core::gain::may_clip(setting.volume, peaks[k]) {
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
            });
            if gains {
                self.player.set_gains(&doc.gains());
            }
        }

        widgets::section(ui, t("panels.result"), |ui, w| {
            self.folders_ui(ui, w);
            ui.add_space(2.0);
            widgets::field_label(ui, t("panels.file_name"));
            self.name_field_ui(ui, w, &template_name, container);
            if plan.changed {
                widgets::hint(ui, t("panels.bad_chars"));
            }
            widgets::hint(
                ui,
                &tr!("panels.name_fields", fields = export::field_list(false)),
            );
            let font = theme::font(theme::SIZE_CAPTION);
            let saved_as = tr!("panels.saved_as", file = file_name);
            let shown = widgets::fit_end(ui, &saved_as, &font, w);
            let full = match &dir {
                Some(d) => d.join(&file_name).display().to_string(),
                None => file_name.clone(),
            };
            widgets::text(ui, shown, font, MUTED).on_hover_text(full);
            if taken {
                widgets::hint(ui, t("panels.file_exists"));
            }
            if self.config.export_name.is_some() {
                if widgets::action_link(ui, t("panels.back_to_template"))
                    .on_hover_text(tr!(
                        "panels.back_to_template_hint",
                        template = self.config.name_template.as_str()
                    ))
                    .clicked()
                {
                    self.config.export_name = None;
                    self.name_edit.clear();
                }
            } else {
                widgets::hint(ui, t("panels.name_rule"));
            }
            ui.add_space(2.0);
            widgets::checkbox(
                ui,
                &mut self.config.auto_copy_to_clipboard,
                t("panels.auto_copy"),
                TEXT,
            )
            .on_hover_text(t("panels.auto_copy_hint"));
            widgets::checkbox(
                ui,
                &mut self.config.trash_source_after_export,
                t("export.trash_source"),
                TEXT,
            )
            .on_hover_text(t("set.trash_source_desc"));
            widgets::hint(ui, t("export.trash_source_desc"));
        });
        if self.checks_hidden {
            widgets::section(ui, t("panels.view"), |ui, _| {
                widgets::checkbox(ui, &mut self.config.loop_playback, t("action.loop"), TEXT)
                    .on_hover_text(t("view.loop_hint"));
                widgets::checkbox(
                    ui,
                    &mut self.config.show_keyframes,
                    t("view.keyframes"),
                    TEXT,
                )
                .on_hover_text(t("view.keyframes_hint"));
            });
        }
        self.set_export_mode(mode);
    }

    /// "≈ 18,4 МБ", whether it fits, the bar, the room left and «Экспорт».
    /// Returns whether «Подогнать под лимит» was clicked.
    fn summary_ui(&mut self, ui: &mut Ui, width: f32, s: &SizeStatus, export: &mut bool) -> bool {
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
            if s.fits {
                let (dot, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                widgets::dot(
                    ui.painter(),
                    pos2(dot.left() + 4.0, dot.center().y),
                    theme::OK,
                );
            }
            let before = s.before.trim_start_matches(" · ");
            let text = match &s.limit {
                Some(limit) => format!("{before}{limit}{}", s.after),
                None => s.after.trim_start_matches(" · ").to_string(),
            };
            widgets::text_truncated(ui, text, theme::font(theme::SIZE_BODY), MUTED);
        });
        match (s.used, s.spare) {
            (Some(used), Some(spare)) => {
                widgets::progress(ui, used as f32, width);
                let text = if spare >= 0.0 {
                    tr!("size.spare", size = size_text(spare as u64))
                } else {
                    tr!("size.excess", size = size_text((-spare) as u64))
                };
                widgets::text(ui, text, theme::font(theme::SIZE_CAPTION), MUTED);
                if let Some(Ok(())) = &s.fit_link
                    && !s.fits
                {
                    fit = widgets::link_sized(ui, t("size.fit_link"), true, theme::SIZE_CAPTION)
                        .on_hover_text(t("size.fit_link_hint"))
                        .clicked();
                }
            }
            _ => {
                ui.add_space(30.0);
            }
        }
        // «Около 40 с · кодирует NVIDIA».
        if let Some(text) = self.time_text(ui.ctx()) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), Icon::Clock, r.center(), 13.0, MUTED);
                widgets::text_truncated(ui, text, theme::font(theme::SIZE_CAPTION), MUTED)
                    .on_hover_text(t("timing.hint"));
            });
        }
        let left = ui.available_height() - 46.0;
        if left > 0.0 {
            ui.add_space(left);
        }
        *export =
            widgets::primary_button(ui, t("export.button"), vec2(width, EXPORT_H), s.can_export)
                .on_hover_text(self.export_hint())
                .clicked();
        fit
    }
}

#[cfg(test)]
mod tests {
    use super::fps_text;

    #[test]
    fn frame_rates_as_people_write_them() {
        assert_eq!(fps_text(60.0), "60");
        assert_eq!(fps_text(29.97), "29,97");
        assert_eq!(fps_text(23.976), "23,98");
        assert_eq!(fps_text(25.5), "25,5");
    }
}
