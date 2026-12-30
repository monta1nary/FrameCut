//! The export where «Экспорт» is: the button turns into the progress bar,
//! the bar into a card about the finished file (or the failure), and the
//! card back into the button. In the export panel ([`App::export_slot`]) or,
//! without it, in the bottom bar ([`App::export_bar`]). The compact window
//! has cards of its own (dialog.rs).

use eframe::egui::{Align, Frame, Key, Layout, Margin, Modifiers, Rect, Sense, UiBuilder, vec2};

use super::dialog::{TrashAsk, file_line, left_seconds, stage_text};
use super::*;
use crate::anim::{Came, rise};
use crate::icons::{self, Icon};
use crate::widgets::BUTTON_H;

/// «Экспорт» at the bottom of the export panel.
pub(super) const EXPORT_H: f32 = BUTTON_H;
/// The line about the file saved before, under the button.
const LAST_H: f32 = 20.0;
const GAP: f32 = 8.0;
/// Inside a card of the panel.
const CARD_PAD: f32 = theme::PAD_CARD;
/// The card in the bottom bar: over and under what it holds.
const BAR_PAD: f32 = theme::PAD_CARD;
/// The badge of a card and the room to its text.
const BADGE: f32 = 24.0;
const BADGE_GAP: f32 = 10.0;
/// «Скопировано» stays on the button this long.
const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1200);

/// Everything the next export depends on, as chosen: another value means
/// that what is shown about the last one is no longer about this one.
#[derive(Clone, PartialEq)]
pub(super) struct ExportKey {
    sel: (f64, f64),
    tracks: Vec<TrackSetting>,
    format: config::OutputFormat,
    gif: (u32, u32),
    mode: ExportMode,
    codec: config::VideoCodec,
    precise: config::PreciseSettings,
    encoder: EncoderChoice,
    gpu: config::GpuQuality,
    fallback: bool,
    audio: config::AudioMode,
    limit: Option<f64>,
    name: String,
    dirs: Vec<PathBuf>,
}

/// The name of an export settled in a window before it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Named {
    pub text: String,
    /// Whether the file of that name is replaced.
    pub overwrite: bool,
    /// From «Файл уже есть»: the files it asked about; `text` is the whole
    /// name then, not to be filled in again. `None`: from the name window.
    pub asked: Option<Vec<PathBuf>>,
}

/// What Esc does to an export under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscDoes {
    Stop,
    Ask,
    Nothing,
}

/// `gone`: seconds the export has taken; `left`: how many it still needs,
/// `None` while nobody knows. Asked only when there is work to lose; when it
/// is as good as done, a stray Esc does not undo it.
fn esc_does(gone: f64, left: Option<f64>) -> EscDoes {
    const LONG: f64 = 15.0;
    const NEARLY: f64 = 3.0;
    match left {
        Some(left) if left <= NEARLY => EscDoes::Nothing,
        _ if gone > LONG => EscDoes::Ask,
        _ => EscDoes::Stop,
    }
}

/// Seconds an export still needs by what it has done so far (`gone` seconds);
/// the estimate made before it does not count here: it may be far off.
fn known_left(stage: &Stage, gone: f64) -> Option<f64> {
    match stage {
        Stage::Preparing => None,
        Stage::Encoding {
            fraction,
            remaining,
            ..
        } => (*fraction > 0.05).then(|| remaining.unwrap_or(gone * (1.0 - fraction) / fraction)),
        Stage::Finishing | Stage::Copying { .. } => Some(0.0),
    }
}

/// The export last started, to start it again as it was.
#[derive(Clone)]
pub(super) struct Again {
    pub named: Option<Named>,
    /// The encoder chosen for that export only.
    pub encoder: Option<EncoderChoice>,
    /// Its first folder.
    pub dir: PathBuf,
    /// The part of the source it cuts out.
    pub cut: (f64, f64),
    /// How long it took, once it is over.
    pub took: Option<f64>,
    /// What was chosen when it ended.
    pub key: Option<ExportKey>,
}

/// The finished file, as the card says it.
pub(super) struct DoneView {
    pub path: PathBuf,
    /// Bytes of the file, if it could be read.
    pub size: Option<u64>,
    /// The limit it is measured against, bytes.
    pub limit: Option<u64>,
    /// Seconds of video in it, and how long saving took.
    pub length: f64,
    pub took: Option<f64>,
    /// Put on the clipboard by itself (the setting is on). Taken back if
    /// copying fails.
    pub copied: bool,
    /// «Копировать» was pressed and it worked, then.
    pub copied_at: Option<Instant>,
    /// It is not as long as asked for.
    pub warning: Option<String>,
    /// Folders it could not be saved to.
    pub report: Option<CopyReport>,
    /// The source waits for «В корзину» or «Отмена».
    pub ask: Option<TrashAsk>,
    /// Where it is and how it came out, for a hover text.
    about: String,
    key: Option<ExportKey>,
    /// Something was changed since: only a line under «Экспорт».
    pub folded: bool,
}

impl DoneView {
    /// Files are called otherwise now: `rename` changes a path of theirs,
    /// `done` is the export with its paths changed already.
    pub fn follow(&mut self, rename: &impl Fn(&mut PathBuf), done: Option<&Done>) {
        rename(&mut self.path);
        if let Some(ask) = &mut self.ask {
            rename(&mut ask.source);
        }
        if let Some(done) = done {
            self.about = about(done);
        }
    }

    pub fn of(done: &Done, config: &Config, again: Option<&Again>) -> Self {
        let size = done
            .fit
            .map(|f| f.size)
            .or_else(|| std::fs::metadata(&done.path).ok().map(|m| m.len()));
        let limit = match done.fit {
            Some(f) => Some(f.plan.limit_bytes),
            None => config
                .show_size_limit
                .then_some((config.size_limit_mb * sizefit::MB) as u64),
        };
        Self {
            path: done.path.clone(),
            size,
            limit,
            // Copied on keyframes it starts a little earlier than the cut.
            length: again.map_or(0.0, |a| a.cut.1 - done.start).max(0.0),
            took: again.and_then(|a| a.took),
            copied: config.auto_copy_to_clipboard,
            copied_at: None,
            warning: done.warning.clone(),
            report: CopyReport::of(&done.copies),
            ask: None,
            about: about(done),
            key: again.and_then(|a| a.key.clone()),
            folded: false,
        }
    }

    pub fn fold(&mut self) {
        self.folded = true;
        // Not answered: the source stays.
        self.ask = None;
    }

    /// «18,4 МБ из 25 МБ · 18,7 с · за 12,3 с».
    fn details(&self) -> String {
        let mut parts = Vec::new();
        match (self.size, self.limit) {
            (Some(s), Some(l)) => parts.push(tr!(
                "done.size_of",
                size = size_text(s),
                limit = size_text(l)
            )),
            (Some(s), None) => parts.push(size_text(s)),
            _ => {}
        }
        if self.length > 0.0 {
            parts.push(if self.length < 60.0 {
                seconds_text(self.length)
            } else {
                short_time(self.length)
            });
        }
        if let Some(took) = self.took {
            let time = if took < 60.0 {
                seconds_text(took)
            } else {
                timing::duration_text(took)
            };
            parts.push(tr!("result.took", time = time));
        }
        parts.join(" · ")
    }
}

/// Every copy's path; that the processor took over; how it fitted a size.
pub(super) fn about(done: &Done) -> String {
    let mut about = done.path.display().to_string();
    for copy in done.copies.iter().filter_map(|c| c.result.as_ref().ok()) {
        about += &format!("\n{}", copy.display());
    }
    if done.fell_back {
        about += "\n";
        about += &match done.failed_encoder {
            Some(e) => tr!("done.fell_back_named", name = e.label()),
            None => t("done.fell_back").to_string(),
        };
    }
    if let Some(fit) = &done.fit {
        about += "\n";
        about += &tr!(
            "view.fit_of",
            size = mb_text(fit.size),
            limit = export::format_mb(fit.plan.limit_bytes as f64 / sizefit::MB)
        );
        if fit.reencodes > 0 {
            about += "\n";
            about += &tr!("view.fit_reencoded", times = fit.reencodes);
        }
    }
    about
}

/// The share of an export its bar shows: the work's own, but never going
/// back. When the work starts over (the processor after the video card,
/// another try to fit a size), what is left of the bar is shared out anew.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Climb {
    /// The last share told, and the one shown for it.
    told: f64,
    pub shown: f64,
    /// Where the present run began: told and shown.
    from: (f64, f64),
}

impl Climb {
    /// Less of a step back than this is no new start.
    const NOISE: f64 = 0.02;

    pub fn to(&mut self, share: f64) {
        let share = share.clamp(0.0, 1.0);
        if share < self.told - Self::NOISE {
            self.from = (share, self.shown);
        }
        self.told = share;
        let (told, shown) = self.from;
        let part = if told < 1.0 {
            ((share - told) / (1.0 - told)).max(0.0)
        } else {
            1.0
        };
        self.shown = self.shown.max(shown + (1.0 - shown) * part).min(1.0);
    }
}

/// What is where the button is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Face {
    Button,
    Bar,
    Done,
    Failed,
}

impl Face {
    fn is_card(self) -> bool {
        matches!(self, Face::Done | Face::Failed)
    }

    /// How long it takes the place of another one.
    fn ms(self) -> f32 {
        match self {
            Face::Button => theme::ANIM_BACK_MS,
            _ => theme::ANIM_SWAP_MS,
        }
    }
}

/// What was pressed there.
pub(super) enum Press {
    Export,
    /// ✕ of the bar, or «Прервать» under the question.
    Cancel,
    /// Esc during an export (see [`App::escape_export`]).
    Escape,
    GoOn,
    Reveal(PathBuf),
    Open(PathBuf),
    Copy(PathBuf),
    Close,
    Trash(bool),
    Retry,
    PickFolder,
    CopyReport,
    /// A file over the limit: kept, or deleted.
    Oversized(bool),
}

fn measured(id: egui::Id) -> egui::Id {
    id.with("measured")
}

fn panel_slot() -> egui::Id {
    egui::Id::unique("export-slot")
}

fn bar_slot() -> egui::Id {
    egui::Id::unique("export-bar-slot")
}

/// Remembers how high the content came out; the place goes there from the
/// next frame on.
fn remember(ctx: &egui::Context, id: egui::Id, h: f32) {
    let id = measured(id);
    let before: Option<f32> = ctx.data(|d| d.get_temp(id));
    if before != Some(h) {
        ctx.data_mut(|d| d.insert_temp(id, h));
        ctx.request_repaint();
    }
}

/// Two buttons side by side over the whole `width`; the pressed one.
fn halves(ui: &mut Ui, width: f32, labels: [&str; 2], main: bool) -> [bool; 2] {
    let size = vec2((width - GAP) / 2.0, BUTTON_H);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let first = if main {
            widgets::primary_button(ui, labels[0], size, true)
        } else {
            widgets::secondary_button_sized(ui, labels[0], Some(size))
        };
        let second = widgets::secondary_button_sized(ui, labels[1], Some(size));
        [first.clicked(), second.clicked()]
    })
    .inner
}

/// A main button as wide as its text, for the bottom bar.
fn main_button(ui: &mut Ui, label: &str) -> bool {
    super::dialog::main_button(ui, label).clicked()
}

fn wrapped(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::font(size)).color(color))
            .wrap()
            .selectable(false),
    )
}

/// What a card starts with: the badge, the title, a line or two under it,
/// and on the right `side` (✕; in the bottom bar the buttons before it).
struct Head<'a> {
    good: bool,
    title: &'a str,
    /// The file and its whole path.
    name: Option<(&'a str, &'a str)>,
    details: Option<&'a str>,
}

impl Head<'_> {
    fn show(&self, ui: &mut Ui, came: Came, width: f32, wide: bool, side: impl FnOnce(&mut Ui)) {
        let line = |ui: &Ui, size: f32| ui.fonts_mut(|f| f.row_height(&theme::font(size)));
        let under = if wide {
            line(ui, theme::SIZE_BODY) + 2.0
        } else {
            0.0
        };
        let h = (line(ui, theme::SIZE_BUTTON) + under).max(if wide { BUTTON_H } else { 28.0 });
        let (row, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = GAP;
        rise(&mut right, came, if wide { 2 } else { 0 }, side);
        let text = Rect::from_min_max(
            row.min + vec2(BADGE + BADGE_GAP, 0.0),
            egui::pos2(
                (right.min_rect().left() - GAP).max(row.left() + BADGE + BADGE_GAP),
                row.bottom(),
            ),
        );
        rise(ui, came, 0, |ui| {
            let center = row.left_center() + vec2(BADGE / 2.0, 0.0);
            let color = if self.good { theme::OK } else { MUTED };
            ui.painter()
                .circle_filled(center, BADGE / 2.0, color.gamma_multiply(0.16));
            if self.good {
                let t = came.t(ui.ctx(), 0.0, theme::ANIM_TICK_MS);
                icons::paint_tick(ui.painter(), center, 14.0, color, t);
            } else {
                icons::paint(ui.painter(), Icon::Warning, center, 13.0, color);
            }
            let title = Rect::from_min_size(text.min, vec2(text.width(), h - under));
            let mut ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(title)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            widgets::text_truncated(
                &mut ui,
                self.title,
                theme::semibold(theme::SIZE_BUTTON),
                TEXT,
            );
        });
        // In the bar one line: the name gives way to the details.
        if wide {
            rise(ui, came, 1, |ui| {
                let place = Rect::from_min_max(
                    egui::pos2(text.left(), text.bottom() - under + 2.0),
                    text.max,
                );
                let mut ui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(place)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                ui.spacing_mut().item_spacing.x = 0.0;
                let font = theme::font(theme::SIZE_BODY);
                let measure = |ui: &Ui, s: &str| {
                    ui.painter()
                        .layout_no_wrap(s.to_string(), font.clone(), TEXT)
                        .size()
                        .x
                };
                let details = self.details.map(|d| {
                    if self.name.is_some() {
                        format!(" · {d}")
                    } else {
                        d.to_string()
                    }
                });
                let details_w = details.as_deref().map_or(0.0, |d| measure(&ui, d));
                let room = (place.width() - details_w).max(place.width() * 0.4);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if let Some((name, full)) = self.name {
                        let shown = widgets::fit_end(ui, name, &font, room);
                        widgets::text(ui, shown, font.clone(), TEXT).on_hover_text(full);
                    }
                    if let Some(details) = details {
                        widgets::text_truncated(ui, details, font.clone(), MUTED);
                    }
                });
            });
            return;
        }
        if let Some((name, full)) = self.name {
            rise(ui, came, 1, |ui| {
                let font = theme::font(theme::SIZE_BODY);
                let shown = widgets::fit_end(ui, name, &font, width);
                widgets::text(ui, shown, font, TEXT).on_hover_text(full);
            });
        }
        if let Some(details) = self.details {
            rise(ui, came, 2, |ui| {
                widgets::text_truncated(ui, details, theme::font(theme::SIZE_CAPTION), MUTED)
                    .on_hover_text(details);
            });
        }
    }
}

/// ✕ of a card.
fn close_button(ui: &mut Ui) -> bool {
    widgets::icon_button(ui, Icon::Close, icons::HIT, t("common.close")).clicked()
}

/// A small sign with a text that may take several lines.
fn noted(ui: &mut Ui, icon: Icon, color: egui::Color32, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP_ROW;
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
        icons::paint(ui.painter(), icon, r.center(), 13.0, color);
        wrapped(ui, text, theme::SIZE_CAPTION, MUTED);
    });
}

impl App {
    /// What the export's settings are now; `None` with no file.
    pub(super) fn export_key(&self) -> Option<ExportKey> {
        let doc = self.doc.as_ref()?;
        let c = &self.config;
        Some(ExportKey {
            sel: doc.sel,
            tracks: doc.tracks.clone(),
            format: c.output_format,
            gif: (c.gif_fps, c.gif_width),
            mode: c.mode,
            codec: c.codec,
            precise: c.precise,
            encoder: self.encoder_choice(),
            gpu: c.gpu_quality,
            fallback: c.hw_fallback,
            audio: c.audio_mode,
            limit: (c.mode == ExportMode::FitSize).then_some(c.size_limit_mb),
            name: self.name_template().to_string(),
            dirs: c
                .export_dirs
                .iter()
                .filter(|d| d.selected)
                .map(|d| d.path.clone())
                .collect(),
        })
    }

    /// Whether an export may start: none runs, and no file over the limit
    /// waits to be kept or deleted. In the compact window a failure is
    /// closed first.
    pub(super) fn can_start_export(&self) -> bool {
        match &self.export {
            ExportState::Idle => true,
            ExportState::Running { .. } => false,
            ExportState::Failed(f) => self.mode == Mode::Full && f.oversized.is_none(),
        }
    }

    /// Whether another file may be opened: not while one is being exported,
    /// nor (in the compact window) over the card of a failure.
    pub(super) fn can_open(&self) -> bool {
        match &self.export {
            ExportState::Idle => true,
            ExportState::Running { .. } => false,
            ExportState::Failed(_) => self.mode == Mode::Full,
        }
    }

    pub(super) fn face(&self) -> Face {
        match &self.export {
            ExportState::Running { .. } => Face::Bar,
            ExportState::Failed(_) => Face::Failed,
            ExportState::Idle if self.done_view.as_ref().is_some_and(|v| !v.folded) => Face::Done,
            ExportState::Idle => Face::Button,
        }
    }

    /// Another file was opened: nothing about the last export is shown. A
    /// file over the limit nobody chose to keep goes, as when the window
    /// is closed.
    pub(super) fn forget_outcome(&mut self) {
        self.last_done = None;
        if self.mode != Mode::Full {
            return;
        }
        self.done_view = None;
        self.trash_note = None;
        self.again = None;
        if let ExportState::Failed(failure) = &self.export {
            let oversized = failure.oversized.clone();
            self.export = ExportState::Idle;
            if let Some(o) = oversized {
                self.delete_oversized(&o);
            }
        }
    }

    pub(super) fn delete_oversized(&mut self, o: &export::Oversized) {
        if !export::discard_oversized(o) {
            self.notice = Some((
                tr!("export.delete_by_hand", path = o.tmp.display()),
                false,
                Instant::now(),
            ));
        }
    }

    /// The cut or a setting changed since the export: «Экспорт» is back,
    /// with a line about the file under it. A file over the limit still
    /// waits for its answer.
    pub(super) fn outcome_upkeep(&mut self, ctx: &egui::Context) {
        let then = match self.face() {
            Face::Done => self.done_view.as_ref().and_then(|v| v.key.as_ref()),
            Face::Failed if self.can_start_export() => {
                self.again.as_ref().and_then(|a| a.key.as_ref())
            }
            _ => None,
        };
        let Some(then) = then else { return };
        // With no file (its source went to the bin) there is nothing to compare.
        if self.export_key().is_none_or(|now| now == *then) {
            return;
        }
        match &mut self.done_view {
            Some(view) if matches!(self.export, ExportState::Idle) => view.fold(),
            _ => self.export = ExportState::Idle,
        }
        ctx.request_repaint();
    }

    /// Esc during an export: stops it, asks first when it has been going on
    /// for a while (see [`esc_does`]), or takes the question back.
    pub(super) fn escape_export(&mut self) {
        let ExportState::Running {
            cancel,
            stage,
            started,
            ..
        } = &self.export
        else {
            return;
        };
        if self.cancel_confirm {
            self.cancel_confirm = false;
            return;
        }
        let gone = started.elapsed().as_secs_f64();
        match esc_does(gone, known_left(stage, gone)) {
            EscDoes::Stop => cancel.cancel(),
            EscDoes::Ask => self.cancel_confirm = !cancel.is_cancelled(),
            EscDoes::Nothing => {}
        }
    }

    /// Esc: stops the export or closes the card, when nothing else on the
    /// screen takes it.
    pub(super) fn outcome_escape(&mut self, ctx: &egui::Context) {
        let free = self.esc_free && self.nothing_takes_esc(ctx);
        if !free || !ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let press = match &self.export {
            ExportState::Running { .. } => Press::Escape,
            ExportState::Failed(f) if f.oversized.is_none() => Press::Close,
            ExportState::Idle if self.face() == Face::Done => Press::Close,
            _ => return,
        };
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        self.press(ctx, press);
        ctx.request_repaint();
    }

    /// Neither a field, a list, a window nor a dialog has the keyboard. egui
    /// lets go of a field on Esc before the frame, so it is asked at the end
    /// of the frame before too.
    pub(super) fn nothing_takes_esc(&self, ctx: &egui::Context) -> bool {
        !ctx.egui_wants_keyboard_input()
            && !egui::Popup::is_any_open(ctx)
            && !self.settings_open
            && !self.wants_card()
            && self.recent_missing.is_none()
    }

    /// Height of [`Self::export_slot`] in this frame.
    pub(super) fn slot_height(&self, ctx: &egui::Context) -> f32 {
        let target = ctx
            .data(|d| d.get_temp(measured(panel_slot())))
            .unwrap_or(EXPORT_H);
        anim::grow(ctx, panel_slot(), target)
    }

    /// The bottom of the export panel: «Экспорт», or what became of it, `h`
    /// high now and at most `cap` (a higher card scrolls).
    pub(super) fn export_slot(
        &mut self,
        ui: &mut Ui,
        width: f32,
        h: f32,
        cap: f32,
        can_export: bool,
    ) {
        let ctx = ui.ctx().clone();
        let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        // As wide as a card with the column of its scroll bar.
        let whole = Rect::from_min_size(rect.min, vec2(width + theme::SCROLL_COLUMN, cap));
        // Ids of its own: a line that comes above («Около 15 с») between the
        // press and the release must not take the click away.
        let own = UiBuilder::new().scope_id(panel_slot().with("ui"));
        let mut child = ui.new_child(own.max_rect(whole));
        // The ring of the keyboard's button is drawn outside it.
        let edge = rect.expand(3.0).with_max_x(whole.right());
        child.set_clip_rect(child.clip_rect().intersect(edge));
        child.spacing_mut().item_spacing.y = 0.0;
        let face = self.face();
        let press = anim::swap(
            &mut child,
            panel_slot(),
            face as u64,
            face.ms(),
            |ui, came| match face {
                Face::Button => {
                    let size = vec2(width, EXPORT_H);
                    let mut press = self.export_button(ui, size, can_export);
                    if self.done_view.is_some() {
                        ui.add_space(GAP);
                        press = press.or(self.last_line(ui, width));
                    }
                    press
                }
                Face::Bar => {
                    let press = self.saving_bar(ui, vec2(width, EXPORT_H));
                    press.or(self.abort_question(ui, width, false))
                }
                Face::Done | Face::Failed => {
                    let area = egui::ScrollArea::vertical().max_height(cap);
                    widgets::scroll_area(ui, "export-card", area, theme::SIDE, |ui, w| {
                        Frame::new()
                            .fill(theme::CARD)
                            .stroke(egui::Stroke::new(1.0, theme::CARD_EDGE))
                            .corner_radius(theme::R_CARD)
                            .inner_margin(Margin::same(CARD_PAD as i8))
                            .show(ui, |ui| {
                                let w = w - 2.0 * CARD_PAD - 2.0;
                                ui.set_width(w);
                                self.card_ui(ui, came, w, face, false)
                            })
                            .inner
                    })
                }
            },
        );
        remember(&ctx, panel_slot(), child.min_rect().height().min(cap));
        if let Some(press) = press {
            self.press(&ctx, press);
        }
    }

    /// Height of the bottom bar over its own `base` in this frame.
    pub(super) fn bar_extra(&self, ctx: &egui::Context) -> f32 {
        let target = ctx
            .data(|d| d.get_temp(measured(bar_slot())))
            .unwrap_or(0.0);
        anim::grow(ctx, bar_slot(), target)
    }

    /// Whether the bottom bar shows without an open file: the source may be
    /// in the bin already, and its result still to be read.
    pub(super) fn bar_needed(&self) -> bool {
        self.face() != Face::Button
    }

    /// The bottom bar without the side panels: its row (`base` high), with
    /// «Экспорт» or the progress and a line under it; or a card instead.
    pub(super) fn export_bar(
        &mut self,
        ui: &mut Ui,
        status: Option<&SizeStatus>,
        base: f32,
        cap: f32,
    ) {
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        let face = self.face();
        let own = UiBuilder::new().scope_id(bar_slot().with("ui"));
        let mut child = ui.new_child(own.max_rect(bar));
        child.set_clip_rect(
            child
                .clip_rect()
                .intersect(bar.expand2(vec2(theme::PAD, 0.0))),
        );
        let mut extra = 0.0;
        // The row stays while its button changes; only a card replaces it.
        let shows = if face.is_card() { face } else { Face::Button };
        let press = anim::swap(
            &mut child,
            bar_slot(),
            shows as u64,
            shows.ms(),
            |ui, came| {
                if face.is_card() {
                    let top = (base - BUTTON_H).max(2.0 * BAR_PAD) / 2.0;
                    let place = Rect::from_min_max(
                        bar.min + vec2(0.0, top),
                        egui::pos2(bar.right() + theme::SCROLL_COLUMN, bar.top() + cap),
                    );
                    let mut ui = ui.new_child(UiBuilder::new().max_rect(place));
                    let room = (cap - 2.0 * top).max(BUTTON_H);
                    let area = egui::ScrollArea::vertical().max_height(room);
                    let press =
                        widgets::scroll_area(&mut ui, "export-card", area, theme::SIDE, |ui, w| {
                            self.card_ui(ui, came, w, face, true)
                        });
                    extra = (ui.min_rect().height().min(room) + 2.0 * top - base).max(0.0);
                    return press;
                }
                let row = Rect::from_min_size(bar.min, vec2(bar.width(), base));
                let mut line = ui.new_child(UiBuilder::new().max_rect(row));
                let press = self.bottom_bar(&mut line, status);
                // What does not fit in the row goes under it.
                let below = Rect::from_min_max(egui::pos2(row.left(), row.bottom() - 2.0), bar.max);
                let mut ui = ui.new_child(UiBuilder::new().max_rect(below));
                let under = if face == Face::Bar {
                    self.abort_question(&mut ui, row.width(), true)
                } else if self.done_view.is_some() {
                    let w = row.width().min(520.0);
                    let right = Rect::from_min_size(
                        below.min + vec2(row.width() - w, 0.0),
                        vec2(w, LAST_H),
                    );
                    let mut place = ui.new_child(UiBuilder::new().max_rect(right));
                    let press = self.last_line(&mut place, w);
                    ui.advance_cursor_after_rect(right);
                    press
                } else {
                    None
                };
                let h = ui.min_rect().height();
                if h > 0.0 {
                    extra = h - 2.0 + BAR_PAD;
                }
                press.or(under)
            },
        );
        remember(&ctx, bar_slot(), extra);
        if let Some(press) = press {
            self.press(&ctx, press);
        }
    }

    /// «Экспорт» or the progress in the bottom bar's row, in `rect`.
    pub(super) fn bar_button(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        can_export: bool,
    ) -> Option<Press> {
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect));
        let face = self.face();
        let id = egui::Id::unique("export-bar-button");
        anim::swap(&mut ui, id, face as u64, face.ms(), |ui, _| match face {
            Face::Bar => self.saving_bar(ui, rect.size()),
            _ => self.export_button(ui, rect.size(), can_export),
        })
    }

    fn export_button(&self, ui: &mut Ui, size: egui::Vec2, can_export: bool) -> Option<Press> {
        let hint = if self.doc.is_none() {
            t("panels.open_video_first").to_string()
        } else {
            self.export_hint()
        };
        widgets::primary_button(ui, t("export.button"), size, can_export)
            .on_hover_text(hint)
            .clicked()
            .then_some(Press::Export)
    }

    /// «Сохранено: клип.mp4» and «Показать в папке»: the file made before
    /// something was changed.
    fn last_line(&self, ui: &mut Ui, width: f32) -> Option<Press> {
        let view = self.done_view.as_ref()?;
        let (row, _) = ui.allocate_exact_size(vec2(width, LAST_H), Sense::hover());
        let mut ui = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::right_to_left(Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
        let press = widgets::link_sized(&mut ui, t("common.show_in_folder"), theme::SIZE_CAPTION)
            .clicked()
            .then(|| Press::Reveal(view.path.clone()));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let font = theme::font(theme::SIZE_CAPTION);
            let text = tr!("view.saved", name = file_name(&view.path));
            let shown = widgets::fit_end(ui, &text, &font, ui.available_width());
            widgets::text(ui, shown, font, MUTED).on_hover_text(&view.about);
        });
        press
    }

    /// «Сохраняю 62%» as the bar in the button's place, with ✕ until the
    /// file is made.
    fn saving_bar(&self, ui: &mut Ui, size: egui::Vec2) -> Option<Press> {
        let ExportState::Running { stage, climb, .. } = &self.export else {
            return None;
        };
        let label = match stage {
            Stage::Preparing => t("stage.preparing").to_string(),
            Stage::Finishing => t("stage.finishing").to_string(),
            Stage::Encoding { .. } | Stage::Copying { .. } => tr!(
                "result.saving",
                percent = format!("{:.0}", (climb.shown * 100.0).floor())
            ),
        };
        // The file is made: copying is not stopped halfway.
        let cancel = !matches!(stage, Stage::Copying { .. });
        widgets::progress_button(ui, &label, climb.shown as f32, size, cancel)
            .then_some(Press::Cancel)
    }

    /// «Осталось около 40 с», and what is going on when that is more than
    /// saving: the pass, the folder.
    pub(super) fn saving_line(&self) -> Option<String> {
        let ExportState::Running {
            stage,
            mode,
            started,
            estimate,
            ..
        } = &self.export
        else {
            return None;
        };
        let guess = estimate
            .as_ref()
            .map(|e| (e.seconds, started.elapsed().as_secs_f64()));
        let (_, text, _) = stage_text(stage, *mode, guess);
        let left =
            left_seconds(stage, guess).map(|s| tr!("result.left", time = timing::duration_text(s)));
        let plain = matches!(
            stage,
            Stage::Encoding {
                pass: Pass::Only,
                ..
            }
        );
        Some(match left {
            Some(left) if plain => left,
            Some(left) => format!("{left} · {text}"),
            None => text,
        })
    }

    /// «Прервать экспорт?», asked under the bar (see [`Self::escape_export`]).
    fn abort_question(&self, ui: &mut Ui, width: f32, wide: bool) -> Option<Press> {
        if !self.cancel_confirm || !matches!(self.export, ExportState::Running { .. }) {
            return None;
        }
        let text = t("export.abort_q");
        let (stop, on) = (t("export.abort"), t("export.continue"));
        let [abort, go_on] = if wide {
            let (row, _) = ui.allocate_exact_size(vec2(width, BUTTON_H), Sense::hover());
            let mut ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(row)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            ui.spacing_mut().item_spacing.x = GAP;
            let abort = main_button(&mut ui, stop);
            let go_on = widgets::secondary_button(&mut ui, on).clicked();
            widgets::text_truncated(&mut ui, text, theme::font(theme::SIZE_BODY), TEXT);
            [abort, go_on]
        } else {
            ui.add_space(GAP);
            ui.scope(|ui| {
                ui.set_max_width(width);
                wrapped(ui, text, theme::SIZE_BODY, TEXT);
            });
            ui.add_space(GAP);
            halves(ui, width, [stop, on], true)
        };
        if abort {
            Some(Press::Cancel)
        } else {
            go_on.then_some(Press::GoOn)
        }
    }

    fn card_ui(
        &mut self,
        ui: &mut Ui,
        came: Came,
        width: f32,
        face: Face,
        wide: bool,
    ) -> Option<Press> {
        ui.spacing_mut().item_spacing.y = theme::GAP_ROW;
        if face == Face::Done {
            self.done_card(ui, came, width, wide)
        } else {
            self.failed_card(ui, came, width, wide)
        }
    }

    /// «Сохранено»: the file, what to do with it, what went wrong on the way
    /// and the question about its source.
    fn done_card(&mut self, ui: &mut Ui, came: Came, width: f32, wide: bool) -> Option<Press> {
        let view = self.done_view.as_ref()?;
        let mut press = None;
        let name = file_name(&view.path);
        let details = view.details();
        let title = match &view.report {
            Some(r) => tr!("done.saved_some", saved = r.saved, of = of_folders(r.total)),
            None => t("result.saved").to_string(),
        };
        // «Скопировано» for a moment; the frame that takes it back is asked for.
        let copied = view.copied_at.is_some_and(|at| {
            let left = COPIED_FOR.saturating_sub(at.elapsed());
            if !left.is_zero() {
                ui.ctx().request_repaint_after(left);
            }
            !left.is_zero()
        });
        let copy = if copied {
            t("result.copied")
        } else {
            t("common.copy")
        };
        let (show, open) = (t("common.show_in_folder"), t("common.open"));
        let head = Head {
            good: view.report.is_none(),
            title: &title,
            name: Some((&name, &view.about)),
            details: (!details.is_empty()).then_some(&details),
        };
        head.show(ui, came, width, wide, |ui| {
            if close_button(ui) {
                press = Some(Press::Close);
            }
            if !wide {
                return;
            }
            // As wide for either word, so that nothing moves.
            let w = [t("common.copy"), t("result.copied")]
                .map(|s| {
                    ui.painter()
                        .layout_no_wrap(s.to_string(), theme::semibold(theme::SIZE_BODY), TEXT)
                        .size()
                        .x
                })
                .into_iter()
                .fold(0.0, f32::max)
                + 32.0;
            if widgets::secondary_button_sized(ui, copy, Some(vec2(w, BUTTON_H)))
                .on_hover_text(t("view.copy_hint"))
                .clicked()
            {
                press = Some(Press::Copy(view.path.clone()));
            }
            if widgets::secondary_button(ui, open).clicked() {
                press = Some(Press::Open(view.path.clone()));
            }
            if main_button(ui, show) {
                press = Some(Press::Reveal(view.path.clone()));
            }
        });
        let mut k = 3;
        let mut line = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            rise(ui, came, k, |ui| add(ui));
            k += 1;
        };
        if view.copied {
            line(ui, &mut |ui| {
                noted(ui, Icon::Check, theme::OK, t("done.copied"))
            });
        }
        if let Some(report) = &view.report {
            line(ui, &mut |ui| {
                wrapped(ui, t("done.save_failed"), theme::SIZE_CAPTION, MUTED);
                for (dir, why) in &report.failed {
                    let text = format!("{} — {why}", dir.display());
                    wrapped(ui, &text, theme::SIZE_CAPTION, TEXT);
                }
            });
        }
        if let Some(warning) = &view.warning {
            line(ui, &mut |ui| noted(ui, Icon::Warning, theme::WARN, warning));
        }
        if let Some(note) = &self.trash_note {
            line(ui, &mut |ui| {
                wrapped(ui, note, theme::SIZE_CAPTION, MUTED);
            });
        }
        if !wide {
            line(ui, &mut |ui| {
                ui.add_space(theme::GAP_LINE);
                if widgets::primary_button(ui, show, vec2(width, BUTTON_H), true).clicked() {
                    press = Some(Press::Reveal(view.path.clone()));
                }
            });
            line(ui, &mut |ui| {
                ui.add_space(theme::GAP_LINE);
                let [opened, copied] = halves(ui, width, [open, copy], false);
                if opened {
                    press = Some(Press::Open(view.path.clone()));
                }
                if copied {
                    press = Some(Press::Copy(view.path.clone()));
                }
            });
        }
        if let Some(ask) = &view.ask {
            let dont_ask = &mut self.trash_dont_ask;
            line(ui, &mut |ui| {
                if let Some(yes) = trash_question(ui, width, wide, ask, dont_ask) {
                    press = Some(Press::Trash(yes));
                }
            });
        }
        press
    }

    /// «Экспорт не удался»: why, and what can be done; for a file over the
    /// limit, whether to keep it.
    fn failed_card(&mut self, ui: &mut Ui, came: Came, width: f32, wide: bool) -> Option<Press> {
        let ExportState::Failed(failure) = &self.export else {
            return None;
        };
        // The end of the log, read once per failure.
        if self.log_view.as_ref().map(|(p, _)| Some(p)) != Some(failure.log.as_ref()) {
            self.log_view = failure
                .log
                .as_ref()
                .map(|p| (p.clone(), widgets::log_tail(p)));
            self.log_open = false;
        }
        let mut press = None;
        let over = failure.oversized.as_deref();
        let main = match over {
            Some(_) => (t("export.keep_file"), Press::Oversized(true)),
            None => (t("result.retry"), Press::Retry),
        };
        let second = match over {
            Some(_) => (t("common.delete"), Press::Oversized(false)),
            None => (t("result.pick_folder"), Press::PickFolder),
        };
        let mut pressed = [false; 2];
        let log = failure.log.as_ref();
        let mut open_log = false;
        let head = Head {
            good: false,
            title: t("export.failed"),
            name: None,
            details: None,
        };
        let reason = |ui: &mut Ui| {
            wrapped(ui, &failure.message, theme::SIZE_BODY, TEXT);
            match over {
                Some(o) => {
                    let text = tr!(
                        "export.oversized_q",
                        size = mb_text(o.size),
                        limit = mb_text(o.limit_bytes)
                    );
                    wrapped(ui, &text, theme::SIZE_BODY, TEXT);
                    wrapped(ui, t("export.oversized_tip"), theme::SIZE_CAPTION, MUTED);
                }
                None => {
                    let note = match &failure.leftover {
                        None => t("export.partial_deleted").to_string(),
                        Some(path) => tr!("export.leftover", path = path.display()),
                    };
                    wrapped(ui, &note, theme::SIZE_CAPTION, MUTED);
                }
            }
        };
        head.show(ui, came, width, wide, |ui| {
            // The file over the limit waits for one of its two answers.
            if over.is_none() && close_button(ui) {
                press = Some(Press::Close);
            }
            if wide {
                if log.is_some() {
                    open_log = widgets::secondary_button(ui, t("result.open_log")).clicked();
                }
                pressed[1] = widgets::secondary_button(ui, second.0).clicked();
                pressed[0] = main_button(ui, main.0);
            }
        });
        rise(ui, came, 1, reason);
        if !wide {
            rise(ui, came, 2, |ui| {
                ui.add_space(theme::GAP_LINE);
                pressed[0] =
                    widgets::primary_button(ui, main.0, vec2(width, BUTTON_H), true).clicked();
            });
            rise(ui, came, 3, |ui| {
                ui.add_space(theme::GAP_LINE);
                if log.is_some() {
                    [pressed[1], open_log] =
                        halves(ui, width, [second.0, t("result.open_log")], false);
                } else {
                    let size = Some(vec2(width, BUTTON_H));
                    pressed[1] = widgets::secondary_button_sized(ui, second.0, size).clicked();
                }
            });
        }
        let log_text = self.log_view.as_ref().map(|(_, text)| text.as_str());
        let log_open = &mut self.log_open;
        rise(ui, came, 4, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
                if log_text.is_some() {
                    let label = if *log_open {
                        t("export.hide_details")
                    } else {
                        t("export.details")
                    };
                    if widgets::link_sized(ui, label, theme::SIZE_CAPTION).clicked() {
                        *log_open = !*log_open;
                    }
                }
                // The versions, the command and the end of ffmpeg's words,
                // the journal: for a bug report, without the user's name.
                if widgets::link_sized(ui, t("report.copy"), theme::SIZE_CAPTION)
                    .on_hover_text(t("report.copy_hint"))
                    .clicked()
                {
                    press = Some(Press::CopyReport);
                }
                if let Some(path) = &failure.leftover
                    && widgets::link_sized(ui, t("common.show_in_folder"), theme::SIZE_CAPTION)
                        .clicked()
                {
                    press = Some(Press::Reveal(path.clone()));
                }
            });
            // The card itself runs to the new height.
            if *log_open && let Some(text) = log_text {
                widgets::log_box(ui, text, 160.0);
            }
        });
        if open_log && let Some(log) = log {
            press = Some(Press::Open(log.clone()));
        }
        match pressed {
            [true, _] => Some(main.1),
            [_, true] => Some(second.1),
            _ => press,
        }
    }

    fn press(&mut self, ctx: &egui::Context, press: Press) {
        match press {
            Press::Export => self.start_export(ctx),
            Press::Escape => self.escape_export(),
            // Pressed on purpose: at once, however much is done.
            Press::Cancel => {
                if let ExportState::Running { cancel, .. } = &self.export {
                    cancel.cancel();
                }
                self.cancel_confirm = false;
            }
            Press::GoOn => self.cancel_confirm = false,
            Press::Reveal(path) => {
                let _ = process::reveal_in_file_manager(&path);
            }
            Press::Open(path) => {
                let _ = process::open_with_default_app(&path);
            }
            Press::Copy(path) => self.copy_from_card(ctx, path),
            Press::Close => {
                if self.face() == Face::Done {
                    self.done_view = None;
                } else {
                    self.export = ExportState::Idle;
                }
            }
            Press::Trash(yes) => {
                let Some(ask) = self.done_view.as_mut().and_then(|v| v.ask.take()) else {
                    return;
                };
                if yes {
                    // «Больше не спрашивать» counts once the file really goes.
                    if self.trash_dont_ask {
                        self.config.trash_confirm = false;
                    }
                    self.trash_now(ask);
                }
                self.trash_dont_ask = false;
            }
            Press::Retry => {
                let again = self.again.clone();
                self.encoder_override = again.as_ref().and_then(|a| a.encoder);
                self.export_named(ctx, again.and_then(|a| a.named));
            }
            Press::PickFolder => {
                if let Some(dir) = self.pick_export_folder() {
                    let from = self.again.as_ref().map(|a| a.dir.clone());
                    self.config.replace_export_dir(from.as_deref(), dir);
                    self.dirs_stale = true;
                }
            }
            Press::CopyReport => {
                if let ExportState::Failed(failure) = &self.export {
                    let text = crate::crash::report_text(Some(failure.message.clone()));
                    ctx.copy_text(text);
                    self.notice = Some((t("report.copied").into(), true, Instant::now()));
                }
            }
            Press::Oversized(keep) => self.settle_oversized(ctx, keep),
        }
        ctx.request_repaint();
    }
}

/// «Убрать исходник в корзину?»: the file, its size, that it can be
/// restored, «Больше не спрашивать», «В корзину» and «Отмена».
fn trash_question(
    ui: &mut Ui,
    width: f32,
    wide: bool,
    ask: &TrashAsk,
    dont_ask: &mut bool,
) -> Option<bool> {
    let (yes, no) = (t("trash.to_bin"), t("common.cancel"));
    widgets::divider(ui, 4.0);
    let name = format!("{} · {}", file_name(&ask.source), size_text(ask.size));
    let full = ask.source.display().to_string();
    let [yes, no] = if wide {
        ui.horizontal(|ui| {
            ui.set_width(width);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                let no = widgets::secondary_button(ui, no).clicked();
                let yes = widgets::secondary_button(ui, yes).clicked();
                ui.add_space(GAP);
                widgets::checkbox(ui, dont_ask, t("trash.dont_ask"), MUTED);
                let room = ui.available_width();
                ui.allocate_ui_with_layout(vec2(room, 36.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = theme::GAP_LINE;
                    let font = theme::semibold(theme::SIZE_BODY);
                    widgets::text_truncated(ui, t("trash.ask_title"), font, TEXT)
                        .on_hover_text(t("trash.ask_restore"));
                    file_line(ui, &name, &full, room);
                });
                [yes, no]
            })
            .inner
        })
        .inner
    } else {
        wrapped(ui, t("trash.ask_title"), theme::SIZE_BODY, TEXT);
        file_line(ui, &name, &full, width);
        wrapped(ui, t("trash.ask_restore"), theme::SIZE_CAPTION, MUTED);
        widgets::checkbox(ui, dont_ask, t("trash.dont_ask"), MUTED);
        ui.add_space(theme::GAP_LINE);
        halves(ui, width, [yes, no], false)
    };
    if yes { Some(true) } else { no.then_some(false) }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eframe::egui::{Role, pos2};
    use framecut_core::i18n::Lang;

    use super::super::uitest::Screen;
    use super::*;

    /// An open file, with the export panel or without the side panels.
    fn screen(panel: bool) -> Screen {
        let config = Config {
            show_panels: panel,
            auto_copy_to_clipboard: false,
            mode: ExportMode::Precise,
            ..Config::default()
        };
        let mut s = Screen::new(vec2(1600.0, 900.0), config);
        s.open_video();
        s.draw();
        s
    }

    /// Transitions on, whatever Windows says on this computer.
    fn moving(s: &mut Screen) {
        s.app.config.animations = true;
        s.app.system_anim = true;
        s.app.anim_front = true;
    }

    /// An export under way, as [`App::export_named`] leaves it.
    fn start(s: &mut Screen) -> mpsc::Sender<ExportMsg> {
        let (tx, rx) = mpsc::channel();
        if let Some(view) = &mut s.app.done_view {
            view.fold();
        }
        s.app.trash_note = None;
        s.app.again = Some(Again {
            named: None,
            encoder: None,
            dir: "D:\\Clips".into(),
            cut: s.app.doc.as_ref().map_or((0.0, 0.0), |d| d.sel),
            took: None,
            key: None,
        });
        s.app.export = ExportState::Running {
            cancel: CancelToken::new(),
            rx,
            thread: std::thread::spawn(|| {}),
            stage: Stage::Preparing,
            climb: Climb::default(),
            file: String::new(),
            mode: ExportMode::Precise,
            started: Instant::now(),
            estimate: None,
        };
        tx
    }

    fn encoding(fraction: f64) -> ExportMsg {
        ExportMsg::Stage(Stage::Encoding {
            fraction,
            remaining: Some(40.0),
            pass: Pass::Only,
        })
    }

    fn done() -> Done {
        Done {
            path: "no such folder/made.mp4".into(),
            start: 0.0,
            encoder: None,
            fell_back: false,
            failed_encoder: None,
            log: PathBuf::new(),
            fit: None,
            copies: Vec::new(),
            length_ok: true,
            warning: None,
        }
    }

    fn failure() -> Failure {
        Failure {
            message: "На диске закончилось место.".into(),
            log: Some("no such folder/ffmpeg.log".into()),
            cancelled: false,
            leftover: None,
            oversized: None,
        }
    }

    fn finish(s: &mut Screen, result: Result<Done, Failure>) {
        let tx = start(s);
        tx.send(ExportMsg::Finished(result)).unwrap();
        s.draw();
    }

    fn button(s: &Screen, label: &str) -> Rect {
        s.one(Role::Button, label).rect
    }

    fn shows(s: &Screen, text: &str) -> bool {
        s.texts
            .iter()
            .any(|(t, _, seen)| t.contains(text) && seen.is_positive() && seen.height() > 4.0)
    }

    fn cancelled(s: &Screen) -> bool {
        matches!(&s.app.export, ExportState::Running { cancel, .. } if cancel.is_cancelled())
    }

    fn each(test: impl Fn(bool)) {
        for lang in Lang::ALL {
            for panel in [true, false] {
                i18n::scoped(lang, || test(panel));
            }
        }
    }

    #[test]
    fn a_bar_never_goes_back() {
        // The video card gives up at 60 %, the processor starts over; then
        // two more tries to fit a size.
        let told = [
            0.0, 0.2, 0.6, 0.595, 0.0, 0.3, 0.9, 0.7, 0.85, 0.99, 0.8, 1.0,
        ];
        let mut c = Climb::default();
        let mut last = 0.0;
        for share in told {
            c.to(share);
            assert!(c.shown >= last && c.shown <= 1.0, "{share}: {c:?}");
            last = c.shown;
        }
        assert_eq!(c.shown, 1.0);
        // Straight on it shows what it is told.
        let mut c = Climb::default();
        for share in [0.1, 0.25, 0.62] {
            c.to(share);
            assert!((c.shown - share).abs() < 1e-9);
        }
        // Started over, it goes on at once instead of waiting for 62 %.
        c.to(0.0);
        c.to(0.5);
        assert!((c.shown - 0.81).abs() < 1e-9, "{c:?}");
    }

    #[test]
    fn the_button_becomes_the_bar_then_the_card_and_comes_back() {
        each(|panel| {
            let mut s = screen(panel);
            let at = button(&s, t("export.button"));
            let tx = start(&mut s);
            tx.send(encoding(0.624)).unwrap();
            s.draw();
            let label = tr!("result.saving", percent = 62);
            let bar = s.one(Role::ProgressIndicator, &label).rect;
            assert_eq!(bar, at, "as big as the button, in its place");
            assert!(shows(&s, &label));
            assert!(s.all(Role::Button, t("export.button")).is_empty());
            let time = tr!("unit.s", value = 40);
            assert!(shows(&s, &tr!("result.left", time = time)), "{:?}", s.texts);
            // ✕ inside it, on the right.
            let x = button(&s, t("common.cancel"));
            assert!(at.contains_rect(x) && (at.right() - x.right()).abs() < 1.0);

            tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
            s.draw();
            assert!(!s.app.wants_card(), "nothing over the window");
            for text in [t("result.saved"), "made.mp4"] {
                assert!(shows(&s, text), "{text}: {:?}", s.texts);
            }
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 900.0));
            for label in ["common.show_in_folder", "common.open", "common.copy"] {
                assert!(window.contains_rect(button(&s, t(label))), "{label}");
            }
            // One place says it: not under the timeline too.
            assert!(!shows(&s, &tr!("view.saved", name = "made.mp4")));

            s.click(button(&s, t("common.close")).center());
            assert_eq!(button(&s, t("export.button")), at, "back where it was");
            assert!(s.app.done_view.is_none());
            // The links under the timeline still lead to the file.
            assert!(shows(&s, &tr!("view.saved", name = "made.mp4")));
        });
    }

    #[test]
    fn a_change_brings_the_button_back_with_the_last_file_under_it() {
        each(|panel| {
            let changes: [fn(&mut App); 3] = [
                |a| a.doc.as_mut().unwrap().sel = (10.0, 20.0),
                |a| a.config.precise.video_mbps = Some(3.0),
                |a| a.config.export_name = Some("другое имя".into()),
            ];
            for change in changes {
                let mut s = screen(panel);
                finish(&mut s, Ok(done()));
                // The playhead is no setting.
                s.app.doc.as_mut().unwrap().cursor = 5.0;
                s.draw();
                assert_eq!(s.app.face(), Face::Done);
                change(&mut s.app);
                s.draw();
                let export = button(&s, t("export.button"));
                let link = s.one(Role::Link, t("common.show_in_folder")).rect;
                assert!(link.top() >= export.bottom(), "{export:?} {link:?}");
                assert!(link.bottom() <= 900.0, "{link:?}");
                assert!(shows(&s, &tr!("view.saved", name = "made.mp4")));
                // Stopped, the next export leaves that line as it was.
                let tx = start(&mut s);
                s.draw();
                assert!(s.all(Role::Link, t("common.show_in_folder")).is_empty());
                let stopped = Failure {
                    cancelled: true,
                    ..failure()
                };
                tx.send(ExportMsg::Finished(Err(stopped))).unwrap();
                s.draw();
                assert!(shows(&s, &tr!("view.saved", name = "made.mp4")));
                // Another file: nothing is left of it.
                s.open_video();
                s.draw();
                assert!(s.app.done_view.is_none() && s.app.last_done.is_none());
                assert!(!shows(&s, "made.mp4"));
            }
        });
    }

    #[test]
    fn a_failure_says_why_and_what_can_be_done() {
        each(|panel| {
            let mut s = screen(panel);
            let at = button(&s, t("export.button"));
            finish(&mut s, Err(failure()));
            assert!(!s.app.wants_card());
            for text in [t("export.failed"), "На диске закончилось место."] {
                assert!(shows(&s, text), "{text}");
            }
            for label in ["result.retry", "result.pick_folder", "result.open_log"] {
                button(&s, t(label));
            }
            s.one(Role::Link, t("report.copy"));
            // The log opens inside the card.
            s.click(s.one(Role::Link, t("export.details")).rect.center());
            s.one(Role::Link, t("export.hide_details"));
            assert!(shows(&s, t("export.log_unreadable")));
            // A setting changed: the button again.
            s.app.config.codec = config::VideoCodec::H265;
            s.draw();
            assert_eq!(s.app.face(), Face::Button);
            assert_eq!(button(&s, t("export.button")), at);
            // Closed by its cross, and by Esc.
            finish(&mut s, Err(failure()));
            s.click(button(&s, t("common.close")).center());
            assert_eq!(s.app.face(), Face::Button);
            finish(&mut s, Err(failure()));
            s.key(egui::Key::Escape);
            assert_eq!(s.app.face(), Face::Button);
        });
    }

    #[test]
    fn everything_said_by_the_window_before_is_in_the_card() {
        each(|panel| {
            let mut s = screen(panel);
            let copy = |dir: &str, result: Result<PathBuf, String>| Copied {
                dir: dir.into(),
                result,
            };
            let mut d = done();
            d.copies = vec![
                copy("B", Ok("B/made.mp4".into())),
                copy("C", Err("Нет прав".into())),
            ];
            d.warning = Some("Длина 9,0 с вместо 10,0 с".into());
            finish(&mut s, Ok(d));
            let title = tr!("done.saved_some", saved = 2, of = of_folders(3));
            for text in [&title, "C — Нет прав", "Длина 9,0 с"] {
                assert!(shows(&s, text), "{text}: {:?}", s.texts);
            }
            assert!(s.app.notice.is_none(), "said once");
            // What became of the source.
            s.app.trash_note = Some("Исходник оставлен".into());
            s.draw();
            assert!(shows(&s, "Исходник оставлен"));
        });
    }

    #[test]
    fn the_source_is_asked_about_in_the_card() {
        each(|panel| {
            let ask = || TrashAsk {
                source: "no such folder/clip.mp4".into(),
                size: 5_000_000,
                from: super::super::dialog::TrashFrom::Export,
            };
            let mut s = screen(panel);
            let tx = start(&mut s);
            s.app.trash_asks.push_back(ask());
            tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
            s.draw();
            assert!(!s.app.wants_card(), "no window over the editor");
            assert!(shows(&s, t("trash.ask_title")) && shows(&s, "clip.mp4 · "));
            button(&s, t("trash.to_bin"));
            // «Отмена»: the source stays, the card too.
            s.click(button(&s, t("common.cancel")).center());
            assert!(!shows(&s, t("trash.ask_title")));
            assert_eq!(s.app.face(), Face::Done);
            // Not answered before something was changed: it stays as well.
            s.app.done_view.as_mut().unwrap().ask = Some(ask());
            s.app.doc.as_mut().unwrap().sel.1 = 30.0;
            s.draw();
            assert!(s.app.done_view.as_ref().unwrap().ask.is_none());
            assert!(s.app.trash_note.is_none());
        });
    }

    #[test]
    fn a_file_over_the_limit_waits_for_an_answer() {
        each(|panel| {
            let dir = tempfile::tempdir().unwrap();
            let over = |s: &mut Screen| {
                let tmp = dir.path().join(".framecut-1-2.tmp");
                std::fs::write(&tmp, b"x").unwrap();
                let failure = Failure {
                    oversized: Some(Box::new(export::Oversized {
                        tmp: tmp.clone(),
                        size: 22_000_000,
                        limit_bytes: 20_000_000,
                        dir: dir.path().into(),
                        base: "kept".into(),
                        copy_to: Vec::new(),
                        failed: Vec::new(),
                        order: vec![dir.path().into()],
                        container: framecut_core::export::Container::Mp4,
                        replace: Vec::new(),
                    })),
                    ..failure()
                };
                finish(s, Err(failure));
                tmp
            };
            let mut s = screen(panel);
            let tmp = over(&mut s);
            assert!(!s.app.wants_card());
            // Nothing puts the question away: not a setting, not Esc.
            s.app.config.precise.video_mbps = Some(3.0);
            s.draw();
            s.key(egui::Key::Escape);
            assert_eq!(s.app.face(), Face::Failed);
            assert!(tmp.exists() && !s.app.can_start_export());
            s.click(button(&s, t("common.delete")).center());
            assert!(!tmp.exists());
            assert_eq!(s.app.face(), Face::Button);

            let tmp = over(&mut s);
            s.click(button(&s, t("export.keep_file")).center());
            let notice = s.app.notice.as_ref().map(|n| n.0.clone());
            assert!(
                !tmp.exists() && dir.path().join("kept.mp4").exists(),
                "{notice:?} {:?}",
                s.app.face()
            );
            assert_eq!(s.app.face(), Face::Done);
            assert!(shows(&s, "kept.mp4"));

            // Another file opened: it goes, as when the window is closed.
            let tmp = over(&mut s);
            s.app.forget_outcome();
            assert!(!tmp.exists());
            assert_eq!(s.app.face(), Face::Button);
        });
    }

    #[test]
    fn the_compact_window_keeps_its_own_cards() {
        let mut s = screen(true);
        s.app.mode = Mode::Compact;
        let tx = start(&mut s);
        assert!(s.app.wants_card());
        assert!(!s.app.action_allowed(Action::PlayPause));
        let mut d = done();
        d.warning = Some("shorter".into());
        tx.send(ExportMsg::Finished(Ok(d))).unwrap();
        let ctx = s.context();
        s.app.poll_export(&ctx);
        assert!(s.app.done_view.is_none() && s.app.last_done.is_some());
        assert!(s.app.notice.is_some());
        let tx = start(&mut s);
        tx.send(ExportMsg::Finished(Err(failure()))).unwrap();
        s.app.poll_export(&ctx);
        assert!(s.app.wants_card());
    }

    #[test]
    fn a_result_stays_when_its_source_is_gone() {
        each(|panel| {
            let mut s = screen(panel);
            finish(&mut s, Ok(done()));
            // «В корзину» closes the file.
            s.app.doc = None;
            s.draw();
            assert!(shows(&s, "made.mp4"));
            button(&s, t("common.show_in_folder"));
            s.click(button(&s, t("common.close")).center());
            assert!(!shows(&s, "made.mp4"));
            if panel {
                assert!(!s.one(Role::Button, t("export.button")).enabled);
            }
        });
    }

    /// An export going on for `gone` seconds, that far and with that left.
    fn under_way(
        s: &mut Screen,
        gone: u64,
        fraction: f64,
        remaining: Option<f64>,
    ) -> mpsc::Sender<ExportMsg> {
        let tx = start(s);
        let ExportState::Running { started, .. } = &mut s.app.export else {
            unreachable!()
        };
        *started = Instant::now() - Duration::from_secs(gone);
        s.app.cancel_confirm = false;
        tx.send(ExportMsg::Stage(Stage::Encoding {
            fraction,
            remaining,
            pass: Pass::Only,
        }))
        .unwrap();
        s.draw();
        tx
    }

    #[test]
    fn esc_asks_only_with_work_to_lose() {
        use EscDoes::{Ask, Nothing, Stop};
        for (gone, left, does) in [
            (1.0, None, Stop),
            (15.0, Some(600.0), Stop),
            (15.1, Some(600.0), Ask),
            (15.1, Some(3.1), Ask),
            (15.1, None, Ask),
            (600.0, Some(2.9), Nothing),
            (1.0, Some(2.9), Nothing),
        ] {
            assert_eq!(esc_does(gone, left), does, "{gone} {left:?}");
        }
        // Hardly begun, nobody knows how long it takes.
        let at = |fraction, remaining| Stage::Encoding {
            fraction,
            remaining,
            pass: Pass::Only,
        };
        assert_eq!(known_left(&Stage::Preparing, 20.0), None);
        assert_eq!(known_left(&at(0.03, Some(1.0)), 20.0), None);
        assert_eq!(known_left(&at(0.5, Some(40.0)), 20.0), Some(40.0));
        assert_eq!(known_left(&at(0.5, None), 20.0), Some(20.0));
        assert_eq!(known_left(&Stage::Finishing, 20.0), Some(0.0));
    }

    /// Esc, and what it opened grown to its height.
    fn esc(s: &mut Screen) {
        s.key(egui::Key::Escape);
        s.draw();
    }

    /// The full window with and without the panels, and the compact one.
    fn every_window(test: impl Fn(&mut Screen, &str)) {
        for lang in Lang::ALL {
            for (panel, mode) in [
                (true, Mode::Full),
                (false, Mode::Full),
                (true, Mode::Compact),
            ] {
                i18n::scoped(lang, || {
                    let mut s = screen(panel);
                    s.app.mode = mode;
                    s.draw();
                    test(&mut s, &format!("{lang:?} {mode:?} panels: {panel}"));
                });
            }
        }
    }

    #[test]
    fn a_click_stops_at_once_and_esc_asks_about_a_long_export() {
        every_window(|s, about| {
            let asks = |s: &Screen| shows(s, t("export.abort_q"));
            // ✕ or «Отмена»: at once, however long it takes and how far it is.
            for (gone, fraction, left) in [(1, 0.1, 9.0), (600, 0.7, 200.0), (600, 0.999, 0.6)] {
                let _tx = under_way(s, gone, fraction, Some(left));
                s.click(
                    s.all(Role::Button, t("common.cancel"))
                        .last()
                        .unwrap()
                        .rect
                        .center(),
                );
                assert!(cancelled(s) && !asks(s), "{about}: {fraction}");
            }
            // The last moment of all.
            let tx = under_way(s, 600, 0.9, Some(60.0));
            tx.send(ExportMsg::Stage(Stage::Finishing)).unwrap();
            s.draw();
            esc(s);
            assert!(!cancelled(s) && !asks(s), "{about}: Esc does nothing");
            s.click(
                s.all(Role::Button, t("common.cancel"))
                    .last()
                    .unwrap()
                    .rect
                    .center(),
            );
            assert!(cancelled(s), "{about}");

            // Esc: a short one stops, most of it done or not.
            let _tx = under_way(s, 10, 0.7, Some(5.0));
            esc(s);
            assert!(cancelled(s) && !asks(s), "{about}");
            // Nearly there: nothing, and the window stays.
            let _tx = under_way(s, 60, 0.97, Some(2.0));
            esc(s);
            assert!(!cancelled(s) && !asks(s), "{about}");
            // A long one asks, and Esc again takes the question back.
            for (fraction, left) in [(0.1, Some(200.0)), (0.0, None)] {
                let _tx = under_way(s, 20, fraction, left);
                esc(s);
                assert!(asks(s) && !cancelled(s), "{about}: {fraction}");
                esc(s);
                assert!(!asks(s) && !cancelled(s), "{about}: {fraction}");
            }
            let _tx = under_way(s, 20, 0.1, Some(200.0));
            esc(s);
            s.click(button(s, t("export.continue")).center());
            assert!(!asks(s) && !cancelled(s), "{about}");
            esc(s);
            s.click(button(s, t("export.abort")).center());
            assert!(!asks(s) && cancelled(s), "{about}");
            // Stopped already: nothing more to ask.
            esc(s);
            assert!(!asks(s), "{about}");
        });
    }

    #[test]
    fn the_question_goes_when_the_export_ends() {
        every_window(|s, about| {
            let asks = |s: &Screen| shows(s, t("export.abort_q"));
            let tx = under_way(s, 20, 0.6, Some(30.0));
            esc(s);
            assert!(asks(s), "{about}");
            // Copies are not stopped halfway: neither a question nor ✕.
            tx.send(ExportMsg::Stage(Stage::Copying {
                fraction: 0.9,
                done: 0,
                total: 2,
            }))
            .unwrap();
            s.draw();
            assert!(!asks(s) && shows(s, &tr!("stage.copying", n = 2, of = 3)));
            esc(s);
            assert!(!asks(s) && !cancelled(s), "{about}");

            let tx = under_way(s, 20, 0.6, Some(30.0));
            esc(s);
            assert!(asks(s), "{about}");
            tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
            s.draw();
            assert!(!asks(s) && !s.app.cancel_confirm, "{about}");
            assert!(matches!(s.app.export, ExportState::Idle), "{about}");
            assert_eq!(s.app.last_done.as_ref().unwrap().path, done().path);
        });
    }

    #[test]
    fn esc_is_for_the_window_in_front() {
        each(|panel| {
            let mut s = screen(panel);
            let _tx = under_way(&mut s, 20, 0.1, Some(200.0));
            s.app.settings_open = true;
            s.draw();
            esc(&mut s);
            assert!(!s.app.cancel_confirm && !cancelled(&s));
        });
    }

    /// An open video in a folder with a file `clip_cut.mp4`, which is where
    /// exports go. There is no ffmpeg: an export that starts fails.
    fn taken(s: &mut Screen) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (source, old) = (dir.path().join("clip.mp4"), dir.path().join("clip_cut.mp4"));
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&old, b"old").unwrap();
        s.app.config.export_dirs = vec![config::ExportDir {
            path: dir.path().into(),
            selected: true,
        }];
        s.app.config.name_template = "{name}_cut".into();
        let doc = s.app.doc.as_mut().unwrap();
        let mut info = (*doc.media.info).clone();
        info.path = source;
        doc.media.info = Arc::new(info);
        s.draw();
        (dir, old)
    }

    fn asks(s: &Screen) -> bool {
        shows(s, t("taken.title"))
    }

    fn named(s: &Screen) -> Option<Named> {
        s.app.again.as_ref().and_then(|a| a.named.clone())
    }

    #[test]
    fn a_taken_name_is_asked_about() {
        every_window(|s, about| {
            let ctx = s.context();
            let (dir, old) = taken(s);
            // Not before the export, and Esc or «Отмена» leave all as it was.
            assert!(!asks(s));
            for esc in [true, false] {
                s.app.start_export(&ctx);
                s.draw();
                assert!(asks(s) && s.app.wants_card(), "{about}");
                assert!(shows(s, "clip_cut.mp4") && shows(s, "clip_cut_2.mp4"));
                if esc {
                    s.key(egui::Key::Escape);
                } else {
                    let all = s.all(Role::Button, t("common.cancel"));
                    s.click(all.last().unwrap().rect.center());
                }
                assert!(!asks(s) && s.app.again.is_none(), "{about}");
                assert!(matches!(s.app.export, ExportState::Idle), "{about}");
                assert!(s.app.doc.is_some());
            }
            // Enter is «Добавить номер»; both answers go on at once.
            for (enter, label, overwrite) in [
                (true, "", false),
                (false, t("taken.add_number"), false),
                (false, t("name_ask.replace"), true),
            ] {
                s.app.again = None;
                s.app.export = ExportState::Idle;
                s.app.start_export(&ctx);
                s.draw();
                assert!(asks(s), "{about}");
                if enter {
                    s.key(egui::Key::Enter);
                } else {
                    s.click(button(s, label).center());
                }
                assert!(!asks(s) && s.app.taken_ask.is_none(), "{about}");
                let wanted = Named {
                    text: "clip_cut".into(),
                    overwrite,
                    asked: Some(vec![old.clone()]),
                };
                assert_eq!(named(s), Some(wanted), "{about}");
                finished(s);
                // It failed: the old file is there.
                assert_eq!(std::fs::read(&old).unwrap(), b"old", "{about}");
            }
            // A free name is not asked about.
            std::fs::remove_file(&old).unwrap();
            s.app.again = None;
            s.app.export = ExportState::Idle;
            s.app.start_export(&ctx);
            assert!(s.app.taken_ask.is_none() && s.app.again.is_some());
            finished(s);
            drop(dir);
        });
    }

    /// Waits for an export that was really started.
    fn finished(s: &mut Screen) {
        let since = Instant::now();
        while matches!(s.app.export, ExportState::Running { .. }) {
            assert!(since.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
            s.pass(Vec::new());
        }
        s.draw();
    }

    #[test]
    fn the_name_window_asks_instead_when_it_is_on() {
        let mut s = screen(true);
        let ctx = s.context();
        let (_dir, old) = taken(&mut s);
        s.app.config.ask_name_before_export = true;
        s.app.start_export(&ctx);
        s.draw();
        assert!(s.app.name_ask.is_some() && !asks(&s));
        // A number, as it was: not asked about once more.
        s.key(egui::Key::Enter);
        assert!(!asks(&s) && s.app.name_ask.is_none());
        assert_eq!(
            named(&s).map(|n| (n.overwrite, n.asked)),
            Some((false, None))
        );
        finished(&mut s);
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
    }

    #[test]
    fn the_open_video_is_not_offered_to_be_replaced() {
        each(|panel| {
            let mut s = screen(panel);
            let ctx = s.context();
            let (dir, _) = taken(&mut s);
            s.app.config.name_template = "{name}".into();
            s.app.start_export(&ctx);
            s.draw();
            assert!(asks(&s) && shows(&s, t("taken.own")) && shows(&s, "clip_2.mp4"));
            let replace = s.one(Role::Button, t("name_ask.replace"));
            assert!(!replace.enabled);
            s.click(replace.rect.center());
            assert!(asks(&s) && s.app.again.is_none());
            s.key(egui::Key::Escape);
            // Nor in the window with the name.
            s.app.config.ask_name_before_export = true;
            s.app.start_export(&ctx);
            s.app.name_ask.as_mut().unwrap().overwrite = true;
            s.draw();
            assert!(shows(&s, t("taken.own")) && shows(&s, "clip_2.mp4"));
            assert!(s.all(Role::CheckBox, t("name_ask.overwrite")).is_empty());
            s.key(egui::Key::Enter);
            assert_eq!(named(&s).map(|n| n.overwrite), Some(false));
            finished(&mut s);
            let source = dir.path().join("clip.mp4");
            assert_eq!(std::fs::read(source).unwrap(), b"source");
        });
    }

    #[test]
    fn every_folder_with_that_name_is_asked_about() {
        let mut s = screen(true);
        let ctx = s.context();
        let (_dir, old) = taken(&mut s);
        let second = tempfile::tempdir().unwrap();
        s.app.config.export_dirs.insert(
            0,
            config::ExportDir {
                path: second.path().into(),
                selected: true,
            },
        );
        // Only the second folder has one.
        s.app.start_export(&ctx);
        assert_eq!(
            s.app.taken_ask.as_ref().unwrap().files,
            std::slice::from_ref(&old)
        );
        s.app.taken_ask = None;
        // Both, one of them with a number already.
        for name in ["clip_cut.mp4", "clip_cut_2.mp4"] {
            std::fs::write(second.path().join(name), b"old").unwrap();
        }
        s.app.start_export(&ctx);
        s.draw();
        let ask = s.app.taken_ask.clone().unwrap();
        assert_eq!(ask.files, [second.path().join("clip_cut.mp4"), old]);
        assert_eq!(ask.numbered, ["clip_cut_3.mp4", "clip_cut_2.mp4"]);
        assert!(shows(&s, "clip_cut_3.mp4, clip_cut_2.mp4"));
        // Another file is opened meanwhile: the question was not about it.
        let doc = s.app.doc.as_mut().unwrap();
        let mut info = (*doc.media.info).clone();
        info.path = "no such folder/other.mp4".into();
        doc.media.info = Arc::new(info);
        s.draw();
        assert!(!asks(&s) && s.app.taken_ask.is_none() && s.app.again.is_none());
    }

    /// From the button to the file, with ffmpeg.
    #[test]
    fn the_answer_is_what_becomes_of_the_file() {
        let Ok(tools) = FfTools::locate() else {
            eprintln!("ffmpeg/ffprobe not found, skipping");
            return;
        };
        let mut s = screen(true);
        let ctx = s.context();
        let (dir, old) = taken(&mut s);
        let source = dir.path().join("clip.mp4");
        let made = process::command(&tools.ffmpeg, process::Priority::Normal)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x240:rate=30:duration=4")
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(made.success());
        let info = framecut_core::probe::probe(&tools, &source, &CancelToken::new()).unwrap();
        s.app.tools = Ok(tools);
        s.app.config.encoder = EncoderChoice::Cpu;
        let doc = s.app.doc.as_mut().unwrap();
        doc.sel = (0.5, 2.5);
        doc.tracks.clear();
        doc.media.info = Arc::new(info);
        s.draw();
        let before = std::fs::read(&source).unwrap();
        let mut save = |label: &str| {
            s.app.start_export(&ctx);
            s.draw();
            s.click(button(&s, label).center());
            finished(&mut s);
            if let ExportState::Failed(f) = &s.app.export {
                panic!("{}", f.message);
            }
            s.app.last_done.as_ref().unwrap().path.clone()
        };
        let second = dir.path().join("clip_cut_2.mp4");
        assert_eq!(save(t("taken.add_number")), second);
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        assert_eq!(save(t("name_ask.replace")), old);
        assert!(std::fs::metadata(&old).unwrap().len() > 1000);
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        names.sort();
        assert_eq!(names, [source.clone(), old, second]);
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    #[test]
    fn no_file_is_opened_over_an_export() {
        let mut s = screen(true);
        let _tx = start(&mut s);
        let ctx = egui::Context::default();
        s.app.open(&ctx, "other.mp4".into());
        assert!(s.app.opening.is_none() && s.app.notice.is_some());
        assert!(!s.app.action_allowed(Action::NextFile));
        // Looking at the video goes on.
        assert!(s.app.action_allowed(Action::PlayPause));
    }

    /// «Около 15 с» comes a moment after the settings change, maybe while a
    /// button under it is held down.
    #[test]
    fn a_line_that_comes_above_does_not_take_a_click() {
        let mut s = screen(true);
        let known = |s: &Screen| s.app.time_line.shown.is_some();
        finish(&mut s, Err(failure()));
        s.app.time_line = TimeLine::default();
        s.pass(Vec::new());
        let at = button(&s, t("common.close")).center();
        assert!(!known(&s));
        s.point(at, true);
        std::thread::sleep(Duration::from_millis(200));
        s.pass(Vec::new());
        assert!(known(&s));
        s.pass(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(s.app.face(), Face::Button);
    }

    /// At rest nothing is drawn again: with the button, the card, the
    /// failure, the line about the last file.
    #[test]
    fn nothing_is_redrawn_once_it_is_still() {
        for panel in [true, false] {
            let mut s = screen(panel);
            moving(&mut s);
            // As if the first picture had come: Play is prepared after it.
            s.app.doc.as_mut().unwrap().media.first_frame_shown();
            // Threads of the open file end at their own time and ask for a frame
            // once; whatever keeps asking never gives a quiet third of a second.
            let still = |s: &mut Screen, what: &str| {
                let mut quiet = 0;
                for _ in 0..300 {
                    s.pass(Vec::new());
                    let rests = s.next_frame == Duration::MAX;
                    quiet = if rests { quiet + 1 } else { 0 };
                    if quiet == 12 {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
                let why = s.context().repaint_causes();
                panic!("{what}, panel {panel}: {:?} {why:?}", s.next_frame);
            };
            still(&mut s, "the button");
            finish(&mut s, Ok(done()));
            still(&mut s, "the card");
            // «Скопировано» goes by itself: one frame then, none before.
            s.app.done_view.as_mut().unwrap().copied_at = Some(Instant::now());
            s.pass(Vec::new());
            button(&s, t("result.copied"));
            let wait = s.next_frame;
            assert!(
                wait > Duration::from_millis(900) && wait <= COPIED_FOR,
                "{wait:?}"
            );
            std::thread::sleep(COPIED_FOR);
            s.pass(Vec::new());
            button(&s, t("common.copy"));
            still(&mut s, "the card after a copy");
            s.app.doc.as_mut().unwrap().sel = (1.0, 2.0);
            still(&mut s, "the last file");
            finish(&mut s, Err(failure()));
            still(&mut s, "a failure");
        }
    }

    /// Where the card's top is, frame by frame of 10 ms after `then`.
    fn heights(s: &mut Screen, frames: usize, then: impl FnOnce(&mut Screen)) -> Vec<f32> {
        then(s);
        (0..frames)
            .map(|_| {
                s.frame_after(0.01, Vec::new());
                let ctx = s.context();
                s.app.slot_height(&ctx)
            })
            .collect()
    }

    #[test]
    fn the_card_opens_and_closes_in_its_time() {
        let mut s = screen(true);
        moving(&mut s);
        let tx = start(&mut s);
        tx.send(encoding(0.9)).unwrap();
        s.draw();
        let up = heights(&mut s, 40, |_| {
            tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
        });
        let full = *up.last().unwrap();
        assert!(full > EXPORT_H + 80.0, "{full}");
        assert!(up.windows(2).all(|w| w[1] >= w[0]), "{up:?}");
        // One frame measures it, then 180 ms.
        let there = up.iter().position(|&h| h == full).unwrap();
        assert!((17..=20).contains(&there), "{there}: {up:?}");
        assert!(up[5] > EXPORT_H && up[5] < full, "{up:?}");
        let down = heights(&mut s, 40, |s| s.app.done_view = None);
        assert!(down.windows(2).all(|w| w[1] <= w[0]), "{down:?}");
        let there = down.iter().position(|&h| h == EXPORT_H).unwrap();
        assert!((13..=16).contains(&there), "{there}: {down:?}");
    }

    #[test]
    fn with_animations_off_in_windows_everything_is_there_at_once() {
        let mut s = screen(true);
        moving(&mut s);
        s.app.system_anim = false;
        let tx = start(&mut s);
        s.draw();
        let up = heights(&mut s, 6, |_| {
            tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
        });
        // The first frame measures the card.
        assert!(up[1..].iter().all(|h| *h == up[1]) && up[1] > EXPORT_H + 80.0);
        assert!(shows(&s, t("common.show_in_folder")));
    }

    #[test]
    fn the_lines_of_the_card_come_one_after_another() {
        let mut s = screen(true);
        moving(&mut s);
        let tx = start(&mut s);
        s.draw();
        tx.send(ExportMsg::Finished(Ok(done()))).unwrap();
        let top = |s: &Screen, text: &str| {
            let found = s.texts.iter().filter(|(t, _, _)| t == text);
            found.map(|(_, r, _)| r.top()).next_back()
        };
        // Each against its place in the card, which moves too as it opens.
        let mut rises: Vec<[f32; 2]> = Vec::new();
        let names = [t("result.saved"), t("common.open")];
        let mut gaps = Vec::new();
        for _ in 0..60 {
            s.frame_after(0.01, Vec::new());
            let open = button(&s, t("common.open")).top();
            let close = button(&s, t("common.close")).top();
            // Not drawn while the card has not opened that far.
            let title = top(&s, names[0]).map(|y| y - close);
            gaps.push([title, top(&s, names[1]).map(|y| y - open)]);
        }
        let rest = gaps.last().unwrap().map(Option::unwrap);
        for g in &gaps {
            rises.push([0, 1].map(|k| g[k].map_or(theme::ANIM_RISE, |y| y - rest[k])));
        }
        // From 8 below, up to its place; the buttons later than the title.
        assert!(rises.iter().flatten().all(|r| (-0.6..=8.6).contains(r)));
        let there = |k: usize| rises.iter().position(|r| r[k].abs() < 0.3).unwrap();
        assert!(rises[0][1] > 7.0, "{rises:?}");
        assert!(there(0) + 8 <= there(1), "{} {}", there(0), there(1));
        // The last line is there after 4 steps and its own time.
        assert!(there(1) <= 32, "{}", there(1));
    }

    /// In the narrowest panel and window every label is whole and nothing
    /// lies over anything else.
    #[test]
    fn the_cards_fit_the_least_width() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for panel in [true, false] {
                    let config = Config {
                        show_panels: panel,
                        panel_right_w: 0.0,
                        ..Config::default()
                    };
                    let least = screen(panel).app.minimums();
                    let size = if panel {
                        vec2(least.both_from() + 1.0, 900.0)
                    } else {
                        vec2(least.full.x, 700.0)
                    };
                    let mut s = Screen::new(size, config);
                    s.open_video();
                    let ask = TrashAsk {
                        source: "D:/очень длинное имя исходного файла, снятого вчера вечером.mp4"
                            .into(),
                        size: 5_000_000,
                        from: super::super::dialog::TrashFrom::Export,
                    };
                    finish(&mut s, Ok(done()));
                    s.app.done_view.as_mut().unwrap().ask = Some(ask);
                    s.draw();
                    let done = ["common.show_in_folder", "common.open", "common.copy"];
                    let asked = ["trash.to_bin", "common.cancel", "common.close"];
                    fits(&s, size, &[done, asked].concat());
                    finish(&mut s, Err(failure()));
                    let failed = [
                        "result.retry",
                        "result.pick_folder",
                        "result.open_log",
                        "common.close",
                    ];
                    fits(&s, size, &failed);
                }
            });
        }
    }

    fn fits(s: &Screen, size: egui::Vec2, labels: &[&'static str]) {
        let window = Rect::from_min_size(pos2(0.0, 0.0), size);
        let rects: Vec<Rect> = labels.iter().map(|l| button(s, t(l))).collect();
        for (k, r) in rects.iter().enumerate() {
            let what = t(labels[k]);
            assert!(window.contains_rect(*r), "{what}: {r:?} in {window:?}");
            for (n, other) in rects.iter().enumerate().skip(k + 1) {
                let over = r.shrink(0.5).intersects(other.shrink(0.5));
                assert!(!over, "{what} {r:?} and {} {other:?}", t(labels[n]));
            }
            // ✕ has no text; the others are written whole inside.
            if labels[k] == "common.close" {
                continue;
            }
            let text = s
                .texts
                .iter()
                .find(|(t, place, _)| t == what && r.contains(place.center()))
                .unwrap_or_else(|| panic!("{what}: {r:?} {:?}", s.texts));
            assert!(text.1.width() <= r.width() - 8.0, "{what}: {text:?} {r:?}");
        }
    }
}
