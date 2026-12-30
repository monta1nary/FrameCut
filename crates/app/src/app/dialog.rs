//! The dialogs of an export in the compact window: its progress, a failure,
//! the folders a copy could not reach, «Готово». One card over the dimmed
//! window, changing in place from one state to the next. The full window
//! shows all that in its export panel instead (outcome.rs); in both, the
//! name asked before an export and what becomes of a converted file's source.

use eframe::egui::{
    Align, Align2, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Sense, Stroke, pos2, vec2,
};

use super::outcome::{DoneView, Named};
use super::*;
use crate::icons::{self, Icon};
use crate::theme::DIM;

/// Where a source waiting for the Recycle Bin came from: its result says
/// what became of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TrashFrom {
    /// The editor's export.
    Export,
    /// A conversion in the background list, by its place there.
    Job(usize),
    /// «В корзину» in the file list's menu: any file, always asked about.
    List,
}

/// A source waiting for «В корзину» or «Отмена».
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrashAsk {
    pub source: PathBuf,
    pub size: u64,
    pub from: TrashFrom,
}

/// «Спрашивать имя перед экспортом»: the name typed, «Перезаписать», and
/// whether «Перезаписать» was pressed once already (the second press replaces).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct NameAsk {
    pub text: String,
    /// The name it opened with: typing nothing else keeps the template.
    pub offered: String,
    pub overwrite: bool,
    pub sure: bool,
    /// Just opened: the field takes the keyboard with its text selected.
    pub fresh: bool,
}

impl NameAsk {
    pub fn new(name: String) -> Self {
        Self {
            text: name.clone(),
            offered: name,
            overwrite: false,
            sure: false,
            fresh: true,
        }
    }
}

/// «Файл уже есть»: an export whose name is taken waits for an answer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TakenAsk {
    /// The name without its extension.
    pub base: String,
    /// The files of that name, one a folder.
    pub files: Vec<PathBuf>,
    /// What it gets with a number instead; not the same in every folder.
    pub numbered: Vec<String>,
    /// One of them is the open video.
    pub own: bool,
    /// The video exported.
    pub source: PathBuf,
}

/// The answers to [`TakenAsk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    Number,
    Replace,
    Cancel,
}

/// The widest card; a narrower window gets 90 % of its width.
const CARD_W: f32 = 440.0;
const CARD_PAD: f32 = theme::PAD_DIALOG;
/// The percentage right of the bar.
const PERCENT_W: f32 = 44.0;

/// A card in the middle of the window over a dimmed backdrop: it fades in
/// and out in its place (see [`crate::anim::layer_in_place`]), and the window behind takes no clicks. The same `id` keeps
/// it in place while its content changes.
fn card<R>(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut Ui, f32) -> R) -> R {
    card_sized(ctx, id, CARD_W, add)
}

/// [`card`] at most `width` wide.
pub(super) fn card_sized<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    add: impl FnOnce(&mut Ui, f32) -> R,
) -> R {
    let width = width.min(ctx.content_rect().width() * 0.9);
    let inner = (width - 2.0 * CARD_PAD - 2.0).max(120.0);
    let id = egui::Id::unique(id);
    let size = || egui::AreaState::load(ctx, id).and_then(|s| s.size);
    let before = size();
    let shown = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .backdrop_color(theme::BACKDROP)
        .frame(
            Frame::new()
                .fill(theme::CARD)
                .stroke(Stroke::new(1.0, theme::FIELD_EDGE))
                .corner_radius(CornerRadius::same(theme::R_DIALOG))
                .inner_margin(Margin::same(CARD_PAD as i8)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner);
            ui.spacing_mut().item_spacing.y = theme::GAP;
            add(ui, inner)
        });
    // egui puts it in the middle by the size it had the last time (none at
    // first, another text's when it opens again): the frame is laid out anew
    // at once, so it is never seen beside its place.
    if before != size() {
        ctx.request_discard("a card has another size");
    }
    // Comes in over a backdrop that darkens to 0.5 with it; goes out the same way.
    crate::anim::layer_in_place(ctx, id, shown.response.layer_id);
    shown.inner
}

pub(super) fn title(ui: &mut Ui, text: &str) {
    widgets::text(ui, text, theme::semibold(theme::SIZE_TITLE), TEXT);
}

/// A file name in one line, cut at the end, the whole path on hover.
pub(super) fn file_line(ui: &mut Ui, name: &str, full: &str, width: f32) {
    let font = theme::font(theme::SIZE_BODY);
    let shown = widgets::fit_end(ui, name, &font, width);
    widgets::text(ui, shown, font, MUTED).on_hover_text(full);
}

/// Before the field `id` of a window that opens is drawn: what egui remembers
/// of it from the last time (how far it was scrolled) goes.
pub(super) fn fresh_field(ctx: &egui::Context, id: egui::Id) {
    egui::text_edit::TextEditState::default().store(ctx, id);
}

/// Selects all of `text` in the field `id`, just drawn for the first time
/// (without the keyboard yet it would lose it). The caret is at the start: at the end of a name longer than
/// the field it would scroll the name away under the user's eyes.
pub(super) fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::default();
    let mut all = egui::text::CCursorRange::one(egui::text::CCursor::new(0));
    all.secondary = egui::text::CCursor::new(text.chars().count());
    state.cursor.set_char_range(Some(all));
    state.store(ctx, id);
}

/// A row of buttons from the right edge: `add` adds them right to left.
pub(super) fn buttons<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(theme::GAP);
    ui.allocate_ui_with_layout(
        vec2(width, widgets::BUTTON_H),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP;
            add(ui)
        },
    )
    .inner
}

/// The main button of a dialog: white, as wide as its text needs.
pub(super) fn main_button(ui: &mut Ui, label: &str) -> egui::Response {
    main_button_if(ui, label, true)
}

/// [`main_button`], off unless `enabled`.
pub(super) fn main_button_if(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let w = ui
        .painter()
        .layout_no_wrap(label.to_string(), theme::semibold(theme::SIZE_BUTTON), TEXT)
        .size()
        .x
        + 40.0;
    widgets::primary_button(ui, label, vec2(w, widgets::BUTTON_H), enabled)
}

/// A round badge with an icon: green with a tick for success, neutral with
/// a warning sign for a failure.
fn badge(ui: &mut Ui, icon: Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 18.0, color.gamma_multiply(0.16));
    icons::paint(ui.painter(), icon, rect.center(), 18.0, color);
}

/// «✓ Скопировано в буфер»: the finished file was put on the clipboard by itself.
fn copied_line(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP_ROW;
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
        icons::paint(ui.painter(), Icon::Check, r.center(), 13.0, theme::OK);
        widgets::text(ui, t("done.copied"), theme::font(theme::SIZE_BODY), MUTED);
    });
}

/// A badge with a title and a line under it, side by side.
fn headline(
    ui: &mut Ui,
    width: f32,
    icon: Icon,
    color: egui::Color32,
    heading: &str,
    under: Option<(&str, &str)>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
        badge(ui, icon, color);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = theme::GAP_LINE;
            title(ui, heading);
            if let Some((name, full)) = under {
                file_line(ui, name, full, width - 48.0);
            }
        });
    });
}

/// "~0:42", "~1:05:00".
fn left_text(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("~{h}:{m:02}:{s:02}")
    } else {
        format!("~{m}:{s:02}")
    }
}

/// Seconds left of an encoding, by its progress and `guess` (see
/// [`stage_text`]); `None` while nothing tells it.
pub(super) fn left_seconds(stage: &Stage, guess: Option<(f64, f64)>) -> Option<f64> {
    let Stage::Encoding {
        fraction,
        remaining,
        pass,
    } = stage
    else {
        return None;
    };
    match (*remaining, guess) {
        (Some(r), _) if *fraction >= 0.3 => Some(r),
        (r, Some((length, gone))) if *pass == Pass::Only => {
            framecut_core::timing::remaining(Some(length), gone, *fraction).or(r)
        }
        (None, Some((length, gone))) => framecut_core::timing::remaining(Some(length), gone, 0.0),
        (r, _) => r,
    }
}

/// The share done and what is going on, as the card says them. `guess`:
/// the estimated length of the export and the time gone, for the time left
/// before the progress can tell it.
pub(super) fn stage_text(
    stage: &Stage,
    mode: ExportMode,
    guess: Option<(f64, f64)>,
) -> (Option<f64>, String, Option<String>) {
    match stage {
        Stage::Preparing => {
            let text = if mode == ExportMode::FitSize {
                t("stage.preparing")
            } else {
                t("stage.keyframe")
            };
            (None, text.into(), None)
        }
        Stage::Encoding { fraction, pass, .. } => {
            let text = match pass {
                Pass::Only if mode == ExportMode::Fast => t("stage.writing").to_string(),
                Pass::Only => t("stage.encoding").to_string(),
                Pass::First => t("stage.pass1").to_string(),
                Pass::Second => t("stage.pass2").to_string(),
                Pass::Retry(n) => tr!("stage.retry", n = n, of = export::MAX_REENCODES),
            };
            let left = Some(match left_seconds(stage, guess) {
                Some(r) => tr!("stage.left", time = left_text(r)),
                None => t("stage.estimating").to_string(),
            });
            (Some(*fraction), text, left)
        }
        Stage::Finishing => (Some(1.0), t("stage.finishing").into(), None),
        Stage::Copying {
            fraction,
            done,
            total,
        } => {
            // The first folder has the file; the copies go to the others.
            let n = (done + 1).min(*total) + 1;
            (
                Some(*fraction),
                tr!("stage.copying", n = n, of = total + 1),
                None,
            )
        }
    }
}

impl App {
    /// Whether a window before an export asks: the file's name, or what to do
    /// with the one that has it.
    pub(super) fn export_asks(&self) -> bool {
        self.name_ask.is_some() || self.taken_ask.is_some()
    }

    /// Whether a dialog card is up. The full window has the export and its
    /// result in the panel, not in a card.
    pub(super) fn wants_card(&self) -> bool {
        (self.mode != Mode::Full && !matches!(self.export, ExportState::Idle))
            || self.copy_report.is_some()
            || self.done_notice.is_some()
            || !self.trash_asks.is_empty()
            || self.export_asks()
            || self.rename_ask.is_some()
            || self.info_open
            || self.updater.wants_card()
            || self.updater.notes_up
    }

    /// «Убрать исходник в корзину?»: the file, its size, that it can be
    /// restored, «Больше не спрашивать», «В корзину» and «Отмена».
    pub(super) fn trash_dialog(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.trash_asks.front() else {
            return;
        };
        let name = ask
            .source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let full = ask.source.display().to_string();
        let size = size_text(ask.size);
        let from_list = ask.from == TrashFrom::List;
        let mut dont_ask = self.trash_dont_ask;
        let mut answer = None;
        card(ctx, "trash-ask", |ui, w| {
            title(
                ui,
                match from_list {
                    true => t("trash.ask_title_file"),
                    false => t("trash.ask_title"),
                },
            );
            file_line(ui, &name, &full, w);
            widgets::tabular_text(ui, &size, theme::font(theme::SIZE_BODY), TEXT);
            widgets::text(
                ui,
                t("trash.ask_restore"),
                theme::font(theme::SIZE_CAPTION),
                MUTED,
            );
            // Not of a file picked by hand: that is asked every time.
            if !from_list {
                ui.add_space(theme::GAP_TIGHT);
                widgets::checkbox(ui, &mut dont_ask, t("trash.dont_ask"), MUTED);
            }
            buttons(ui, w, |ui| {
                if main_button(ui, t("trash.to_bin")).clicked() {
                    answer = Some(true);
                }
                if widgets::secondary_button(ui, t("common.cancel"))
                    .on_hover_text("Esc")
                    .clicked()
                {
                    answer = Some(false);
                }
            });
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                answer = Some(false);
            }
        });
        self.trash_dont_ask = dont_ask;
        let Some(yes) = answer else { return };
        // The question shown is the first one; nothing to answer otherwise.
        let Some(ask) = self.trash_asks.pop_front() else {
            return;
        };
        if ask.from == TrashFrom::List {
            if yes {
                self.trash_from_list(ctx, ask.source);
            }
        } else if yes {
            // «Больше не спрашивать» counts once the file really goes.
            if self.trash_dont_ask {
                self.config.trash_confirm = false;
            }
            self.trash_now(ask);
        }
        self.trash_dont_ask = false;
        if self.trash_asks.is_empty()
            && let Some(saved) = self.after_trash.take()
        {
            self.after_compact_save(ctx, saved);
        }
    }

    /// «Имя файла» before the export: the name (its text selected), the
    /// extension and the folder, what it will be saved as, «Перезаписать»
    /// when a file of that name exists (pressed twice to replace it),
    /// «Экспортировать» (Enter) and «Отмена» (Esc).
    pub(super) fn name_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.name_ask.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let settings = self.export_settings(doc);
        let container = export::container_for(&doc.media.info, &settings);
        let ext = format!(".{}", container.extension());
        let dir = self.config.usable_export_dir().map(Path::to_path_buf);
        let typed = (!ask.text.trim().is_empty()).then_some(ask.text.as_str());
        let plan = self.planned_name(doc, typed, dir.as_deref(), container);
        let plain = dir.as_ref().map(|d| d.join(format!("{}{ext}", plan.name)));
        let exists = plain.as_ref().is_some_and(|p| p.exists());
        // The open video is never replaced.
        let own =
            exists && (plain.as_ref()).is_some_and(|p| trash::same_file(p, &doc.media.info.path));
        ask.overwrite &= !own;
        let target = match (&dir, exists && ask.overwrite) {
            (Some(_), true) => plain.clone().unwrap_or_default(),
            (Some(d), false) => export::output_path_base(d, &plan.name, container, Path::exists),
            (None, _) => PathBuf::from(format!("{}{ext}", plan.name)),
        };
        let target_name = file_name(&target);
        let field_id = egui::Id::unique("export-name-ask");
        let mut answer = None;
        card_sized(ctx, "name-ask", CARD_W + 40.0, |ui, w| {
            title(ui, t("name_ask.title"));
            let fresh = std::mem::take(&mut ask.fresh);
            if fresh {
                fresh_field(ui.ctx(), field_id);
            }
            let field = widgets::text_field(
                ui,
                &mut ask.text,
                w,
                widgets::Field {
                    suffix: &ext,
                    focus: fresh,
                    id: Some(field_id),
                    hint: &ask.offered,
                    error: plan.changed,
                    ..widgets::Field::default()
                },
            );
            if fresh {
                // All of the name selected: typing replaces it.
                select_all(ui.ctx(), field_id, &ask.text);
            }
            if field.changed() {
                ask.sure = false;
            }
            if let Some(d) = &dir {
                let folder = d.display().to_string();
                file_line(ui, &tr!("name_ask.folder", dir = folder), &folder, w);
            }
            if plan.changed {
                widgets::hint(ui, t("panels.bad_chars"));
            }
            widgets::hint(
                ui,
                &tr!("panels.name_fields", fields = export::field_list(false)),
            );
            widgets::text(
                ui,
                tr!("panels.saved_as", file = target_name),
                theme::font(theme::SIZE_CAPTION),
                MUTED,
            );
            if exists {
                ui.add_space(theme::GAP_LINE);
                widgets::text(
                    ui,
                    if own {
                        t("taken.own")
                    } else {
                        t("name_ask.exists")
                    },
                    theme::font(theme::SIZE_CAPTION),
                    theme::WARN,
                );
            }
            if exists && !own {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::GAP_MARK;
                    if widgets::toggle(ui, &mut ask.overwrite, t("name_ask.overwrite")).changed() {
                        ask.sure = false;
                    }
                    widgets::text(
                        ui,
                        t("name_ask.overwrite"),
                        theme::font(theme::SIZE_BODY),
                        TEXT,
                    );
                })
                .response
                .on_hover_text(t("name_ask.overwrite_hint"));
                if ask.overwrite && ask.sure {
                    widgets::text(
                        ui,
                        tr!("name_ask.sure", file = target_name),
                        theme::font(theme::SIZE_CAPTION),
                        theme::WARN,
                    );
                }
            }
            let replace = exists && ask.overwrite;
            buttons(ui, w, |ui| {
                let label = if replace {
                    t("name_ask.replace")
                } else {
                    t("name_ask.export")
                };
                let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                if main_button(ui, label).on_hover_text("Enter").clicked() || enter {
                    answer = Some(true);
                }
                if widgets::secondary_button(ui, t("common.cancel"))
                    .on_hover_text("Esc")
                    .clicked()
                {
                    answer = Some(false);
                }
            });
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                answer = Some(false);
            }
        });
        match answer {
            None => self.name_ask = Some(ask),
            Some(false) => {}
            // Replacing a file is asked twice: the first press only warns.
            Some(true) if exists && ask.overwrite && !ask.sure => {
                ask.sure = true;
                self.name_ask = Some(ask);
            }
            Some(true) => {
                let text = ask.text.trim().to_string();
                // A name of its own is kept for the next exports, as the
                // panel's field does; the one offered leaves the template.
                if !text.is_empty() && text != ask.offered {
                    self.config.export_name = Some(text.clone());
                }
                let name = if text.is_empty() { ask.offered } else { text };
                self.export_named(
                    ctx,
                    Some(Named {
                        text: name,
                        overwrite: exists && ask.overwrite,
                        asked: None,
                    }),
                );
            }
        }
    }

    /// «Файл уже есть», before an export that takes its name by itself: what
    /// the file will be called with a number, «Добавить номер» (Enter),
    /// «Перезаписать» and «Отмена» (Esc). Nothing of it is asked twice.
    pub(super) fn taken_dialog(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.taken_ask.take() else {
            return;
        };
        // Another file was opened meanwhile: this was not about it.
        if (self.doc.as_ref()).is_none_or(|d| d.media.info.path != ask.source) {
            return;
        }
        let mut answer = None;
        card_sized(ctx, "taken-ask", CARD_W + 40.0, |ui, w| {
            title(ui, t("taken.title"));
            let first = ask.files.first().cloned().unwrap_or_default();
            file_line(ui, &file_name(&first), &first.display().to_string(), w);
            let dirs: Vec<String> = (ask.files.iter())
                .filter_map(|f| f.parent())
                .map(|d| d.display().to_string())
                .collect();
            let folders = match dirs.as_slice() {
                [one] => tr!("name_ask.folder", dir = one),
                many => tr!("taken.folders", dirs = many.join(", ")),
            };
            file_line(ui, &folders, &dirs.join("\n"), w);
            if ask.own {
                widgets::text(
                    ui,
                    t("taken.own"),
                    theme::font(theme::SIZE_CAPTION),
                    theme::WARN,
                );
            }
            ui.add_space(theme::GAP_LINE);
            // Whole, however long: the number is at the end.
            ui.add(
                egui::Label::new(
                    RichText::new(tr!("taken.numbered", file = ask.numbered.join(", ")))
                        .font(theme::font(theme::SIZE_BODY))
                        .color(TEXT),
                )
                .wrap(),
            );
            buttons(ui, w, |ui| {
                if main_button(ui, t("taken.add_number"))
                    .on_hover_text("Enter")
                    .clicked()
                {
                    answer = Some(Taken::Number);
                }
                ui.add_enabled_ui(!ask.own, |ui| {
                    if widgets::secondary_button(ui, t("name_ask.replace")).clicked() {
                        answer = Some(Taken::Replace);
                    }
                });
                if widgets::secondary_button(ui, t("common.cancel"))
                    .on_hover_text("Esc")
                    .clicked()
                {
                    answer = Some(Taken::Cancel);
                }
            });
            // After the buttons: Enter on one of them presses that one.
            let key = |ui: &mut Ui, key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            if key(ui, Key::Escape) {
                answer = Some(Taken::Cancel);
            } else if key(ui, Key::Enter) && answer.is_none() {
                answer = Some(Taken::Number);
            }
        });
        match answer {
            None => self.taken_ask = Some(ask),
            Some(Taken::Cancel) => {}
            Some(answer) => self.export_named(
                ctx,
                Some(Named {
                    text: ask.base,
                    overwrite: answer == Taken::Replace,
                    asked: Some(ask.files),
                }),
            ),
        }
    }

    /// What became of the source, under a result.
    fn trash_line(ui: &mut Ui, note: Option<&String>) {
        if let Some(note) = note {
            ui.add(
                egui::Label::new(
                    RichText::new(note)
                        .font(theme::font(theme::SIZE_CAPTION))
                        .color(MUTED),
                )
                .wrap(),
            );
        }
    }

    /// The dialogs left to the full window: the name before an export, the
    /// source of a conversion, and what the file list asks.
    pub(super) fn full_dialogs(&mut self, ctx: &egui::Context) {
        // Another file may be renamed or removed during an export.
        if self.rename_ask.is_some() {
            self.rename_dialog(ctx);
            return;
        }
        if matches!(self.export, ExportState::Running { .. }) {
            if self.list_asks() {
                self.trash_dialog(ctx);
            }
            return;
        }
        if self.name_ask.is_some() {
            self.name_dialog(ctx);
        } else if self.taken_ask.is_some() {
            self.taken_dialog(ctx);
        } else if !self.trash_asks.is_empty() {
            self.trash_dialog(ctx);
        } else {
            // Of an export made in the compact window.
            self.copy_report_ui(ctx);
        }
    }

    pub(super) fn export_dialogs(&mut self, ctx: &egui::Context) {
        let mut cancel = false;
        let mut escape = false;
        let mut close_failure = false;
        let mut open_log = None;
        let mut report_copied = false;
        // For a result over the size limit: true keeps it, false deletes it.
        let mut keep_oversized = None;
        let mut confirm = self.cancel_confirm;
        match &self.export {
            ExportState::Idle if self.name_ask.is_some() => {
                self.name_dialog(ctx);
                return;
            }
            ExportState::Idle if self.taken_ask.is_some() => {
                self.taken_dialog(ctx);
                return;
            }
            ExportState::Idle => {
                confirm = false;
                // The question about the source first; the result after it.
                if !self.trash_asks.is_empty() {
                    self.trash_dialog(ctx);
                    return;
                }
            }
            ExportState::Running {
                stage,
                file,
                mode,
                started,
                estimate,
                ..
            } => {
                let guess = estimate
                    .as_ref()
                    .map(|e| (e.seconds, started.elapsed().as_secs_f64()));
                let (fraction, text, left) = stage_text(stage, *mode, guess);
                // The file is made: copying is not stopped halfway.
                let can_cancel = !matches!(stage, Stage::Copying { .. });
                card(ctx, "export-dialog", |ui, w| {
                    title(ui, t("export.button"));
                    file_line(ui, file, file, w);
                    ui.add_space(theme::GAP_ROW);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::GAP;
                        widgets::progress_bar(ui, fraction.map(|f| f as f32), w - PERCENT_W - 8.0);
                        let (cell, _) =
                            ui.allocate_exact_size(vec2(PERCENT_W, 18.0), Sense::hover());
                        if let Some(f) = fraction {
                            let job = theme::tabular(
                                ui.ctx(),
                                &tr!("unit.percent", value = format!("{:.0}", f * 100.0)),
                                theme::font(theme::SIZE_BODY),
                                TEXT,
                            );
                            let g = ui.painter().layout_job(job);
                            ui.painter().galley(
                                pos2(
                                    cell.right() - g.size().x,
                                    cell.center().y - g.size().y / 2.0,
                                ),
                                g,
                                TEXT,
                            );
                        }
                    });
                    let (row, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
                    let p = ui.painter();
                    p.text(
                        pos2(row.left(), row.center().y),
                        Align2::LEFT_CENTER,
                        &text,
                        theme::font(theme::SIZE_CAPTION),
                        MUTED,
                    );
                    if let Some(left) = &left {
                        p.text(
                            pos2(row.right(), row.center().y),
                            Align2::RIGHT_CENTER,
                            left,
                            theme::font(theme::SIZE_CAPTION),
                            DIM,
                        );
                    }
                    if !can_cancel {
                        return;
                    }
                    escape = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                    if confirm {
                        ui.add(
                            egui::Label::new(
                                RichText::new(t("export.abort_q"))
                                    .font(theme::font(theme::SIZE_BODY))
                                    .color(TEXT),
                            )
                            .wrap(),
                        );
                        buttons(ui, w, |ui| {
                            if main_button(ui, t("export.abort")).clicked() {
                                cancel = true;
                            }
                            if widgets::secondary_button(ui, t("export.continue")).clicked() {
                                confirm = false;
                            }
                        });
                    } else {
                        cancel = buttons(ui, w, |ui| {
                            widgets::secondary_button(ui, t("common.cancel"))
                                .on_hover_text("Esc")
                                .clicked()
                        });
                    }
                });
            }
            ExportState::Failed(failure) => {
                if self.log_view.as_ref().map(|(p, _)| Some(p)) != Some(failure.log.as_ref()) {
                    self.log_view = failure
                        .log
                        .as_ref()
                        .map(|p| (p.clone(), widgets::log_tail(p)));
                    self.log_open = false;
                }
                let log_text = self.log_view.as_ref().map(|(_, t)| t.clone());
                let log_open = &mut self.log_open;
                card(ctx, "export-dialog", |ui, w| {
                    headline(ui, w, Icon::Warning, MUTED, t("export.failed"), None);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&failure.message)
                                .font(theme::font(theme::SIZE_BODY))
                                .color(TEXT),
                        )
                        .wrap(),
                    );
                    if let Some(o) = &failure.oversized {
                        widgets::text(
                            ui,
                            tr!(
                                "export.oversized_q",
                                size = mb_text(o.size),
                                limit = mb_text(o.limit_bytes)
                            ),
                            theme::font(theme::SIZE_BODY),
                            TEXT,
                        );
                        widgets::text(
                            ui,
                            t("export.oversized_tip"),
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    } else {
                        let note = match &failure.leftover {
                            None => t("export.partial_deleted").to_string(),
                            Some(path) => tr!("export.leftover", path = path.display()),
                        };
                        widgets::text(ui, note, theme::font(theme::SIZE_CAPTION), MUTED);
                    }
                    if let Some(text) = &log_text {
                        ui.horizontal(|ui| {
                            ui.set_width(w);
                            ui.spacing_mut().item_spacing.x = theme::GAP_TIGHT;
                            let icon = if *log_open {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            };
                            let (r, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                            icons::paint(ui.painter(), icon, r.center(), 14.0, MUTED);
                            if widgets::link_sized(ui, t("export.details"), theme::SIZE_CAPTION)
                                .clicked()
                            {
                                *log_open = !*log_open;
                            }
                            // The whole log, at the end of the same line.
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(log) = &failure.log
                                    && widgets::link_sized(
                                        ui,
                                        t("export.open_log"),
                                        theme::SIZE_CAPTION,
                                    )
                                    .clicked()
                                {
                                    open_log = Some(log.clone());
                                }
                            });
                        });
                        crate::anim::reveal(ui, egui::Id::unique("export-log"), *log_open, |ui| {
                            widgets::log_box(ui, text, 180.0)
                        });
                    }
                    buttons(ui, w, |ui| {
                        if failure.oversized.is_some() {
                            if main_button(ui, t("export.keep_file")).clicked() {
                                keep_oversized = Some(true);
                            }
                            if widgets::secondary_button(ui, t("common.delete")).clicked() {
                                keep_oversized = Some(false);
                            }
                        } else {
                            close_failure = main_button(ui, t("common.close")).clicked();
                            if let Some(path) = &failure.leftover
                                && widgets::secondary_button(ui, t("common.show_in_folder"))
                                    .clicked()
                            {
                                let _ = process::reveal_in_file_manager(path);
                            }
                        }
                        // The versions, the command and the end of ffmpeg's
                        // words, the journal: for a bug report, without the user's name.
                        if widgets::secondary_button(ui, t("report.copy"))
                            .on_hover_text(t("report.copy_hint"))
                            .clicked()
                        {
                            ui.ctx().copy_text(crate::crash::report_text(Some(
                                failure.message.clone(),
                            )));
                            report_copied = true;
                        }
                    });
                    if failure.oversized.is_none()
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                    {
                        close_failure = true;
                    }
                });
            }
        }
        self.cancel_confirm = confirm;
        if cancel && let ExportState::Running { cancel, .. } = &self.export {
            cancel.cancel();
            self.cancel_confirm = false;
        } else if escape {
            self.escape_export();
        }
        if close_failure {
            self.export = ExportState::Idle;
        }
        if let Some(keep) = keep_oversized {
            self.settle_oversized(ctx, keep);
        }
        if let Some(log) = open_log {
            let _ = process::open_with_default_app(&log);
        }
        if report_copied {
            self.notice = Some((t("report.copied").into(), true, Instant::now()));
        }
        self.copy_report_ui(ctx);
    }

    /// A result over the limit: kept under its name (in every folder) or
    /// deleted.
    pub(super) fn settle_oversized(&mut self, ctx: &egui::Context, keep: bool) {
        let ExportState::Failed(failure) = std::mem::replace(&mut self.export, ExportState::Idle)
        else {
            return;
        };
        let Some(o) = failure.oversized else { return };
        if !keep {
            self.delete_oversized(&o);
            return;
        }
        // By the name the source has now; with no file open there is none.
        let source = self.doc.as_ref().map(|d| d.media.info.path.clone());
        match export::keep_oversized(&o, &source.unwrap_or_default()) {
            Ok(made) => {
                let (path, copies) = (made.path, made.copies);
                if self.config.auto_copy_to_clipboard {
                    self.copy_to_clipboard(ctx, path.clone());
                }
                let done = Done {
                    path,
                    start: self
                        .again
                        .as_ref()
                        .map(|a| a.cut.0)
                        .or(self.doc.as_ref().map(|d| d.sel.0))
                        .unwrap_or(0.0),
                    encoder: Some(Encoder::Cpu),
                    fell_back: false,
                    failed_encoder: None,
                    log: failure.log.unwrap_or_default(),
                    fit: None,
                    copies,
                    length_ok: true,
                    warning: made.warning,
                };
                if self.mode == Mode::Full {
                    let mut view = DoneView::of(&done, &self.config, self.again.as_ref());
                    view.limit = Some(o.limit_bytes);
                    self.done_view = Some(view);
                } else {
                    self.copy_report = CopyReport::of(&done.copies);
                }
                self.last_done = Some(done);
            }
            Err(message) => self.notice = Some((message, false, Instant::now())),
        }
    }

    /// «Сохранено в 2 из 3» and why the other folders failed.
    fn copy_report_ui(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.copy_report else {
            return;
        };
        let mut close = false;
        let mut reveal = None;
        card(ctx, "copy-report", |ui, w| {
            headline(
                ui,
                w,
                Icon::Warning,
                MUTED,
                &tr!(
                    "done.saved_some",
                    saved = report.saved,
                    of = of_folders(report.total)
                ),
                None,
            );
            widgets::text(
                ui,
                t("done.save_failed"),
                theme::font(theme::SIZE_BODY),
                MUTED,
            );
            for (dir, why) in &report.failed {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{} — {why}", dir.display()))
                            .font(theme::font(theme::SIZE_BODY))
                            .color(TEXT),
                    )
                    .wrap(),
                );
            }
            Self::trash_line(ui, self.trash_note.as_ref());
            buttons(ui, w, |ui| {
                close = main_button(ui, t("common.close")).clicked();
                if let Some(done) = &self.last_done
                    && widgets::secondary_button(ui, t("done.show_file")).clicked()
                {
                    reveal = Some(done.path.clone());
                }
            });
        });
        if let Some(path) = reveal {
            let _ = process::reveal_in_file_manager(&path);
        }
        if close {
            self.copy_report = None;
        }
    }

    /// «Готово» in the compact window, until it closes by itself.
    pub(super) fn done_notice_ui(&mut self, ctx: &egui::Context) {
        let Some((path, until, copied)) = self.done_notice.clone() else {
            return;
        };
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.close_window(ctx);
            return;
        }
        let mut close = false;
        let mut stay = false;
        let mut copy = false;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = std::fs::metadata(&path).ok().map(|m| size_text(m.len()));
        let note = self.trash_note.clone();
        card(ctx, "compact-done", |ui, w| {
            headline(
                ui,
                w,
                Icon::Check,
                theme::OK,
                t("done.title"),
                Some((&name, &path.display().to_string())),
            );
            if let Some(size) = &size {
                widgets::tabular_text(ui, size, theme::font(theme::SIZE_BODY), TEXT);
            }
            if copied {
                copied_line(ui);
            }
            Self::trash_line(ui, note.as_ref());
            buttons(ui, w, |ui| {
                if main_button(ui, t("common.open")).clicked() {
                    let _ = process::open_with_default_app(&path);
                }
                copy = widgets::secondary_button(ui, t("common.copy"))
                    .on_hover_text(t("view.copy_hint"))
                    .clicked();
                if widgets::secondary_button(ui, t("common.show_in_folder")).clicked() {
                    let _ = process::reveal_in_file_manager(&path);
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
                widgets::text(
                    ui,
                    tr!("done.closing_in", seconds = left.as_secs() + 1),
                    theme::font(theme::SIZE_CAPTION),
                    DIM,
                );
                stay = widgets::link_sized(ui, t("jobs.keep_open"), theme::SIZE_CAPTION).clicked();
                close = widgets::link_sized(ui, t("common.close"), theme::SIZE_CAPTION).clicked();
            });
        });
        if copy {
            self.copy_to_clipboard(ctx, path.clone());
        }
        if stay {
            self.done_notice = None;
        } else if close {
            self.close_window(ctx);
        } else {
            // When the seconds shown change.
            ctx.request_repaint_after(next_second(left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_reads_like_a_clock() {
        assert_eq!(left_text(42.4), "~0:42");
        assert_eq!(left_text(65.0), "~1:05");
        assert_eq!(left_text(3900.0), "~1:05:00");
        assert_eq!(left_text(-3.0), "~0:00");
    }

    #[test]
    fn copies_count_the_first_folder() {
        i18n::scoped(i18n::Lang::Ru, || {
            let (_, text, _) = stage_text(
                &Stage::Copying {
                    fraction: 0.9,
                    done: 0,
                    total: 2,
                },
                ExportMode::Fast,
                None,
            );
            assert_eq!(text, "Копирую в папку 2 из 3…");
            let (fraction, text, _) = stage_text(&Stage::Preparing, ExportMode::Fast, None);
            assert_eq!((fraction, text.as_str()), (None, t("stage.keyframe")));
            let (_, text, left) = stage_text(
                &Stage::Encoding {
                    fraction: 0.5,
                    remaining: Some(42.0),
                    pass: Pass::Second,
                },
                ExportMode::FitSize,
                None,
            );
            assert_eq!(
                (text.as_str(), left.as_deref()),
                (t("stage.pass2"), Some("осталось ~0:42"))
            );
        });
        i18n::scoped(i18n::Lang::En, || {
            let (_, text, _) = stage_text(
                &Stage::Copying {
                    fraction: 0.9,
                    done: 0,
                    total: 2,
                },
                ExportMode::Fast,
                None,
            );
            assert_eq!(text, "Copying to folder 2 of 3…");
            let (_, _, left) = stage_text(
                &Stage::Encoding {
                    fraction: 0.5,
                    remaining: Some(42.0),
                    pass: Pass::Second,
                },
                ExportMode::FitSize,
                None,
            );
            assert_eq!(left.as_deref(), Some("~0:42 left"));
        });
    }

    #[test]
    fn the_estimate_says_the_time_left_until_the_progress_can() {
        i18n::scoped(i18n::Lang::Ru, || {
            let encoding = |fraction, remaining| Stage::Encoding {
                fraction,
                remaining,
                pass: Pass::Only,
            };
            // Just started: «около 40 с» less the 2 s gone.
            let (_, _, left) =
                stage_text(&encoding(0.0, None), ExportMode::Precise, Some((40.0, 2.0)));
            assert_eq!(left.as_deref(), Some("осталось ~0:38"));
            // Without an estimate, as before.
            let (_, _, left) = stage_text(&encoding(0.0, None), ExportMode::Precise, None);
            assert_eq!(left.as_deref(), Some(t("stage.estimating")));
            // Well under way the progress decides.
            let (_, _, left) = stage_text(
                &encoding(0.6, Some(12.0)),
                ExportMode::Precise,
                Some((40.0, 18.0)),
            );
            assert_eq!(left.as_deref(), Some("осталось ~0:12"));
        });
    }

    #[test]
    fn a_long_log_shows_its_end() {
        let dir = std::env::temp_dir().join(format!("framecut-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ffmpeg.log");
        let text: String = (0..5000).map(|k| format!("line {k}\n")).collect();
        std::fs::write(&path, &text).unwrap();
        let tail = widgets::log_tail(&path);
        assert!(tail.starts_with("…\nline "), "{}", &tail[..20]);
        assert!(tail.ends_with("line 4999\n"));
        assert!(tail.len() <= widgets::LOG_TAIL + 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
