//! The editor: the row under the title, the picture, transport, timeline, the
//! hint row and the bar with the export mode, size and «Экспорт».

use eframe::egui::{
    Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, PopupCloseBehavior, Rect,
    Response, Sense, UiBuilder, epaint::RectShape, pos2, vec2,
};

use super::*;
use crate::theme::{BG, SIDE};
use crate::widgets::Icon;
use framecut_core::config::{OutputFormat, WaveMode};

pub(super) const ROW_H: f32 = 44.0;
/// Radius of Play in the transport row.
pub(super) const PLAY_R: f32 = widgets::PLAY_R;
/// Room above and below Play inside the transport row.
const TRANSPORT_PAD: f32 = 8.0;
/// The transport row: Play whole, with room above and below.
pub(super) const TRANSPORT_H: f32 = 2.0 * PLAY_R + 2.0 * TRANSPORT_PAD;
pub(super) const HINT_H: f32 = 26.0;
/// Between the preview card and the transport row (the editor's top margin).
const PREVIEW_GAP: f32 = 8.0;
/// Between the transport, the timeline and the hint row.
const EDITOR_GAP: f32 = 6.0;
/// The frame-step buttons beside Play.
const STEP_W: f32 = crate::icons::STEP_HIT;
/// Between the buttons' click areas.
const BUTTON_GAP: f32 = crate::icons::TRANSPORT_GAP;
/// Between the file buttons and the frame steps.
const FILE_GAP: f32 = 14.0;
/// Previous file, previous frame, Play, next frame, next file, with their gaps.
pub(super) const BUTTONS_W: f32 = STEP_W
    + FILE_GAP
    + STEP_W
    + BUTTON_GAP
    + 2.0 * PLAY_R
    + BUTTON_GAP
    + STEP_W
    + FILE_GAP
    + STEP_W;
/// «Экспорт» in the bottom bar.
pub(super) const EXPORT_W: f32 = 160.0;
/// Room the editor panel takes above and below the timeline: its top
/// margin, the transport, the hint row and the gaps between them. All of it
/// is laid out with these numbers alone, so a panel given an exact height
/// never spills over the picture.
pub(super) const EDITOR_FIXED_H: f32 = PREVIEW_GAP + TRANSPORT_H + EDITOR_GAP + EDITOR_GAP + HINT_H;

pub(super) const MODES: [(ExportMode, &str, &str); 3] = [
    (ExportMode::Fast, "mode.fast", "mode.fast_hint"),
    (ExportMode::Precise, "mode.precise", "mode.precise_hint"),
    (ExportMode::FitSize, "mode.fit", "mode.fit_hint"),
];

/// WebM is always encoded: «Как исходник» is VP9 at the source's size, not a copy.
pub(super) const WEBM_MODES: [(ExportMode, &str, &str); 3] = [
    (
        ExportMode::Fast,
        "mode.webm_source",
        "mode.webm_source_hint",
    ),
    (
        ExportMode::Precise,
        "mode.precise",
        "mode.webm_precise_hint",
    ),
    (ExportMode::FitSize, "mode.fit", "mode.webm_fit_hint"),
];

/// A GIF is made at its own width and rate, or made to fit a size.
pub(super) const GIF_MODES: [(ExportMode, &str, &str); 2] = [
    (ExportMode::Fast, "mode.gif_plain", "mode.gif_plain_hint"),
    (ExportMode::FitSize, "mode.fit", "mode.gif_fit_hint"),
];

/// The mode switch of an output format.
pub(super) fn modes_for(
    format: OutputFormat,
) -> &'static [(ExportMode, &'static str, &'static str)] {
    match format {
        OutputFormat::Mp4 => &MODES,
        OutputFormat::WebM => &WEBM_MODES,
        OutputFormat::Gif => &GIF_MODES,
    }
}

/// The output format as a segmented switch.
pub(super) const FORMATS: [(OutputFormat, &str, &str); 3] = [
    (OutputFormat::Mp4, "format.mp4", "format.mp4_hint"),
    (OutputFormat::WebM, "format.webm", "format.webm_hint"),
    (OutputFormat::Gif, "format.gif", "format.gif_hint"),
];

/// «MP4», «WebM (VP9)», «GIF».
pub(super) fn format_name(format: OutputFormat) -> &'static str {
    let k = FORMATS.iter().position(|f| f.0 == format).unwrap_or(0);
    t(FORMATS[k].1)
}

pub(super) fn format_tab_list() -> Vec<widgets::Tab<'static>> {
    FORMATS
        .iter()
        .map(|&(_, label, hint)| widgets::Tab::new(t(label), t(hint)))
        .collect()
}

pub(super) fn format_tabs(ui: &mut Ui, format: &mut OutputFormat, width: Option<f32>) {
    let tabs = format_tab_list();
    let mut k = FORMATS.iter().position(|f| f.0 == *format).unwrap_or(0);
    if widgets::segmented_tabs(ui, &mut k, &tabs, width).changed() {
        *format = FORMATS[k].0;
    }
}

/// Cells of the mode switch: `modes` names them by keys of the language tables.
pub(super) fn mode_tab_list(
    modes: &[(ExportMode, &'static str, &'static str)],
) -> Vec<widgets::Tab<'static>> {
    modes
        .iter()
        .map(|&(_, label, hint)| widgets::Tab::new(t(label), t(hint)))
        .collect()
}

/// The export mode as a segmented switch; `width`: `None` for its own.
pub(super) fn mode_tabs(
    ui: &mut Ui,
    mode: &mut ExportMode,
    modes: &[(ExportMode, &'static str, &'static str)],
    width: Option<f32>,
) {
    let tabs = mode_tab_list(modes);
    let mut k = modes.iter().position(|m| m.0 == *mode).unwrap_or(0);
    if widgets::segmented_tabs(ui, &mut k, &tabs, width).changed() {
        *mode = modes[k].0;
    }
}

/// Heights the transport and timeline may take: from what they need (and at
/// least [`config::TIMELINE_H_MIN`]) to a share of the window.
pub(super) fn editor_range(needed: f32, window_h: f32) -> (f32, f32) {
    let low = needed.max(config::TIMELINE_H_MIN).ceil();
    (
        low,
        (window_h * config::TIMELINE_H_MAX_SHARE).floor().max(low),
    )
}

/// A panel's frame: a fill and side margins.
pub(super) fn frame(fill: Color32, x: f32, top: f32, bottom: f32) -> Frame {
    Frame::new().fill(fill).inner_margin(Margin {
        left: x as i8,
        right: x as i8,
        top: top as i8,
        bottom: bottom as i8,
    })
}

/// The limit link when the size is not compared with one.
fn no_limit() -> &'static str {
    t("size.no_limit")
}
/// «Подогнать под лимит».
fn fit_link() -> &'static str {
    t("size.fit_link")
}
/// How high the bottom bar may get for a card about an export.
const BAR_CARD_H: config::Span = config::Span {
    min: 120.0,
    max: 360.0,
    default: 120.0,
};
/// The folder in the bottom bar is at most this wide.
const FOLDER_MAX_W: f32 = 260.0;
/// The speed control in the transport row: its height, its width with the
/// slider, folded to the field alone, its distance from «Выбрано …» and the
/// least distance from the frame step on its left.
pub(super) const SPEED_H: f32 = 30.0;
pub(super) const SPEED_FULL_W: f32 = 200.0;
pub(super) const SPEED_FOLDED_W: f32 = widgets::SPEED_FIELD_W;
pub(super) const SPEED_TO_CHOSEN: f32 = 20.0;
pub(super) const SPEED_MIN_GAP: f32 = 24.0;
/// Between the checkboxes and the speed control.
const CHECKS_GAP: f32 = 24.0;

/// What the transport row holds, measured.
#[derive(Clone, Copy, Debug)]
pub(super) struct TransportWidths {
    pub time: f32,
    pub total: f32,
    pub chosen: f32,
    pub speed: f32,
    pub checks: f32,
}

/// Where the transport row's parts go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TransportPlan {
    pub show_total: bool,
    pub buttons_x: f32,
    pub speed_x: f32,
    pub speed_w: f32,
    pub speed_folded: bool,
    /// The checkboxes' left edge, when they fit.
    pub checks_x: Option<f32>,
}

/// The transport row from `left` to `right`: the time on the left; the frame
/// steps and Play in the middle (moved aside only when there is no room);
/// «Выбрано …» on the right with the speed switch 20 before it, folded to one
/// button when the full one would come closer than 24 to the frame step; the
/// checkboxes left of the switch when they fit.
pub(super) fn plan_transport(left: f32, right: f32, w: TransportWidths) -> TransportPlan {
    let row_w = right - left;
    let show_total = row_w
        > w.time
            + 10.0
            + w.total
            + 24.0
            + BUTTONS_W
            + SPEED_MIN_GAP
            + w.speed
            + SPEED_TO_CHOSEN
            + w.chosen;
    let left_end =
        left + if show_total {
            w.time + 10.0 + w.total
        } else {
            w.time
        } + 24.0;
    let right_start = right - w.chosen - SPEED_TO_CHOSEN;
    let centred = (left + right) / 2.0 - BUTTONS_W / 2.0;
    let place = |speed_w: f32, checks: bool| {
        let speed_x = right_start - speed_w;
        let mut limit = speed_x - SPEED_MIN_GAP;
        let checks_x = speed_x - CHECKS_GAP - w.checks;
        if checks {
            limit = checks_x - SPEED_MIN_GAP;
        }
        let buttons_x = centred.min(limit - BUTTONS_W).max(left_end);
        let fits = buttons_x + BUTTONS_W <= limit + 0.01;
        (
            fits,
            TransportPlan {
                show_total,
                buttons_x,
                speed_x,
                speed_w,
                speed_folded: speed_w < w.speed,
                checks_x: checks.then_some(checks_x),
            },
        )
    };
    for (speed_w, checks) in [(w.speed, true), (SPEED_FOLDED_W, true), (w.speed, false)] {
        let (fits, plan) = place(speed_w, checks);
        if fits {
            return plan;
        }
    }
    place(SPEED_FOLDED_W, false).1
}

/// [`plan_transport`] with the number of frames after «Выбрано 43,9 с»
/// (`w.chosen` wide) when all the rest fits beside it, the speed at least
/// folded to its field; else the frames go first (`bare` wide), before the
/// length of the file or the checkboxes.
/// Returns whether the frames are shown.
pub(super) fn plan_chosen(
    left: f32,
    right: f32,
    w: TransportWidths,
    bare: f32,
) -> (TransportPlan, bool) {
    let plan = plan_transport(left, right, w);
    if plan.show_total && plan.checks_x.is_some() {
        return (plan, true);
    }
    let w = TransportWidths { chosen: bare, ..w };
    (plan_transport(left, right, w), false)
}

/// Where a picture of `size` pixels goes to be drawn pixel for pixel in
/// `place` (in points, at `ppp` pixels a point): centred on it, its corner
/// on a whole pixel. `None` when it is not about that size (a smaller file
/// is scaled up, a picture for another size scaled until the right one comes).
pub(super) fn one_to_one(place: Rect, size: [usize; 2], ppp: f32) -> Option<Rect> {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let (pw, ph) = (place.width() * ppp, place.height() * ppp);
    // Within two pixels: the decoded size is rounded to even numbers.
    if (w - pw).abs() > 2.0 || (h - ph).abs() > 2.0 {
        return None;
    }
    let left = (place.center().x * ppp - w / 2.0).round() / ppp;
    let top = (place.center().y * ppp - h / 2.0).round() / ppp;
    Some(Rect::from_min_size(pos2(left, top), vec2(w / ppp, h / ppp)))
}

/// The picture's place in `area`: as big as fits with its proportions
/// (`size`, as shown), centred. No bars around it: the card is the frame.
pub(super) fn fit_frame(area: Rect, size: (u32, u32)) -> Rect {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (area.width() / w).min(area.height() / h).max(0.0);
    Rect::from_center_size(area.center(), vec2(w * scale, h * scale))
}

/// Widths of the size line's parts, as [`App::size_line`] draws them: the
/// size with its dot (as wide for every size, so that nothing after it moves
/// while the cut changes), the limit caption ("· влезает в 25 МБ"), and
/// «Подогнать под лимит» with its gap (0 when there is none).
fn size_parts(ui: &Ui, s: &SizeStatus, size_font: f32) -> [f32; 3] {
    let p = ui.painter();
    let plain = |t: &str| {
        p.layout_no_wrap(t.to_string(), theme::font(theme::SIZE_BODY), MUTED)
            .size()
            .x
    };
    let dot = if s.limit.is_some() { DOT_W } else { 0.0 };
    let size = size_width(ui, &s.size, size_font);
    let after = widgets::tabular_width(ui, &s.after, theme::font(theme::SIZE_BODY));
    let caption = plain(&s.before) + plain(s.limit.as_deref().unwrap_or(no_limit())) + after;
    let fit = if s.fit_link.is_some() {
        16.0 + plain(fit_link())
    } else {
        0.0
    };
    [(dot + size).ceil(), caption.ceil(), fit.ceil()]
}

/// The dot before a size compared with the limit, with its gap.
const DOT_W: f32 = 16.0;

/// The dot: green when the file fits the limit, else dim; always there, so
/// that the text after it does not jump when that changes.
pub(super) fn limit_dot(ui: &mut Ui, fits: bool) {
    let (dot, _) = ui.allocate_exact_size(vec2(DOT_W, 20.0), Sense::hover());
    let color = if fits { theme::OK } else { theme::DIM };
    widgets::dot(ui.painter(), pos2(dot.left() + 4.0, dot.center().y), color);
}

/// "≈ 00,0 МБ": as long as a size gets, in each unit.
fn longest_sizes() -> [String; 2] {
    let value = i18n::decimal(99.9, 1);
    [
        format!("≈ {}", tr!("unit.mb", value = value)),
        format!("≈ {}", tr!("unit.gb", value = value)),
    ]
}

/// The width a size is given: the longest one's, or its own if that is more
/// («размер неизвестен»).
fn size_width(ui: &Ui, size: &str, size_font: f32) -> f32 {
    let width = |t: &str| widgets::tabular_width(ui, t, theme::semibold(size_font));
    let [mb, gb] = longest_sizes();
    width(size).max(width(&mb)).max(width(&gb))
}

/// Width of the widest limit caption: over the limit, by how much.
fn over_width(ui: &Ui, limit: &str) -> f32 {
    let by = tr!("unit.mb", value = i18n::decimal(99.9, 1));
    let text = format!(
        "{}{limit}{}",
        t("size.over"),
        tr!("size.over_by", size = by)
    );
    widgets::tabular_width(ui, &text, theme::font(theme::SIZE_BODY))
}

/// "D:\…": a path at its shortest, its drive (or server) alone.
fn drive_only(path: &Path) -> String {
    let full = path.display().to_string();
    let head = full
        .split(['\\', '/'])
        .find(|s| !s.is_empty())
        .unwrap_or("");
    if full.starts_with("\\\\") {
        format!("\\\\{head}\\…")
    } else {
        format!("{head}\\…")
    }
}

/// "0,48 с".
fn seconds_2(seconds: f64) -> String {
    tr!("unit.s", value = i18n::decimal(seconds.max(0.0), 2))
}

/// Bitrate, size and frame rate chosen by "fit to size".
pub(super) fn plan_text(plan: &sizefit::Plan, length: f64, limit_mb: f64) -> String {
    let fps = if (plan.fps - plan.fps.round()).abs() < 0.01 {
        format!("{:.0}", plan.fps)
    } else {
        i18n::decimal(plan.fps, 2)
    };
    let audio = match plan.audio_tracks {
        0 => t("plan.no_audio").to_string(),
        1 => tr!("plan.audio_one", kbps = plan.audio_kbps_per_track),
        n => tr!("plan.audio_many", n = n, kbps = plan.audio_kbps_per_track),
    };
    tr!(
        "plan.text",
        length = timecode(length),
        kbps = plan.video_kbps,
        width = plan.width,
        height = plan.height,
        fps = fps,
        audio = audio,
        size = mb_text(plan.expected_bytes),
        limit = export::format_mb(limit_mb),
    )
}

/// What "fit to size" had to lower, a sentence each.
pub(super) fn plan_notes(plan: &sizefit::Plan, info: &MediaInfo) -> Vec<String> {
    let (w, h) = info.video.display_size();
    let mut notes = Vec::new();
    if plan.scaled {
        notes.push(tr!("plan.scaled", width = w, height = h));
    }
    if plan.fps_reduced {
        notes.push(t("plan.fps_reduced").to_string());
    }
    if plan.capped {
        notes.push(t("plan.capped").to_string());
    }
    notes
}

impl App {
    /// Which side panels are shown, (left, right): switched on and with room
    /// next to the middle; in a narrowing window the left one goes first.
    pub(super) fn panels_shown(&self, ctx: &egui::Context) -> (bool, bool) {
        if !self.config.show_panels {
            return (false, false);
        }
        self.minimums().panels_fit(ctx.content_rect().width())
    }

    /// The full window.
    pub(super) fn full(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let window = ctx.content_rect();
        let mins = self.minimums();
        let (show_left, show_right) = self.panels_shown(&ctx);
        let status = self.size_status();
        let hold_thumbs = self.thumbs_held(&ctx);
        egui::Panel::top("row")
            .exact_size(ROW_H)
            .frame(frame(BG, theme::PAD, 0.0, 0.0))
            .show_separator_line(false)
            .show(ui, |ui| self.top_row(ui, show_left || show_right));
        let mut look = timeline::Look {
            compact: false,
            keyframes: self.config.show_keyframes,
            fragments: show_left,
            height: None,
            hold_thumbs,
            wave: self.config.wave_mode,
            volume_unit: self.config.volume_unit,
            smooth: self.config.smooth_timeline,
        };
        let fixed = EDITOR_FIXED_H;
        let editor_low = self.doc.as_ref().map_or(0.0, |doc| {
            editor_range(
                fixed + timeline::heights(look, doc.media.info.audio.len()).0,
                window.height(),
            )
            .0
        });
        // Under the row, the picture keeps its least height; the bar and the
        // editor share the rest.
        let below_picture = window.height() - ROW_H - theme::PREVIEW_MIN_H;
        let mut bar = None;
        let mut bar_h = 0.0;
        if !show_right && (status.is_some() || self.bar_needed()) {
            let bar_max =
                (below_picture - editor_low).clamp(config::BOTTOM_H.min, config::BOTTOM_H.max);
            let base = config::BOTTOM_H.clamp(self.sizes.bottom_h).min(bar_max);
            // A card may take of the picture too, down to half its least height.
            let room = window.height() - ROW_H - editor_low - theme::PREVIEW_MIN_H / 2.0;
            let cap = room.clamp(BAR_CARD_H.min, BAR_CARD_H.max).max(base);
            let extra = self.bar_extra(&ctx).min(cap - base);
            bar_h = base + extra;
            let shown = egui::Panel::bottom("bar")
                .exact_size(bar_h)
                .frame(frame(SIDE, theme::PAD, 0.0, 0.0))
                .show_separator_line(false)
                .show(ui, |ui| self.export_bar(ui, status.as_ref(), base, cap));
            bar = Some((shown.response.rect, bar_max, extra));
        }
        let (mut left, mut right) = (None, None);
        let (left_w, right_w) = if show_left {
            self.sizes.side_widths(window.width(), &mins)
        } else {
            (0.0, self.sizes.right_alone(window.width(), &mins))
        };
        if show_left {
            left = Some(self.left_panel(ui, status.as_ref(), left_w));
        } else {
            self.browser_rect = None;
        }
        if show_right {
            right = Some(self.right_panel(ui, status.as_ref(), right_w));
        }
        let mut editor = None;
        if let Some(doc) = &self.doc {
            let (low_tracks, natural_tracks) = timeline::heights(look, doc.media.info.audio.len());
            let (low, high) = editor_range(fixed + low_tracks, window.height());
            let range = (low, high.min(below_picture - bar_h).max(low));
            // Not dragged: as high as the tracks need, lower only when the
            // picture would get less than its least height.
            let height = match self.sizes.timeline_h {
                Some(h) => Some(h.clamp(range.0, range.1)),
                None if fixed + natural_tracks > range.1 => Some(range.1),
                None => None,
            };
            look.height = height.map(|h| h - fixed);
            let mut panel = egui::Panel::bottom("editor")
                .frame(frame(BG, theme::PAD, PREVIEW_GAP, 0.0))
                .show_separator_line(false)
                .resizable(false);
            if let Some(h) = height {
                panel = panel.exact_size(h);
            }
            let shown = panel.show(ui, |ui| {
                // Only the gaps below: egui's own spacing is not in EDITOR_FIXED_H.
                ui.spacing_mut().item_spacing.y = 0.0;
                self.transport(ui);
                ui.add_space(EDITOR_GAP);
                self.timeline_ui(ui, look);
                ui.add_space(EDITOR_GAP);
                let room = ui.available_height() - HINT_H;
                if height.is_some() && room > 0.0 {
                    ui.add_space(room);
                }
                self.hint_row(ui, status.as_ref(), false);
            });
            editor = Some((shown.response.rect, range));
        }
        self.update_playback(&ctx);
        self.update_resume(&ctx);
        self.update_reverse(&ctx);
        self.update_still(&ctx);
        self.prepare_playback(&ctx);
        // A file opened over the empty state: its view fades in, nothing moves.
        let shown = crate::anim::toggle(
            ui.ctx(),
            egui::Id::unique("file-view"),
            self.doc.is_some(),
            theme::ANIM_VIEW_MS,
        );
        if self.doc.is_none() && self.tools.is_ok() {
            // No file: the drop zone and «Недавние», no player or timeline.
            egui::CentralPanel::default()
                .frame(frame(BG, theme::PAD, theme::PAD, theme::PAD))
                .show(ui, |ui| self.empty_state(ui));
        } else {
            egui::CentralPanel::default()
                .frame(frame(BG, theme::PAD, 0.0, 0.0))
                .show(ui, |ui| {
                    if shown < 1.0 {
                        ui.multiply_opacity(shown.max(0.0));
                    }
                    self.preview(ui)
                });
        }
        self.splitters(ui, window, &mins, [left, right], bar, editor);
    }

    /// The lines between the panels: dragged to resize, double-clicked to go
    /// back to the default. Sizes reach the settings when the mouse is let go.
    fn splitters(
        &mut self,
        ui: &mut Ui,
        window: Rect,
        mins: &minimums::Minimums,
        [left, right]: [Option<Rect>; 2],
        bar: Option<(Rect, f32, f32)>,
        editor: Option<(Rect, (f32, f32))>,
    ) {
        use widgets::Split;
        let mut moved = false;
        let before = self.sizes;
        let (left_w, right_w) = match (left, right) {
            (Some(l), Some(r)) => (l.width(), r.width()),
            (Some(l), None) => (l.width(), 0.0),
            (None, Some(r)) => (0.0, r.width()),
            (None, None) => (0.0, 0.0),
        };
        let (left_span, right_span) = (mins.left_span(), mins.right_span());
        // A panel stops at what its content needs, and cannot push into the
        // middle's least width either.
        let side_max = |other: f32, span: config::Span| {
            (window.width() - mins.center_w - other).clamp(span.min, span.max)
        };
        if let Some(r) = left {
            let s = widgets::splitter(
                ui,
                egui::Id::unique("split-left"),
                Split::Vertical {
                    x: r.right() - 0.5,
                    y: r.y_range(),
                },
            );
            if let Some(x) = s.dragging {
                self.sizes.left_w =
                    (x - window.left()).clamp(left_span.min, side_max(right_w, left_span));
                // Squeezed by a narrow window, the other panel now keeps what it shows.
                self.sizes.right_w = right_w;
                moved = true;
            }
            if s.reset {
                self.sizes.left_w = left_span.default;
            }
            if s.released || s.reset {
                self.config.panel_left_w = self.sizes.left_w;
                self.config.panel_right_w = self.sizes.right_w;
            }
        }
        if let Some(r) = right {
            let s = widgets::splitter(
                ui,
                egui::Id::unique("split-right"),
                Split::Vertical {
                    x: r.left() + 0.5,
                    y: r.y_range(),
                },
            );
            if let Some(x) = s.dragging {
                self.sizes.right_w =
                    (window.right() - x).clamp(right_span.min, side_max(left_w, right_span));
                if left.is_some() {
                    self.sizes.left_w = left_w;
                }
                moved = true;
            }
            if s.reset {
                self.sizes.right_w = right_span.default;
            }
            if s.released || s.reset {
                self.config.panel_left_w = self.sizes.left_w;
                self.config.panel_right_w = self.sizes.right_w;
            }
        }
        if let Some((r, bar_max, extra)) = bar {
            let s = widgets::splitter(
                ui,
                egui::Id::unique("split-bar"),
                Split::Horizontal {
                    y: r.top() + 0.5,
                    x: r.x_range(),
                },
            );
            if let Some(y) = s.dragging {
                let base = window.bottom() - y - extra;
                self.sizes.bottom_h = config::BOTTOM_H.clamp(base).min(bar_max);
                moved = true;
            }
            if s.reset {
                self.sizes.bottom_h = config::BOTTOM_H.default;
            }
            if s.released || s.reset {
                self.config.bottom_h = self.sizes.bottom_h;
            }
        }
        if let Some((r, (low, high))) = editor {
            let s = widgets::splitter(
                ui,
                egui::Id::unique("split-editor"),
                Split::Horizontal {
                    y: r.top() + 0.5,
                    x: r.x_range(),
                },
            );
            if let Some(y) = s.dragging {
                self.sizes.timeline_h = Some((r.bottom() - y).clamp(low, high).round());
                moved = true;
            }
            if s.reset {
                self.sizes.timeline_h = None;
            }
            if s.released || s.reset {
                self.config.timeline_h = self.sizes.timeline_h;
            }
        }
        self.splitting = moved;
        if moved {
            self.resized_at = Some(Instant::now());
        }
        if self.sizes != before {
            ui.ctx().request_repaint();
        }
    }
    /// «Открыть…» on the left; the file's format, the panels and the settings on the right.
    fn top_row(&mut self, ui: &mut Ui, panels: bool) {
        let ctx = ui.ctx().clone();
        let can_open = self.tools.is_ok() && self.can_open();
        let mut open = false;
        let mut next = false;
        let mut toggle_panels = false;
        let mut settings = false;
        let mut info = false;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            open = ui
                .add_enabled_ui(can_open, |ui| widgets::link(ui, t("view.open"), false))
                .inner
                .on_hover_text(format!(
                    "{}\n{}",
                    self.hint(t("action.open_file"), Action::OpenFile),
                    t("view.open_or_drop")
                ))
                .clicked();
            if !self.queue.is_empty() {
                next = ui
                    .add_enabled_ui(can_open, |ui| {
                        widgets::link(
                            ui,
                            &tr!("view.next_in_queue", count = self.queue.len()),
                            false,
                        )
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
            if let Some(opening) = &self.opening {
                // Text only, no spinner: nothing moves on screen while it waits.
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
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mins = self.minimums();
                let hint =
                    if self.config.show_panels && ctx.content_rect().width() < mins.both_from() {
                        format!(
                            "{}.\n{}",
                            self.hint(t("view.panels"), Action::TogglePanels),
                            tr!(
                                "view.panels_need",
                                both = mins.both_from(),
                                right = mins.right_from()
                            )
                        )
                    } else if panels {
                        self.hint(t("view.hide_panels"), Action::TogglePanels)
                    } else {
                        self.hint(t("view.show_panels"), Action::TogglePanels)
                    };
                toggle_panels = widgets::icon_button(ui, Icon::Panels, 28.0, &hint).clicked();
                settings = widgets::icon_button(
                    ui,
                    Icon::Gear,
                    28.0,
                    &self.hint(t("settings.title"), Action::OpenSettings),
                )
                .clicked();
                // «i»: the same window as Ctrl+I; dim without a file.
                let info_hint = self.hint(t("info.button_hint"), Action::FileInfo);
                info = ui
                    .add_enabled_ui(self.doc.is_some(), |ui| {
                        widgets::toolbar_button(ui, Icon::Info, &info_hint)
                    })
                    .inner
                    .clicked();
                if let Some(doc) = &self.doc {
                    let info = &doc.media.info;
                    let v = &info.video;
                    let (w, h) = v.display_size();
                    let mut fps = format!("{:.3}", v.fps())
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .to_string();
                    if v.is_variable_fps() {
                        fps += t("view.variable_fps");
                    }
                    let audio = match info.audio.len() {
                        0 => t("plan.no_audio").to_string(),
                        n => tr!(
                            "view.audio_codecs",
                            n = n,
                            codecs = info
                                .audio
                                .iter()
                                .map(|a| a.codec.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    };
                    widgets::text(
                        ui,
                        tr!(
                            "view.format",
                            width = w,
                            height = h,
                            fps = fps,
                            length = short_time(info.duration)
                        ),
                        theme::font(theme::SIZE_BODY),
                        MUTED,
                    )
                    .on_hover_text(tr!(
                        "view.format_hint",
                        path = info.path.display(),
                        codec = v.codec,
                        audio = audio,
                        length = timecode(info.duration)
                    ));
                    let status = lock(&doc.media.status).clone();
                    if !status.is_empty() {
                        // «Загрузка волны 40%»: the text says how far, no
                        // spinner keeps the window drawing meanwhile.
                        widgets::text_truncated(
                            ui,
                            status,
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    }
                }
            });
        });
        if open {
            self.open_dialog(&ctx);
        }
        if next {
            self.open_next_in_queue(&ctx);
        }
        if toggle_panels {
            self.config.show_panels = !self.config.show_panels;
        }
        if info {
            self.info_open = true;
        }
        if settings {
            self.settings_open = !self.settings_open;
            self.cache_used = None;
        }
    }

    /// The time code, frame steps around Play, and the selection's length.
    fn transport(&mut self, ui: &mut Ui) {
        let playing = self.player.is_playing();
        let Some(doc) = &self.doc else { return };
        let (cursor, duration) = (doc.cursor, doc.media.info.duration);
        let frame = doc.media.info.video.frame_duration();
        let selected = doc.sel.1 - doc.sel.0;
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), TRANSPORT_H), Sense::hover());
        let painter = ui.painter().clone();
        let cy = rect.center().y;

        // Left: "00:12.300 / 00:40.120".
        let time = painter.layout_job(theme::tabular(
            ui.ctx(),
            &timecode(cursor),
            theme::light(theme::SIZE_TIMECODE),
            TEXT,
        ));
        let total = painter.layout_job(theme::tabular(
            ui.ctx(),
            &format!("/ {}", timecode(duration)),
            theme::font(theme::SIZE_BODY),
            MUTED,
        ));
        let time_w = time.size().x;
        let total_w = total.size().x;
        // The small text sits on the big one's baseline.
        let base = cy + time.size().y * 0.28;
        let time_rect =
            Rect::from_min_size(pos2(rect.left(), cy - time.size().y / 2.0), time.size());
        if let Some((text, first)) = &mut self.time_entry {
            // Typed: «01:32:10», «01:32.5», «92», «2218f»; Enter goes there.
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_center_size(
                        pos2(rect.left() + time_w.max(130.0) / 2.0, cy),
                        vec2(time_w.max(130.0), theme::FIELD_H),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let end = widgets::entry(&mut child, "time-entry", text, time_w.max(130.0), *first);
            *first = false;
            match end {
                Some(widgets::EntryEnd::Commit) => {
                    let typed = framecut_core::timefmt::parse(text);
                    self.time_entry = None;
                    // Something unreadable: the playhead stays where it was.
                    if let Some(t) = typed {
                        self.seek(t.min(duration));
                    }
                }
                Some(widgets::EntryEnd::Cancel) => self.time_entry = None,
                None => {}
            }
        } else {
            painter.galley(time_rect.min, time, TEXT);
            let click = ui
                .interact(time_rect, ui.scope_id().with("timecode"), Sense::click())
                .on_hover_text(t("view.time_entry_hint"));
            if click.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            if click.clicked() {
                self.time_entry = Some((timecode(cursor), true));
            }
        }

        // Right: "Выбрано 18,7 с (1122 кадра)" against the edge, in the room
        // the longest cut of this file takes; the two checkboxes left of it.
        let [chosen_full, chosen_bare] = chosen_widths(ui, duration, frame);
        let checks_w = 14.0
            + 8.0
            + painter
                .layout_no_wrap(
                    t("action.loop").into(),
                    theme::font(theme::SIZE_BODY),
                    MUTED,
                )
                .size()
                .x
            + 20.0
            + 14.0
            + 8.0
            + painter
                .layout_no_wrap(
                    t("view.keyframes").into(),
                    theme::font(theme::SIZE_BODY),
                    MUTED,
                )
                .size()
                .x;

        // The speed: L's or the slider's; J's backward speed is shown too.
        let reverse = self.reverse_speed();
        let current = self.play_speed();
        let (plan, frames) = plan_chosen(
            rect.left(),
            rect.right(),
            TransportWidths {
                time: time_w,
                total: total_w,
                chosen: chosen_full,
                speed: SPEED_FULL_W,
                checks: checks_w,
            },
            chosen_bare,
        );
        let chosen = painter.layout_job(theme::tabular(
            ui.ctx(),
            &chosen_text(selected, frames),
            theme::font(theme::SIZE_BODY),
            TEXT,
        ));
        let chosen_rect = Rect::from_min_size(
            pos2(rect.right() - chosen.size().x, cy - chosen.size().y / 2.0),
            chosen.size(),
        );
        if !frames && chosen_full > chosen_bare {
            ui.interact(chosen_rect, ui.scope_id().with("chosen"), Sense::hover())
                .on_hover_text(chosen_text(selected, true));
        }
        self.checks_hidden = plan.checks_x.is_none();
        if plan.show_total {
            painter.galley(
                pos2(rect.left() + time_w + 10.0, base - total.size().y * 0.78),
                total,
                MUTED,
            );
        }
        painter.galley(chosen_rect.min, chosen, TEXT);

        let mut middle = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    pos2(plan.buttons_x, cy - PLAY_R),
                    vec2(BUTTONS_W, 2.0 * PLAY_R),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        middle.spacing_mut().item_spacing.x = BUTTON_GAP;
        let hints = (
            self.hint(t("view.prev_frame"), Action::PrevFrame),
            self.hint(t("view.play_pause"), Action::PlayPause),
            self.hint(t("view.next_frame"), Action::NextFrame),
            self.hint(t("view.loop_hint"), Action::Loop),
        );
        // Whatever happens around it, nothing of the row is drawn outside it.
        middle.set_clip_rect(rect.intersect(ui.clip_rect()));
        let (before, after) = self.neighbours();
        let file_hints = (
            self.hint(t("view.prev_file"), Action::PrevFile),
            self.hint(t("view.next_file"), Action::NextFile),
        );
        let prev_file = middle
            .add_enabled_ui(before.is_some(), |ui| {
                widgets::transport_button(ui, Icon::PrevFile, STEP_W, false, &file_hints.0)
            })
            .inner
            .clicked();
        middle.add_space(FILE_GAP - BUTTON_GAP);
        let prev = widgets::transport_button(&mut middle, Icon::PrevFrame, STEP_W, false, &hints.0)
            .clicked();
        let toggle = widgets::play_button(&mut middle, playing, PLAY_R)
            .on_hover_text(&hints.1)
            .clicked();
        let next = widgets::transport_button(&mut middle, Icon::NextFrame, STEP_W, false, &hints.2)
            .clicked();
        middle.add_space(FILE_GAP - BUTTON_GAP);
        let next_file = middle
            .add_enabled_ui(after.is_some(), |ui| {
                widgets::transport_button(ui, Icon::NextFile, STEP_W, false, &file_hints.1)
            })
            .inner
            .clicked();
        if prev_file {
            self.switch_file(ui.ctx(), false);
        }
        if next_file {
            self.switch_file(ui.ctx(), true);
        }

        let mut switch = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    pos2(plan.speed_x, cy - SPEED_H / 2.0),
                    vec2(plan.speed_w, SPEED_H),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        switch.set_clip_rect(rect.intersect(ui.clip_rect()));
        switch.spacing_mut().item_spacing.x = 8.0;
        let mut speed = current;
        let new_speed = widgets::speed(
            &mut switch,
            &mut speed,
            plan.speed_w,
            SPEED_H,
            !plan.speed_folded,
            reverse,
        )
        .changed()
        .then_some(speed);

        if let Some(checks_x) = plan.checks_x {
            let mut right = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        pos2(checks_x, cy - 14.0),
                        pos2(checks_x + checks_w, cy + 14.0),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            right.spacing_mut().item_spacing.x = 20.0;
            widgets::checkbox(
                &mut right,
                &mut self.config.loop_playback,
                t("action.loop"),
                MUTED,
            )
            .on_hover_text(&hints.3);
            widgets::checkbox(
                &mut right,
                &mut self.config.show_keyframes,
                t("view.keyframes"),
                MUTED,
            )
            .on_hover_text(t("view.keyframes_hint"));
        }
        if prev {
            self.step(-self.frame_step());
        }
        if toggle {
            self.toggle_play();
        }
        if next {
            self.step(self.frame_step());
        }
        if let Some(speed) = new_speed {
            self.set_speed(speed);
        }
    }

    /// The timeline, and what its mouse work changes.
    pub(super) fn timeline_ui(&mut self, ui: &mut Ui, look: timeline::Look) {
        let fast = self.fast();
        let Some(doc) = &mut self.doc else { return };
        let out = doc.timeline.show(
            ui,
            &mut doc.media,
            &mut doc.tracks,
            doc.cursor,
            &mut doc.sel,
            fast,
            look,
        );
        if out.tracks_changed {
            self.player.set_gains(&doc.gains());
        }
        if out.wave_toggled {
            self.config.wave_mode = match self.config.wave_mode {
                WaveMode::Normalized => WaveMode::Normal,
                WaveMode::Normal => WaveMode::Normalized,
            };
        }
        doc.scrubbing = out.scrubbing;
        if let Some(t) = out.handle_moved {
            doc.override_time = Some(t);
        }
        if let Some(t) = out.seek {
            self.seek(t);
        }
    }

    /// Under the timeline: where the cut really begins, warnings; on the right
    /// the last saved file.
    pub(super) fn hint_row(&mut self, ui: &mut Ui, status: Option<&SizeStatus>, compact: bool) {
        let fast = self.fast();
        let mut notes: Vec<String> = Vec::new();
        if let Some(doc) = &self.doc
            && fast
            && doc.sel.1 > doc.sel.0
        {
            let start = doc.sel.0;
            let keyframe = lock(&doc.media.index).keyframe_at_or_before(start);
            match keyframe {
                Some(k) if start - k >= 0.001 => {
                    notes.push(tr!("view.start_moves", time = seconds_2(start - k)));
                }
                Some(_) => {}
                None => doc.media.need_index(start - 10.0, start + 1.0),
            }
        }
        if let Some(warning) =
            status.and_then(|s| s.warning.clone().or_else(|| s.codec_warning.clone()))
        {
            notes.push(warning);
        }
        if let Some(err) = &self.player.audio_error {
            notes.push(err.clone());
        }

        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HINT_H), Sense::hover());
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 12.0;
        let mut reveal = None;
        let mut open = None;
        let mut copy = None;
        let mut fit = false;
        // A newer release found by the background check: a link at the right
        // end, to «Обновления» in the settings. Nothing pops up.
        if let Some(note) = self.config.update_available.clone()
            && update::still_newer(Some(&note), env!("CARGO_PKG_VERSION"))
            && widgets::link_sized(
                &mut row,
                &tr!("update.available", version = note.version),
                true,
                theme::SIZE_CAPTION,
            )
            .on_hover_text(t("update.available_hint"))
            .clicked()
        {
            self.config.settings_section = super::settings::Section::About.id().into();
            self.settings_open = true;
        }
        if compact {
            if let Some(Ok(())) = status.and_then(|s| s.fit_link.clone())
                && status.is_some_and(|s| !s.fits)
            {
                fit = widgets::link_sized(&mut row, fit_link(), true, theme::SIZE_CAPTION)
                    .on_hover_text(t("size.fit_link_hint"))
                    .clicked();
            }
            let room = (row.available_width() * 0.55).max(120.0);
            self.folder_button(&mut row, room, t("view.save_to"));
        } else if self.done_view.is_none()
            && let Some(done) = &self.last_done
        {
            if widgets::link_sized(
                &mut row,
                t("common.show_in_explorer"),
                false,
                theme::SIZE_CAPTION,
            )
            .clicked()
            {
                reveal = Some(done.path.clone());
            }
            if widgets::link_sized(&mut row, t("common.copy"), false, theme::SIZE_CAPTION)
                .on_hover_text(t("view.copy_hint"))
                .clicked()
            {
                copy = Some(done.path.clone());
            }
            if widgets::link_sized(&mut row, t("common.open"), false, theme::SIZE_CAPTION).clicked()
            {
                open = Some(done.path.clone());
            }
            let name = done
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let copies = done.copies.iter().filter(|c| c.result.is_ok()).count();
            let saved = if copies == 0 {
                tr!("view.saved", name = name)
            } else {
                tr!(
                    "view.saved_into",
                    folders = into_folders(copies + 1),
                    name = name
                )
            };
            let about = outcome::about(done);
            let room = (row.available_width() * 0.5).max(80.0);
            row.scope(|ui| {
                ui.set_max_width(room);
                widgets::text_truncated(ui, saved, theme::font(theme::SIZE_CAPTION), MUTED)
                    .on_hover_text(about);
            });
        }
        if !notes.is_empty() {
            let mut left = row.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        rect.min,
                        pos2(row.cursor().max.x - 12.0, rect.max.y),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let text = notes.join(" · ");
            widgets::tabular_truncated(&mut left, &text, theme::font(theme::SIZE_CAPTION), MUTED)
                .on_hover_text(text);
        }
        if let Some(path) = reveal {
            let _ = process::reveal_in_file_manager(&path);
        }
        if let Some(path) = open {
            let _ = process::open_with_default_app(&path);
        }
        if let Some(path) = copy {
            self.copy_to_clipboard(ui.ctx(), path);
        }
        if fit {
            self.set_export_mode(ExportMode::FitSize);
        }
    }

    /// The expected size and how it compares with the limit.
    pub(super) fn size_status(&self) -> Option<SizeStatus> {
        let doc = self.doc.as_ref()?;
        let info = &doc.media.info;
        let (start, end) = doc.sel;
        let mode = self.config.mode;
        let fit = self.fit_plan();
        let (est, refining) = self.current_estimate();
        let limit_mb = self.config.size_limit_mb;
        let limit_bytes = limit_mb * sizefit::MB;
        let limit_text = tr!("unit.mb", value = export::format_mb(limit_mb));
        let (size, remark, hover) = estimate_text(est.as_ref(), refining);
        let mut s = SizeStatus {
            fits: false,
            size,
            before: String::new(),
            limit: None,
            after: if remark.is_empty() {
                String::new()
            } else {
                format!(" · {remark}")
            },
            hover,
            used: None,
            spare: None,
            fit_link: None,
            plan: None,
            plan_notes: String::new(),
            warning: None,
            can_export: false,
            codec_warning: None,
        };
        // Empty, or past the end: «Экспорт» waits, and says why.
        if let Some((problem, why)) = self.range_check() {
            s.size = if problem == export::RangeProblem::PastEnd {
                t("size.past_end")
            } else {
                t("size.empty")
            }
            .into();
            s.after.clear();
            s.hover = why.clone();
            s.warning = Some(why);
            return Some(s);
        }
        s.can_export = !matches!(fit, Some(Err(_))) && self.folders_ready();
        // AV1 that nothing encodes here; AV1 on the processor, said before
        // the start.
        if self.codec_missing() {
            s.codec_warning = Some(t("av1.unavailable").into());
            s.can_export = false;
        } else if let Some(aom) = self.av1_on_cpu() {
            s.codec_warning = Some(
                if aom {
                    t("av1.very_slow")
                } else {
                    t("av1.longer")
                }
                .into(),
            );
        }
        let format = self.config.output_format;
        if format == OutputFormat::Gif && end - start > export::GIF_LONG_SECS {
            s.warning = Some(t("gif.long").into());
        }
        // «Под размер» for a GIF: the width and rate it steps down to.
        if format == OutputFormat::Gif && mode == ExportMode::FitSize {
            let gif = export::GifOptions {
                fps: self.config.gif_fps,
                width: self.config.gif_width,
            };
            s.limit = Some(limit_text);
            s.after.clear();
            match export::gif_fit(
                info,
                export::gif_plan(info, gif),
                end - start,
                limit_bytes as u64,
                export::GIF_BYTES_PER_PIXEL,
            ) {
                Some(fit) => {
                    let fps = super::panels::fps_text(fit.plan.fps);
                    let text = tr!(
                        "gif.plan",
                        width = fit.plan.width,
                        height = fit.plan.height,
                        fps = fps
                    );
                    s.size = format!("≈ {}", size_text(fit.expected));
                    s.fits = true;
                    s.before = t("size.fits_in").into();
                    s.used = Some(fit.expected as f64 / limit_bytes);
                    s.spare = Some(limit_bytes - fit.expected as f64);
                    s.hover = format!("{}\n{text}", t("gif.fit_hint"));
                    s.plan = Some(text);
                }
                None => {
                    let why = export::gif_refusal(info, gif, start, end, limit_mb).map_or_else(
                        || t("estimate.unknown").to_string(),
                        |r| export::explain_refusal(r, limit_mb),
                    );
                    s.size = t("size.wont_fit").into();
                    s.before = t("size.into_limit").into();
                    s.hover = why.clone();
                    s.warning = Some(why);
                    s.can_export = false;
                }
            }
            return Some(s);
        }
        match &fit {
            Some(Ok(plan)) => {
                let text = plan_text(plan, end - start, limit_mb);
                let notes = plan_notes(plan, info);
                s.size = format!("≈ {}", size_text(plan.expected_bytes));
                s.fits = true;
                s.before = t("size.fits_in").into();
                s.limit = Some(limit_text);
                s.after.clear();
                s.used = Some(plan.expected_bytes as f64 / limit_bytes);
                s.spare = Some(limit_bytes - plan.expected_bytes as f64);
                s.hover = format!("{}\n{text}", t("size.fit_mode_hint"));
                for note in &notes {
                    s.hover += "\n";
                    s.hover += note;
                }
                s.plan = Some(text);
                s.plan_notes = notes.join(" ");
                if plan.low_quality {
                    s.warning = Some(t("size.low_quality").into());
                }
            }
            Some(Err(refusal)) => {
                s.size = t("size.wont_fit").into();
                s.before = t("size.into_limit").into();
                s.limit = Some(limit_text);
                s.after.clear();
                s.hover = export::explain_refusal(*refusal, limit_mb);
                s.warning = Some(s.hover.clone());
            }
            None if self.config.show_size_limit => {
                if let Some(e) = &est {
                    let settings = Settings {
                        mode,
                        ..self.export_settings(doc)
                    };
                    let refusal = (mode != ExportMode::FitSize)
                        .then(|| estimate::fit_refusal(info, &settings, start, end, limit_mb))
                        .flatten();
                    let tight_share = if e.accuracy == Accuracy::Bitrate {
                        estimate::BITRATE_TIGHT_SHARE
                    } else {
                        estimate::TIGHT_SHARE
                    };
                    s.used = Some(e.bytes as f64 / limit_bytes);
                    s.spare = Some(limit_bytes - e.bytes as f64);
                    s.limit = Some(limit_text);
                    match estimate::verdict(e, limit_mb) {
                        Verdict::Fits => {
                            s.fits = true;
                            s.before = t("size.fits_in").into();
                        }
                        Verdict::Tight => {
                            s.fits = true;
                            s.before = t("size.tight").into();
                            s.hover += "\n";
                            s.hover += &tr!(
                                "size.tight_hint",
                                percent = ((1.0 - tight_share) * 100.0).round()
                            );
                        }
                        Verdict::Over(_) => {
                            let over = (e.bytes as f64 - limit_bytes).max(0.0) as u64;
                            s.before = t("size.over").into();
                            s.after = format!(
                                "{}{}",
                                tr!("size.over_by", size = size_text(over)),
                                s.after
                            );
                            if let Some(r) = refusal {
                                s.warning = Some(tr!(
                                    "size.not_even_fit",
                                    why = export::explain_refusal(r, limit_mb)
                                ));
                            }
                        }
                    }
                    s.fit_link = Some(match refusal {
                        Some(r) => Err(export::explain_refusal(r, limit_mb)),
                        None => Ok(()),
                    });
                }
            }
            None => {}
        }
        Some(s)
    }

    /// "● ≈ 18,4 МБ · влезает в 25 МБ": a click on the limit changes it.
    /// Returns whether «Подогнать под лимит» was clicked.
    /// `room` wide at most: short of room, «Подогнать под лимит» goes
    /// first, then the limit caption; the size itself always stays.
    pub(super) fn size_line(
        &mut self,
        ui: &mut Ui,
        s: &SizeStatus,
        size_font: f32,
        with_fit: bool,
        room: f32,
    ) -> bool {
        let [bare, caption, fit_w] = size_parts(ui, s, size_font);
        let show_caption = bare + caption <= room;
        // The link stays in its place while the caption before it changes.
        let widest = s.limit.as_deref().map_or(0.0, |l| over_width(ui, l));
        let caption = caption.max(widest);
        let show_fit = with_fit && show_caption && bare + caption + fit_w <= room;
        ui.spacing_mut().item_spacing.x = 0.0;
        if s.limit.is_some() {
            limit_dot(ui, s.fits);
        }
        let size = widgets::tabular_text(ui, &s.size, theme::semibold(size_font), TEXT)
            .on_hover_text(&s.hover);
        ui.add_space((size_width(ui, &s.size, size_font) - size.rect.width()).max(0.0));
        let caption_x = ui.cursor().left();
        if show_caption {
            widgets::text(ui, &s.before, theme::font(theme::SIZE_BODY), MUTED);
            let limit = match &s.limit {
                Some(limit) => {
                    widgets::link(ui, limit, false).on_hover_text(t("size.change_limit"))
                }
                None => widgets::link(ui, no_limit(), false).on_hover_text(t("size.compare")),
            };
            self.limit_popup(&limit);
            widgets::tabular_text(ui, &s.after, theme::font(theme::SIZE_BODY), MUTED);
        }
        let mut fit = false;
        if show_fit && let Some(link) = &s.fit_link {
            let gap = caption_x + caption - ui.cursor().left();
            ui.add_space(gap.max(0.0) + 16.0);
            let r = ui
                .add_enabled_ui(link.is_ok(), |ui| widgets::link(ui, fit_link(), true))
                .inner;
            fit = match link {
                Ok(()) => r.on_hover_text(tr!(
                    "size.fit_link_long",
                    limit = export::format_mb(self.config.size_limit_mb)
                )),
                Err(why) => r.on_disabled_hover_text(why),
            }
            .clicked();
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        fit
    }

    /// The limit switch, under the limit that was clicked.
    fn limit_popup(&mut self, anchor: &Response) {
        egui::Popup::from_toggle_button_response(anchor)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .show(|ui| {
                ui.set_width(260.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                widgets::caption(ui, t("size.limit_caption"));
                limit_switch(
                    ui,
                    &mut self.config,
                    &mut self.custom_limit,
                    260.0,
                    widgets::TABS_H,
                );
                widgets::checkbox(
                    ui,
                    &mut self.config.show_size_limit,
                    t("size.compare"),
                    TEXT,
                );
            });
    }

    /// The bottom bar's row: mode tabs, the size, the folder and «Экспорт»;
    /// while saving, how long is left in place of the folder. Returns what
    /// was pressed where «Экспорт» is.
    pub(super) fn bottom_bar(
        &mut self,
        ui: &mut Ui,
        status: Option<&SizeStatus>,
    ) -> Option<outcome::Press> {
        let mut mode = self.config.mode;
        let row = ui.max_rect();
        // The switch on the left and «Экспорт» on the right always stay whole.
        let export_rect = Rect::from_min_size(
            pos2(row.right() - EXPORT_W, row.center().y - 20.0),
            vec2(EXPORT_W, 40.0),
        );
        let can_export = status.is_some_and(|s| s.can_export);
        let press = self.bar_button(ui, export_rect, can_export);
        // With no file there is nothing to choose.
        let Some(status) = status else { return press };
        // Between them the size line and the folder. Short of room, the size
        // line drops «Подогнать под лимит», then the limit caption; only then
        // does the folder's path get shorter, down to «D:\…».
        let modes = modes_for(self.config.output_format);
        let size_x = row.left() + widgets::tabs_width(ui, &mode_tab_list(modes)) + 28.0;
        let between = export_rect.left() - 12.0 - 16.0 - size_x;
        let [mut bare, _, _] = size_parts(ui, status, 14.0);
        if self.config.mode == ExportMode::FitSize {
            // A longer cut may not fit at all: the folder keeps its width.
            bare = bare.max(DOT_W + size_width(ui, t("size.wont_fit"), 14.0));
        }
        let folder_room = self
            .folder_width(ui, FOLDER_MAX_W)
            .min(between - bare)
            .max(self.folder_width(ui, 0.0));
        let folder_rect = Rect::from_min_max(
            pos2(export_rect.left() - 12.0 - folder_room, row.top()),
            pos2(export_rect.left() - 12.0, row.bottom()),
        );
        let saving = self.saving_line();
        let folder_rect = match &saving {
            Some(_) => folder_rect
                .with_min_x((export_rect.left() - 12.0 - between + bare).min(folder_rect.left())),
            None => folder_rect,
        };
        let mut folder_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(folder_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        match saving {
            Some(text) => {
                widgets::text_truncated(
                    &mut folder_ui,
                    &text,
                    theme::font(theme::SIZE_BODY),
                    MUTED,
                )
                .on_hover_text(&text);
            }
            None => self.folder_button(&mut folder_ui, folder_room, ""),
        }
        let left_rect =
            Rect::from_min_max(row.min, pos2(folder_ui.min_rect().left() - 16.0, row.max.y));
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        left.set_clip_rect(left_rect.intersect(ui.clip_rect()));
        mode_tabs(&mut left, &mut mode, modes, None);
        left.add_space(28.0);
        let room = left_rect.right() - left.cursor().left();
        let fit = self.size_line(&mut left, status, 14.0, true, room);
        ui.allocate_rect(row, Sense::hover());
        if fit {
            mode = ExportMode::FitSize;
        }
        self.set_export_mode(mode);
        press
    }

    /// The hover text of «Экспорт» / «Сохранить»: its shortcut, or why it is off.
    /// Why the selection cannot be exported, in words: empty, past the
    /// file's end. `None`: it can.
    pub(super) fn range_problem(&self) -> Option<String> {
        self.range_check().map(|(_, why)| why)
    }

    fn range_check(&self) -> Option<(export::RangeProblem, String)> {
        let doc = self.doc.as_ref()?;
        let info = &doc.media.info;
        export::check_range(
            doc.sel.0,
            doc.sel.1,
            info.duration,
            info.video.frame_duration(),
        )
        .err()
        .map(|p| (p, export::explain_range(p, info.duration)))
    }

    pub(super) fn export_hint(&self) -> String {
        if let Some(why) = self.range_problem() {
            return why;
        }
        if !self.folders_ready() {
            return t("folders.pick_export").into();
        }
        self.hint(t("export.button"), Action::Export)
    }

    /// «D:\Clips ▾» with one folder ticked, «2 папки ▾» with more; a click
    /// opens the folder list with its checkboxes.
    /// What [`Self::folder_button`] writes in `max_width`: the ticked
    /// folder, its path shortened in the middle and at last to «D:\…»;
    /// «2 папки» for more.
    fn folder_text(&self, ui: &Ui, max_width: f32, prefix: &str) -> String {
        let ticked = self.ticked_dirs();
        let width = |t: &str| {
            ui.painter()
                .layout_no_wrap(t.to_string(), theme::font(theme::SIZE_BODY), MUTED)
                .size()
                .x
        };
        let room = (max_width - 20.0 - width(prefix)).max(0.0);
        let shown = match ticked.as_slice() {
            [] if self.config.export_dirs.is_empty() => t("folders.folder").to_string(),
            [] => t("folders.none_ticked").to_string(),
            [one] => {
                let short = short_path(one, |t| width(t) <= room);
                if width(&short) <= room {
                    short
                } else {
                    drive_only(one)
                }
            }
            many => folders(many.len()),
        };
        format!("{prefix}{shown}")
    }

    /// Width [`Self::folder_button`] takes in `max_width`; with 0, the least it takes.
    fn folder_width(&self, ui: &Ui, max_width: f32) -> f32 {
        let text = self.folder_text(ui, max_width, "");
        (ui.painter()
            .layout_no_wrap(text, theme::font(theme::SIZE_BODY), MUTED)
            .size()
            .x
            + 20.0)
            .ceil()
    }

    pub(super) fn folder_button(&mut self, ui: &mut Ui, max_width: f32, prefix: &str) {
        let ticked = self.ticked_dirs();
        let font = theme::font(theme::SIZE_BODY);
        let width = |t: &str| {
            ui.painter()
                .layout_no_wrap(t.to_string(), font.clone(), MUTED)
                .size()
                .x
        };
        let shown = self.folder_text(ui, max_width, prefix);
        let text_w = width(&shown);
        let (rect, resp) = ui.allocate_exact_size(vec2(text_w + 20.0, 30.0), Sense::click());
        let color = if resp.hovered() || resp.is_pointer_button_down_on() {
            TEXT
        } else {
            MUTED
        };
        ui.painter().text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            &shown,
            font.clone(),
            color,
        );
        crate::icons::paint(
            ui.painter(),
            Icon::ChevronDown,
            pos2(rect.right() - 8.0, rect.center().y + 1.0),
            crate::icons::SIZE,
            color,
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let hover = if ticked.is_empty() {
            if self.config.export_dirs.is_empty() {
                t("folders.asked_on_export").to_string()
            } else {
                t("folders.pick_one").to_string()
            }
        } else {
            let list: Vec<String> = ticked.iter().map(|d| d.display().to_string()).collect();
            format!("{}\n{}", t("folders.where"), list.join("\n"))
        };
        let resp = resp.on_hover_text(hover);
        egui::Popup::from_toggle_button_response(&resp)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .show(|ui| {
                ui.set_width(320.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                self.folders_ui(ui, 320.0);
                widgets::divider(ui, 6.0);
                widgets::checkbox(
                    ui,
                    &mut self.config.auto_copy_to_clipboard,
                    t("set.auto_copy"),
                    TEXT,
                )
                .on_hover_text(t("set.auto_copy_desc"));
            });
    }

    /// «Папки экспорта»: a row per folder with its checkbox, the path cut in
    /// the middle and «Убрать»; «+ Добавить папку» under them.
    pub(super) fn folders_ui(&mut self, ui: &mut Ui, width: f32) {
        widgets::field_label(ui, t("folders.title"));
        let font = theme::font(theme::SIZE_BODY);
        let measure = |ui: &Ui, t: &str| {
            ui.painter()
                .layout_no_wrap(t.to_string(), font.clone(), MUTED)
                .size()
                .x
        };
        let ticked = self.ticked_dirs().len();
        let mut remove = None;
        let mut open = None;
        let mut blocked = false;
        for k in 0..self.config.export_dirs.len() {
            let missing = self.missing_dirs.get(k).copied().unwrap_or(false);
            let dir = &mut self.config.export_dirs[k];
            let (row, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
            let mut line = ui.new_child(
                UiBuilder::new()
                    .max_rect(row)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            line.spacing_mut().item_spacing.x = 8.0;
            let mut on = dir.selected && !missing;
            let check = line
                .add_enabled_ui(!missing, |ui| widgets::checkbox(ui, &mut on, "", TEXT))
                .inner;
            if check.changed() {
                if !on && ticked <= 1 {
                    blocked = true;
                } else {
                    dir.selected = on;
                }
            }
            // «Убрать» keeps a zone of its own; the path takes the rest.
            const REMOVE_W: f32 = 56.0;
            let room = width - 14.0 - 8.0 - REMOVE_W - 8.0;
            let shown = short_path(&dir.path, |t| measure(&line, t) <= room);
            let color = if missing { theme::DIM } else { TEXT };
            let mut path_ui = line.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(line.cursor().min, vec2(room, 26.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let text =
                widgets::text(&mut path_ui, &shown, font.clone(), color).interact(Sense::click());
            let text = if missing {
                text.on_hover_text(format!("{}\n{}", t("folders.missing"), dir.path.display()))
            } else {
                text.on_hover_text(format!(
                    "{}\n{}",
                    dir.path.display(),
                    t("folders.click_to_open")
                ))
            };
            if text.hovered() && !missing {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if text.clicked() && !missing {
                open = Some(dir.path.clone());
            }
            let zone = Rect::from_min_max(pos2(row.right() - REMOVE_W, row.top()), row.max);
            let mut right = line.new_child(
                UiBuilder::new()
                    .max_rect(zone)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            if widgets::link_sized(&mut right, t("folders.remove"), false, theme::SIZE_CAPTION)
                .on_hover_text(t("folders.remove_hint"))
                .clicked()
            {
                remove = Some(k);
            }
        }
        if self.config.export_dirs.is_empty() {
            widgets::text(
                ui,
                t("folders.asked_first"),
                theme::font(theme::SIZE_CAPTION),
                MUTED,
            );
        }
        if widgets::link(ui, t("folders.add"), false).clicked() {
            self.add_export_dir();
        }
        if blocked {
            self.folder_warning = Some(Instant::now());
        }
        let warned = self
            .folder_warning
            .is_some_and(|at| at.elapsed().as_secs_f32() < 4.0);
        if warned || !self.folders_ready() {
            widgets::text(
                ui,
                t("folders.pick_one"),
                theme::font(theme::SIZE_CAPTION),
                TEXT,
            );
            if let Some(at) = self.folder_warning.filter(|_| warned) {
                ui.ctx().request_repaint_after(
                    std::time::Duration::from_secs(4).saturating_sub(at.elapsed()),
                );
            }
        }
        if let Some(k) = remove {
            self.config.remove_export_dir(k);
            self.dirs_stale = true;
        }
        if let Some(dir) = open {
            let _ = process::open_with_default_app(&dir);
        }
    }
    /// The picture on its card, or what to do when there is none.
    pub(super) fn preview(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let card = theme::snap(&ctx, ui.available_rect_before_wrap());
        if card.width() < 4.0 || card.height() < 4.0 {
            return;
        }
        let painter = ui.painter_at(card);
        // A dark card only as a stand-in: with a file the picture is the card.
        if self.doc.is_none() {
            painter.rect_filled(card, CornerRadius::same(theme::R_CARD), theme::PREVIEW_BG);
        }
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty())
            || (egui::DragAndDrop::has_payload_of_type::<DraggedVideo>(&ctx)
                && ctx.pointer_latest_pos().is_some_and(|p| card.contains(p)));
        let centered = |ui: &mut Ui, height: f32| {
            let top = card.center().y - height / 2.0;
            ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        pos2(card.left() + 24.0, top),
                        pos2(card.right() - 24.0, card.bottom()),
                    ))
                    .layout(Layout::top_down(Align::Center)),
            )
        };
        let mut open = false;
        let mut download = false;
        match (&self.tools, &mut self.doc) {
            (Err(missing), _) => {
                let mut ui = centered(ui, 90.0);
                widgets::text(
                    &mut ui,
                    tr!("tools.missing", names = missing.join(", ")),
                    theme::semibold(theme::SIZE_BODY),
                    TEXT,
                );
                widgets::text(
                    &mut ui,
                    t("tools.how"),
                    theme::font(theme::SIZE_BODY),
                    MUTED,
                );
                download = widgets::link(&mut ui, "ffmpeg.org/download.html", true).clicked();
            }
            (Ok(_), None) => {
                let mut ui = centered(ui, 70.0);
                widgets::text(
                    &mut ui,
                    t("preview.drop"),
                    theme::semibold(theme::SIZE_BODY),
                    TEXT,
                );
                ui.horizontal(|ui| {
                    // Centred as a pair.
                    let pair = format!("{} {}", t("preview.or_pick"), t("view.open"));
                    let w = ui
                        .painter()
                        .layout_no_wrap(pair, theme::font(theme::SIZE_BODY), MUTED)
                        .size()
                        .x;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    ui.spacing_mut().item_spacing.x = 4.0;
                    widgets::text(
                        ui,
                        t("preview.or_pick"),
                        theme::font(theme::SIZE_BODY),
                        MUTED,
                    );
                    open = widgets::link(ui, t("view.open"), true).clicked();
                });
                if let Some(err) = &self.error {
                    ui.add_space(8.0);
                    widgets::text(&mut ui, err, theme::font(theme::SIZE_BODY), TEXT);
                }
            }
            (Ok(_), Some(doc)) => {
                let area = card;
                // Decoded as large as it is shown, in the screen's pixels.
                let ppp = ctx.pixels_per_point();
                let px = |v: f32, max: u32| ((v * ppp).ceil() as u32).clamp(16, max);
                let wanted = decode::fit_size(
                    &doc.media.info,
                    px(area.width(), preview::STILL_BOX.0),
                    px(area.height(), preview::STILL_BOX.1),
                );
                doc.resize_preview(&ctx, wanted, self.player.is_playing());
                let image = theme::snap(&ctx, fit_frame(area, doc.media.info.video.display_size()));
                match &doc.texture {
                    Some(texture) => {
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        // A picture decoded at the size it is shown is drawn
                        // pixel for pixel, on the screen's pixel grid: no
                        // second scaling to soften it.
                        let image = one_to_one(image, texture.resolution(), ppp).unwrap_or(image);
                        painter.add(
                            RectShape::filled(
                                image,
                                CornerRadius::same(theme::R_CARD),
                                Color32::WHITE,
                            )
                            .with_texture(texture.id(), uv),
                        );
                    }
                    None => {
                        // No picture yet: a dark stand-in of the frame's shape.
                        painter.rect_filled(
                            image,
                            CornerRadius::same(theme::R_CARD),
                            theme::PREVIEW_BG,
                        );
                        painter.text(
                            image.center(),
                            Align2::CENTER_CENTER,
                            t("preview.loading"),
                            theme::font(theme::SIZE_BODY),
                            MUTED,
                        );
                    }
                }
                let chip = |at: egui::Pos2, align: Align2, text: String| {
                    let g = painter.layout_no_wrap(text, theme::font(theme::SIZE_CAPTION), TEXT);
                    let size = g.size() + vec2(16.0, 8.0);
                    let r = align.anchor_size(at, size);
                    painter.rect_filled(r, CornerRadius::same(theme::R_INNER), theme::OVER_PICTURE);
                    painter.galley(r.min + vec2(8.0, 4.0), g, TEXT);
                };
                if let Some(t) = doc.override_time {
                    chip(
                        image.left_top() + vec2(10.0, 10.0),
                        Align2::LEFT_TOP,
                        tr!("preview.bracket_frame", time = timecode(t)),
                    );
                }
                if let Some(err) = &self.error {
                    chip(
                        image.left_bottom() + vec2(10.0, -10.0),
                        Align2::LEFT_BOTTOM,
                        err.clone(),
                    );
                }
            }
        }
        if hovering_files {
            painter.rect_filled(card, CornerRadius::same(theme::R_CARD), theme::OVER_PICTURE);
            painter.rect_stroke(
                card.shrink(0.5),
                CornerRadius::same(theme::R_CARD),
                egui::Stroke::new(1.0, theme::OUTLINE),
                egui::StrokeKind::Inside,
            );
            let text = if dragged_over(&ctx) == Some(false) {
                t("drop.unsupported")
            } else {
                t("drop.release")
            };
            painter.text(
                card.center(),
                Align2::CENTER_CENTER,
                text,
                theme::font(theme::SIZE_BODY),
                TEXT,
            );
        }
        if open {
            self.open_dialog(&ctx);
        }
        if download && let Err(e) = process::open_url("https://ffmpeg.org/download.html") {
            self.notice = Some((tr!("error.browser", error = e), false, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::uitest::Screen;
    use super::*;

    fn area() -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), vec2(1000.0, 600.0))
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn the_preview_card_is_the_frame_16_9_21_9_and_upright() {
        for (size, want) in [
            ((1920, 1080), (1000.0, 562.5)),
            ((2560, 1080), (1000.0, 421.875)),
            ((1080, 1920), (337.5, 600.0)),
            ((100, 1000), (60.0, 600.0)),
        ] {
            let card = fit_frame(area(), size);
            assert!(
                close(card.width(), want.0) && close(card.height(), want.1),
                "{size:?}: {card:?}"
            );
            // Its proportions are the frame's, in the middle, inside the area.
            assert!(
                close(card.width() / card.height(), size.0 as f32 / size.1 as f32),
                "{size:?}"
            );
            assert!(
                close(card.center().x, area().center().x)
                    && close(card.center().y, area().center().y)
            );
            assert!(
                area().expand(0.01).contains_rect(card),
                "{size:?}: {card:?}"
            );
        }
        // A window narrower than the frame: the width decides.
        let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 900.0));
        let card = fit_frame(narrow, (1920, 1080));
        assert!(close(card.width(), 320.0) && close(card.height(), 180.0));
        // A broken size or an empty area draws nothing wrong.
        assert!(fit_frame(area(), (0, 0)).width().is_finite());
        assert!(close(
            fit_frame(
                Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0)),
                (1920, 1080)
            )
            .width(),
            0.0
        ));
    }

    #[test]
    fn a_picture_of_the_shown_size_is_drawn_pixel_for_pixel() {
        let place = Rect::from_min_size(pos2(10.3, 20.7), vec2(640.4, 360.2));
        // 150 %: 960.6 × 540.3 pixels shown, 960 × 540 decoded (even).
        let r = one_to_one(place, [960, 540], 1.5).unwrap();
        assert!((r.width() * 1.5 - 960.0).abs() < 1e-3);
        assert!((r.height() * 1.5 - 540.0).abs() < 1e-3);
        assert!(((r.left() * 1.5) - (r.left() * 1.5).round()).abs() < 1e-3);
        assert!(((r.top() * 1.5) - (r.top() * 1.5).round()).abs() < 1e-3);
        assert!((r.center().x - place.center().x).abs() <= 1.0);
        // A smaller picture (a small file, or one made for playback): scaled.
        assert!(one_to_one(place, [640, 360], 1.5).is_none());
    }

    fn widths() -> TransportWidths {
        TransportWidths {
            time: 120.0,
            total: 90.0,
            chosen: 100.0,
            speed: SPEED_FULL_W,
            checks: 220.0,
        }
    }

    /// Nothing of the row runs into anything else.
    fn apart(plan: &TransportPlan, left: f32, right: f32, w: TransportWidths) {
        let buttons_end = plan.buttons_x + BUTTONS_W;
        assert!(plan.buttons_x >= left + w.time + 24.0 - 0.01, "{plan:?}");
        assert!(
            plan.speed_x - buttons_end >= SPEED_MIN_GAP - 0.01,
            "{plan:?}"
        );
        assert!(
            (right - w.chosen - SPEED_TO_CHOSEN - (plan.speed_x + plan.speed_w)).abs() < 0.01,
            "{plan:?}"
        );
        if let Some(x) = plan.checks_x {
            assert!(
                x - buttons_end >= SPEED_MIN_GAP - 0.01 && x + w.checks <= plan.speed_x - 0.01,
                "{plan:?}"
            );
        }
    }

    #[test]
    fn the_speed_control_sits_before_the_selection_and_folds_when_short() {
        let w = widths();
        // Wide: the buttons right in the middle, the full switch, the checkboxes.
        let wide = plan_transport(0.0, 1700.0, w);
        assert!(
            (wide.buttons_x + BUTTONS_W / 2.0 - 850.0).abs() < 0.01,
            "{wide:?}"
        );
        assert!(!wide.speed_folded && wide.checks_x.is_some() && wide.show_total);
        apart(&wide, 0.0, 1700.0, w);
        // Narrower: the checkboxes stay, the speed folds to its field.
        let mid = plan_transport(0.0, 1050.0, w);
        assert!(mid.speed_folded && mid.checks_x.is_some(), "{mid:?}");
        assert!((mid.speed_w - SPEED_FOLDED_W).abs() < 0.01);
        apart(&mid, 0.0, 1050.0, w);
        // The least width: the folded switch still fits, the checkboxes go.
        let least =
            w.time + 24.0 + BUTTONS_W + SPEED_MIN_GAP + SPEED_FOLDED_W + SPEED_TO_CHOSEN + w.chosen;
        let small = plan_transport(0.0, least, w);
        assert!(
            small.speed_folded && small.checks_x.is_none() && !small.show_total,
            "{small:?}"
        );
        apart(&small, 0.0, least, w);
        for right in [800.0, 1000.0, 1200.0, 1400.0, 1700.0] {
            apart(&plan_transport(0.0, right, w), 0.0, right, w);
        }
    }

    #[test]
    fn the_frames_go_before_anything_else_of_the_row() {
        let w = TransportWidths {
            chosen: 180.0,
            ..widths()
        };
        let mut before = true;
        for right in (700..1700).rev().step_by(5).map(|r| r as f32) {
            let (plan, frames) = plan_chosen(0.0, right, w, 100.0);
            let chosen = if frames { 180.0 } else { 100.0 };
            apart(&plan, 0.0, right, TransportWidths { chosen, ..w });
            assert!(before || !frames, "back at {right}");
            before = frames;
            if plan.checks_x.is_none() || !plan.show_total {
                assert!(!frames, "{right}: {plan:?}");
            }
        }
        assert!(!before);
    }

    /// The window with an open file and what of the timeline is drawn.
    fn timeline_screen(smooth: bool, animations: bool) -> Screen {
        let config = Config {
            smooth_timeline: smooth,
            mode: ExportMode::Precise,
            ..Config::default()
        };
        let mut s = Screen::new(vec2(1600.0, 900.0), config);
        s.app.config.animations = animations;
        s.open_video();
        s
    }

    /// The frame around the cut, and what of it is not cut off.
    fn cut_outline(s: &Screen) -> (Rect, Rect) {
        let accent: Vec<_> = s
            .outlines
            .iter()
            .filter(|(_, line, _)| line.color == theme::ACC_DEFAULT)
            .collect();
        let [(frame, line, shown)] = accent[..] else {
            panic!("one frame: {accent:?}");
        };
        assert_eq!(line.width, 2.0);
        (*frame, *shown)
    }

    /// The handles at rest, left and right, and their colour.
    fn sticks(s: &Screen) -> Vec<(f32, egui::Color32)> {
        let size = vec2(3.0, 18.0);
        s.fills
            .iter()
            .filter(|(r, _)| (r.size() - size).abs().max_elem() < 0.01)
            .map(|(r, color)| (r.center().x, *color))
            .collect()
    }

    /// Where the cut's length is written over the frame.
    fn length_plate(s: &Screen) -> Option<Rect> {
        let sel = s.app.doc.as_ref().unwrap().sel;
        let (frame, _) = cut_outline(s);
        let length = timecode(sel.1 - sel.0);
        let over = |r: &Rect| r.bottom() < frame.top() && r.bottom() > frame.top() - 30.0;
        let text = s.texts.iter().find(|(t, r, shown)| {
            *t == length && over(r) && (shown.width() - r.width()).abs() < 0.01
        })?;
        let plate = s.fills.iter().find(|(r, color)| {
            *color == theme::ACC_DEFAULT && r.contains_rect(text.1.shrink(1.0))
        })?;
        Some(plate.0)
    }

    fn sel(s: &Screen) -> (f64, f64) {
        s.app.doc.as_ref().unwrap().sel
    }

    #[test]
    fn one_frame_goes_round_the_picture_and_every_sound() {
        let mut s = timeline_screen(false, false);
        let (all, shown) = cut_outline(&s);
        assert_eq!(all, shown, "whole at the file's ends too");
        assert_eq!(sel(&s), (0.0, 60.0));
        let column = (all.left() - 140.0)..all.left();
        let named = |(text, r, _): &&(String, Rect, Rect)| {
            text == t("timeline.video") && column.contains(&r.left()) && r.top() > all.top()
        };
        let (_, name, _) = s.texts.iter().find(named).expect("the picture's row");
        assert!(name.bottom() < all.bottom());
        // As high as the picture and the two sounds with their gaps.
        assert!(all.height() >= 32.0 + 2.0 * (40.0 + theme::TRACK_GAP) + 4.0);
        assert_eq!(
            sticks(&s),
            [
                (all.left() + 6.0, theme::TEXT),
                (all.right() - 6.0, theme::TEXT)
            ]
        );
        // 40 pixels wide: the handles are outside, in the accent.
        let second = f64::from(all.width()) / 60.0;
        s.app.doc.as_mut().unwrap().sel = (30.0, 30.0 + 40.0 / second);
        s.draw();
        let (frame, _) = cut_outline(&s);
        assert!((frame.width() - 40.0).abs() < 0.01);
        let out = sticks(&s);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!((out[0].0 - (frame.left() - 6.0)).abs() < 0.01 && out[0].1 == theme::ACC_DEFAULT);
        assert!((out[1].0 - (frame.right() + 6.0)).abs() < 0.01 && out[1].1 == theme::ACC_DEFAULT);
        // At the file's very end they are whole too.
        s.app.doc.as_mut().unwrap().sel = (60.0 - 20.0 / second, 60.0);
        s.draw();
        assert_eq!(sticks(&s).len(), 2);
    }

    /// Another accent: nothing of the timeline or the panels stays in the
    /// old one, and what is on it is read.
    #[test]
    fn the_accent_is_everywhere_the_chosen_one() {
        let blue = theme::rgb(theme::ACCENTS[13].1);
        let mut s = timeline_screen(false, false);
        s.app.config.show_panels = true;
        s.app.doc.as_mut().unwrap().sel = (30.0, 31.0);
        s.draw();
        let count = |s: &Screen, of: egui::Color32| {
            let fills = s.fills.iter().filter(|(_, c)| *c == of).count();
            let lines = s.outlines.iter().filter(|(_, l, _)| l.color == of).count();
            (fills, lines)
        };
        // The strip and both handles outside the narrow cut; its frame.
        assert_eq!(count(&s, theme::ACC_DEFAULT), (3, 1));
        s.app.config.accent = theme::ACCENTS[13].1;
        s.draw();
        assert_eq!(count(&s, theme::ACC_DEFAULT), (0, 0));
        assert_eq!(count(&s, blue), (3, 1));
        // The plate with the length while an end is dragged.
        let (frame, _) = {
            let of = |(_, l, _): &&(Rect, egui::Stroke, Rect)| l.color == blue;
            let &(frame, _, shown) = s.outlines.iter().find(of).unwrap();
            (frame, shown)
        };
        s.point(pos2(frame.right() + 6.0, frame.center().y), true);
        let (plates, _) = count(&s, blue);
        assert_eq!(plates, 3, "the strip, a handle and the plate");
        assert_eq!(count(&s, theme::hover(blue)).0, 1, "the one dragged");
        assert_eq!(count(&s, theme::ACC_DEFAULT), (0, 0));
        s.leave(true);
    }

    #[test]
    fn the_handles_glide_out_once() {
        let mut s = timeline_screen(false, true);
        let (all, _) = cut_outline(&s);
        let second = f64::from(all.width()) / 60.0;
        s.app.doc.as_mut().unwrap().sel = (30.0, 30.0 + 53.0 / second);
        for _ in 0..30 {
            s.frame_after(1.0 / 60.0, Vec::new());
        }
        let offset = |s: &Screen| {
            let (frame, _) = cut_outline(s);
            sticks(s)[0].0 - frame.left()
        };
        assert!((offset(&s) - 6.0).abs() < 0.01);
        // Narrower than the border, then about it: out, and it stays there.
        let mut last = offset(&s);
        for k in 0..60 {
            let width = if k % 2 == 0 { 51.0 } else { 53.0 };
            s.app.doc.as_mut().unwrap().sel.1 = 30.0 + width / second;
            s.frame_after(1.0 / 60.0, Vec::new());
            let now = offset(&s);
            assert!(now <= last + 0.01, "back at {k}: {last} {now}");
            last = now;
        }
        assert!((last + 6.0).abs() < 0.01, "{last}");
    }

    /// How large the handles are drawn, left and right.
    fn stick_sizes(s: &Screen) -> [egui::Vec2; 2] {
        let (frame, _) = cut_outline(s);
        let size = |x: f32| {
            let is = |r: &Rect| {
                let off = r.center() - pos2(x, frame.center().y);
                // Not its dark edge, a point wider on each side.
                let own = (r.height() - r.width() * 6.0).abs() < 0.01;
                off.abs().max_elem() < 8.0 && r.width() < 5.0 && own
            };
            let mut found = s.fills.iter().filter(|(r, _)| is(r));
            let (r, _) = found.next().expect("a handle");
            assert!(found.next().is_none());
            r.size()
        };
        [size(frame.left()), size(frame.right())]
    }

    #[test]
    fn a_handle_grows_and_shrinks_smoothly() {
        const FRAME: f64 = 1.0 / 60.0;
        let (small, large) = (vec2(3.0, 18.0), vec2(4.0, 24.0));
        // Wide: the handles are inside the frame; 40 points: outside.
        for wide in [true, false] {
            for side in [0, 1] {
                let mut s = timeline_screen(false, true);
                let (all, _) = cut_outline(&s);
                let second = f64::from(all.width()) / 60.0;
                let width = if wide { 300.0 } else { 40.0 };
                s.app.doc.as_mut().unwrap().sel = (30.0, 30.0 + width / second);
                rest(&mut s);
                let (frame, _) = cut_outline(&s);
                let sign = if wide == (side == 0) { 1.0 } else { -1.0 };
                let end = [frame.left(), frame.right()][side];
                let on = pos2(end + sign * 6.0, frame.center().y);
                let off = pos2(on.x, all.bottom() + 60.0);
                let of = |s: &Screen| {
                    let sizes = stick_sizes(s);
                    assert_eq!(sizes[1 - side], small, "the other one stays");
                    sizes[side]
                };
                let to = |s: &mut Screen, at: egui::Pos2| {
                    s.frame_after(FRAME, vec![egui::Event::PointerMoved(at)]);
                };
                // All the way in about 120 ms, one way only, slower at its end.
                let runs = |s: &mut Screen, from: egui::Vec2, goal: egui::Vec2| {
                    let mut seen = vec![of(s).y];
                    while of(s) != goal {
                        assert!(s.next_frame < std::time::Duration::MAX, "goes on");
                        s.frame_after(FRAME, Vec::new());
                        seen.push(of(s).y);
                        assert!(seen.len() <= 10, "{seen:?}");
                    }
                    assert!(seen.len() >= 7, "{seen:?}");
                    assert!((seen[0] - from.y).abs() < 2.0, "{seen:?}");
                    let steps: Vec<f32> = seen.windows(2).map(|w| w[1] - w[0]).collect();
                    let way = (goal.y - from.y).signum();
                    assert!(steps.iter().all(|d| d * way >= 0.0), "{seen:?}");
                    let (first, last) = (steps[1].abs(), steps[steps.len() - 1].abs());
                    assert!(first > last, "ease-out: {seen:?}");
                };
                assert_eq!(of(&s), small);
                to(&mut s, on);
                runs(&mut s, small, large);
                rest(&mut s);
                to(&mut s, off);
                runs(&mut s, large, small);
                rest(&mut s);
                // Dragged: large, also where the mouse is not on it.
                to(&mut s, on);
                runs(&mut s, small, large);
                s.frame_after(FRAME, vec![Screen::button(on, true)]);
                for at in [off, on, off, on] {
                    for _ in 0..3 {
                        to(&mut s, at);
                        assert_eq!(of(&s), large);
                    }
                }
                // Let go of on it: it stays so. Let go of beside it: it shrinks.
                s.frame_after(FRAME, vec![Screen::button(on, false)]);
                for _ in 0..5 {
                    assert_eq!(of(&s), large);
                    s.frame_after(FRAME, Vec::new());
                }
                s.frame_after(FRAME, vec![Screen::button(on, true)]);
                to(&mut s, off);
                s.frame_after(FRAME, vec![Screen::button(off, false)]);
                runs(&mut s, large, small);
                rest(&mut s);
            }
        }
    }

    #[test]
    fn a_handle_changes_at_once_without_animations() {
        let mut s = timeline_screen(false, false);
        let (all, _) = cut_outline(&s);
        let on = pos2(all.left() + 6.0, all.center().y);
        let mut to = |at| {
            s.frame_after(1.0 / 60.0, vec![egui::Event::PointerMoved(at)]);
            // Hovered or not is known from the frame before.
            s.frame_after(1.0 / 60.0, Vec::new());
            stick_sizes(&s)[0]
        };
        assert_eq!(to(on), vec2(4.0, 24.0));
        assert_eq!(to(pos2(on.x, all.bottom() + 60.0)), vec2(3.0, 18.0));
    }

    /// Where a handle can be grabbed is the same before, while and after it grows.
    #[test]
    fn a_growing_handle_is_grabbed_where_it_was() {
        let mut s = timeline_screen(false, true);
        let (all, _) = cut_outline(&s);
        let resize = egui::CursorIcon::ResizeHorizontal;
        for (dx, grabs) in [(8.5, true), (9.5, false)] {
            let at = pos2(all.left() + dx, all.center().y);
            for k in 0..12 {
                // From the handle itself, at each stage of its growth.
                s.point(pos2(all.right() - 200.0, at.y), false);
                rest(&mut s);
                let on = pos2(all.left() + 6.0, at.y);
                for _ in 0..k {
                    s.frame_after(1.0 / 60.0, vec![egui::Event::PointerMoved(on)]);
                }
                s.frame_after(1.0 / 60.0, vec![egui::Event::PointerMoved(at)]);
                s.frame_after(1.0 / 60.0, Vec::new());
                assert_eq!(s.cursor == resize, grabs, "{dx} at {k}");
            }
        }
    }

    #[test]
    fn a_dragged_end_follows_the_mouse_and_tells_the_length() {
        let mut s = timeline_screen(true, true);
        let (all, _) = cut_outline(&s);
        let y = all.center().y;
        let second = f64::from(all.width()) / 60.0;
        let grip = pos2(all.right() - 6.0, y);
        // Pressed on the stick, not moved: nothing changes but the length shows.
        assert_eq!(length_plate(&s), None);
        s.point(grip, true);
        assert_eq!(sel(&s), (0.0, 60.0));
        let plate = length_plate(&s).expect("the length");
        assert!(plate.right() <= all.right() && plate.left() >= all.left());
        // Moved: at once, by as much as the mouse.
        s.frame_after(
            1.0 / 60.0,
            vec![egui::Event::PointerMoved(grip - vec2(300.0, 0.0))],
        );
        assert!(
            (sel(&s).1 - (60.0 - 300.0 / second)).abs() < 1e-3,
            "{:?}",
            sel(&s)
        );
        let (frame, _) = cut_outline(&s);
        let plate = length_plate(&s).expect("the length");
        assert!((plate.center().x - frame.right()).abs() < 1.0);
        // Back past the edge: exactly the file's end.
        s.frame_after(
            1.0 / 60.0,
            vec![egui::Event::PointerMoved(grip + vec2(10.0, 0.0))],
        );
        assert_eq!(sel(&s).1, 60.0);
        assert!(length_plate(&s).unwrap().right() <= all.right());
        s.pass(vec![Screen::button(grip, false)]);
        s.draw();
        assert_eq!(length_plate(&s), None);
        // Elsewhere a press moves the playhead, the cut stays.
        s.click(pos2(all.left() + 200.0, y));
        assert_eq!(sel(&s), (0.0, 60.0));
        let cursor = s.app.doc.as_ref().unwrap().cursor;
        assert!((cursor - 200.0 / second).abs() < 0.02, "{cursor}");
    }

    #[test]
    fn the_whole_cut_is_dragged_by_its_strip() {
        let mut s = timeline_screen(false, false);
        let (all, _) = cut_outline(&s);
        let second = f64::from(all.width()) / 60.0;
        s.app.doc.as_mut().unwrap().sel = (20.0, 30.0);
        s.draw();
        let strip = |s: &Screen| {
            let low = |r: &Rect| (r.height() - 8.0).abs() < 0.01 && r.bottom() < all.top();
            let lit = [theme::ACC_DEFAULT, theme::hover(theme::ACC_DEFAULT)];
            let mut found = s.fills.iter().filter(|(r, c)| lit.contains(c) && low(r));
            let (r, _) = found.next().expect("the strip");
            assert!(found.next().is_none());
            *r
        };
        let at = strip(&s);
        assert!((f64::from(at.width()) - 10.0 * second).abs() < 0.1);
        // A hand over it, also a little above and below; none beside it.
        for y in [at.top() - 3.0, at.center().y, at.bottom() + 7.0] {
            s.point(pos2(at.center().x, y), false);
            assert_eq!(s.cursor, egui::CursorIcon::Grab, "{y}");
        }
        s.point(pos2(at.right() + 30.0, at.center().y), false);
        assert_eq!(s.cursor, egui::CursorIcon::Default);
        // Pressed: nothing moves, neither the cut nor the playhead.
        let cursor = s.app.doc.as_ref().unwrap().cursor;
        let grip = pos2(at.left() + 5.0, at.bottom() + 5.0);
        s.point(grip, true);
        assert_eq!(sel(&s), (20.0, 30.0));
        assert_eq!(s.cursor, egui::CursorIcon::Grabbing);
        // Moved: at once, as long as it was, its length over its right end.
        let to = |s: &mut Screen, dx: f32| {
            let at = grip + vec2(dx, 40.0);
            s.frame_after(1.0 / 60.0, vec![egui::Event::PointerMoved(at)]);
            let (from, to) = sel(s);
            assert!((to - from - 10.0).abs() < 1e-9, "{from} {to}");
            let (frame, _) = cut_outline(s);
            let plate = length_plate(s).expect("the length");
            assert!(plate.right() <= all.right() + 0.01);
            assert!(plate.contains(pos2(frame.right() - 1.0, plate.center().y)));
            from
        };
        assert!((to(&mut s, 100.0) - (20.0 + 100.0 / second)).abs() < 1e-3);
        // It stops at the file's ends and comes back with the mouse.
        assert_eq!(to(&mut s, -(25.0 * second) as f32), 0.0);
        assert_eq!(to(&mut s, (30.5 * second) as f32), 50.0);
        assert_eq!(sel(&s).1, 60.0);
        assert!((to(&mut s, 50.0) - (20.0 + 50.0 / second)).abs() < 1e-3);
        s.pass(vec![Screen::button(grip + vec2(50.0, 40.0), false)]);
        s.draw();
        assert_eq!(length_plate(&s), None);
        assert_eq!(s.app.doc.as_ref().unwrap().cursor, cursor);
        // The rest of the strip does nothing; the ruler still scrubs.
        let kept = sel(&s);
        s.click(pos2(all.right() - 20.0, at.center().y));
        assert_eq!(
            (sel(&s), s.app.doc.as_ref().unwrap().cursor),
            (kept, cursor)
        );
        s.click(pos2(all.right() - 20.0, at.bottom() + 20.0));
        assert_eq!(sel(&s), kept);
        assert!(s.app.doc.as_ref().unwrap().cursor > 50.0);
        // A cut of a tenth of a second can still be taken.
        s.app.doc.as_mut().unwrap().sel = (40.0, 40.1);
        s.draw();
        s.point(strip(&s).center() + vec2(4.0, 6.0), false);
        assert_eq!(s.cursor, egui::CursorIcon::Grab);
    }

    /// Without ffprobe the keyframes are asked for once, not in every frame:
    /// the window comes to rest.
    #[test]
    fn keyframes_that_cannot_be_read_do_not_keep_the_window_busy() {
        let config = Config {
            mode: ExportMode::Fast,
            show_keyframes: true,
            ..Config::default()
        };
        let mut s = Screen::new(vec2(1600.0, 900.0), config);
        s.open_video();
        rest(&mut s);
    }

    fn wheel(lines: f32, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, lines),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers,
        }
    }

    fn views(s: &Screen) -> [[f64; 2]; 2] {
        s.app.doc.as_ref().unwrap().timeline.views()
    }

    /// Goes on until nothing is drawn any more. Threads of the open file ask
    /// for a frame once each, whenever they end.
    fn rest(s: &mut Screen) {
        let media = &s.app.doc.as_ref().unwrap().media;
        media.first_frame_shown();
        media.thumbs.stop();
        let mut quiet = 0;
        for _ in 0..200 {
            s.pass(Vec::new());
            let rests = s.next_frame == std::time::Duration::MAX;
            quiet = if rests { quiet + 1 } else { 0 };
            if quiet == 12 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let why = s.context().repaint_causes();
        panic!("{:?} {why:?}", s.next_frame);
    }

    #[test]
    fn the_wheel_glides_only_when_asked_and_ends_in_the_same_place() {
        let frame = 1.0 / 60.0;
        let turns = [
            (3.0, egui::Modifiers::NONE),
            (2.0, egui::Modifiers::COMMAND),
            (-2.0, egui::Modifiers::SHIFT),
            (-1.0, egui::Modifiers::NONE),
        ];
        // The setting and the animations, each on and off.
        let mut ends: Vec<Vec<[f64; 2]>> = Vec::new();
        for (smooth, animations) in [(false, true), (true, false), (true, true)] {
            let glides = smooth && animations;
            let mut s = timeline_screen(smooth, animations);
            let (all, _) = cut_outline(&s);
            let at = pos2(all.left() + 0.3 * all.width(), all.center().y);
            s.point(at, false);
            rest(&mut s);
            let frac = f64::from((at.x - all.left()) / all.width());
            let under = |[start, span]: [f64; 2]| start + frac * span;
            let mut seen = Vec::new();
            for (lines, modifiers) in turns {
                let before = views(&s)[0];
                let mut events = vec![wheel(lines, modifiers)];
                if modifiers.shift {
                    events.insert(0, egui::Event::ModifiersChanged(modifiers));
                }
                s.frame_after(frame, events);
                if glides {
                    let mut frames = 1;
                    while views(&s)[0] != views(&s)[1] {
                        assert_ne!(views(&s)[0], before, "under way with the first frame");
                        if !modifiers.shift {
                            let moved = (under(views(&s)[0]) - under(before)).abs();
                            assert!(moved < 1e-9, "{lines}: {moved}");
                            let wait = s.next_frame.as_secs_f64();
                            let why = s.context().repaint_causes();
                            assert!(
                                (wait - frame).abs() < 1e-6,
                                "{wait} {lines} {frames} {why:?}"
                            );
                        }
                        s.frame_after(frame, Vec::new());
                        frames += 1;
                    }
                    assert!((6..=9).contains(&frames), "{frames}");
                } else {
                    let [now, goal] = views(&s);
                    assert_eq!(now, goal);
                }
                if modifiers.shift {
                    s.pass(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
                }
                for _ in 0..40 {
                    s.frame_after(frame, Vec::new());
                }
                seen.push(views(&s)[0]);
            }
            rest(&mut s);
            ends.push(seen);
        }
        for seen in &ends[1..] {
            for (a, b) in ends[0].iter().zip(seen) {
                let off = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
                assert!(off < 1e-3, "{ends:?}");
            }
        }
        // They were turns indeed.
        assert!(ends[0][0][1] < 59.0 && ends[0][1][1] < ends[0][0][1]);
        assert!(ends[0][2][0] > ends[0][1][0]);
    }

    #[test]
    fn what_is_dragged_stays_under_the_mouse_while_the_view_glides() {
        let mut s = timeline_screen(true, true);
        let (all, _) = cut_outline(&s);
        let y = all.center().y;
        let grip = pos2(all.right() - 6.0, y);
        s.point(grip, true);
        let to = pos2(all.center().x, y);
        s.pass(vec![egui::Event::PointerMoved(to)]);
        s.frame_after(1.0 / 60.0, vec![wheel(3.0, egui::Modifiers::NONE)]);
        let mut glided = 0;
        while views(&s)[0] != views(&s)[1] {
            let (frame, _) = cut_outline(&s);
            assert!(
                (frame.right() - (to.x + 6.0)).abs() < 0.05,
                "{frame:?} {to:?}"
            );
            s.frame_after(1.0 / 60.0, Vec::new());
            glided += 1;
        }
        assert!(glided > 3);
        s.pass(vec![Screen::button(to, false)]);
        // Following the playhead glides too, and gets there.
        s.app.doc.as_mut().unwrap().timeline.follow(59.0);
        let [now, goal] = views(&s);
        assert_ne!(now, goal);
        for _ in 0..10 {
            s.frame_after(1.0 / 60.0, Vec::new());
        }
        let [now, goal] = views(&s);
        assert_eq!(now, goal);
        assert!(now[0] <= 59.0 && now[0] + now[1] >= 59.0);
    }
}
