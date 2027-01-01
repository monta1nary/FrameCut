//! Controls drawn in the program's own style: checkbox, radio button, the
//! segmented switch, splitters, volume slider, buttons and text links.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Response,
    RichText, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use eframe::egui::epaint::text::FontsView;

pub use crate::icons::Icon;
use framecut_core::i18n::t;

use crate::anim;
use crate::icons;
use crate::theme::{self, DIM, MUTED, TEXT};

/// The colour to paint with. A disabled `Ui` already paints at egui's
/// `disabled_alpha` (0.45), so nothing more is taken off: fading again would
/// leave disabled text at 0.2 and hard to read.
fn faded(_ui: &Ui, c: Color32) -> Color32 {
    c
}

/// The colours of the main controls in `ui`: a disabled one is grey in every
/// accent, as the main button is. Faded, a dark accent would be too dark for
/// what is written on it.
fn look(ui: &Ui) -> theme::Main {
    if ui.is_enabled() {
        theme::main(ui.ctx())
    } else {
        theme::Main::WHITE
    }
}

/// The painter of the marks on them. A disabled `Ui` fades what is under a
/// mark; the mark keeps its colour then, to be seen on it (with the accent on
/// the timeline alone all is as it was without one).
fn on_main(ui: &Ui) -> egui::Painter {
    let mut p = ui.painter().clone();
    if !ui.is_enabled() && theme::main(ui.ctx()).accented() {
        p.set_opacity((p.opacity() / ui.visuals().disabled_alpha).min(1.0));
    }
    p
}

fn galley(ui: &Ui, text: &str, font: FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(text.to_string(), font, color)
}

/// Text that is not selectable, in a given font and color.
pub fn text(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).selectable(false))
}

/// Like [`text`], cut with "…" when there is no room.
pub fn text_truncated(
    ui: &mut Ui,
    text: impl Into<String>,
    font: FontId,
    color: Color32,
) -> Response {
    ui.add(
        egui::Label::new(RichText::new(text).font(font).color(color))
            .selectable(false)
            .truncate(),
    )
}

/// Text with tabular figures (see [`theme::tabular`]): numbers that change
/// keep their width.
pub fn tabular_text(ui: &mut Ui, text: impl AsRef<str>, font: FontId, color: Color32) -> Response {
    let job = theme::tabular(ui.ctx(), text.as_ref(), font, color);
    ui.add(egui::Label::new(job).selectable(false))
}

/// [`tabular_text`] cut with "…" when there is no room.
pub fn tabular_truncated(
    ui: &mut Ui,
    text: impl AsRef<str>,
    font: FontId,
    color: Color32,
) -> Response {
    let job = theme::tabular(ui.ctx(), text.as_ref(), font, color);
    ui.add(egui::Label::new(job).selectable(false).truncate())
}

/// How wide [`tabular_text`] is.
pub fn tabular_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    let job = theme::tabular(ui.ctx(), text, font, TEXT);
    ui.painter().layout_job(job).size().x
}

/// [`tabular_text`] in a cell at least as wide as `widest` would be: what
/// comes after it stays where it is while the number changes.
pub fn tabular_cell(ui: &mut Ui, text: &str, widest: &str, font: FontId, color: Color32) {
    let least = tabular_width(ui, widest, font.clone());
    let from = ui.cursor().left();
    let end = tabular_text(ui, text, font, color).rect.right();
    let gap = from + least - end;
    if gap > 0.0 {
        ui.add_space(gap);
    }
}

fn note_job(ui: &Ui, text: &str, width: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = theme::tabular(ui.ctx(), text, theme::font(theme::SIZE_CAPTION), color);
    job.wrap.max_width = width;
    job
}

/// How many lines a [`note`] takes in `width`.
pub fn note_rows(ui: &Ui, text: &str, width: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    let job = note_job(ui, text, width, TEXT);
    ui.painter().layout_job(job).rows.len()
}

/// An explanation in 12 px with room for `rows` lines, whether it has that
/// many, fewer or none now: nothing under it moves when it comes, goes or
/// changes. What does not fit is said on hover.
pub fn note(ui: &mut Ui, text: &str, rows: usize, width: f32, color: Color32) {
    if rows == 0 {
        return;
    }
    let row_h = ui
        .ctx()
        .fonts_mut(|f| f.row_height(&theme::font(theme::SIZE_CAPTION)));
    // Whole lines, so that two notes are as high as one of their lines.
    let height = row_h.ceil() * rows as f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if text.is_empty() {
        return;
    }
    let mut job = note_job(ui, text, width, color);
    job.wrap.max_rows = rows;
    let g = ui.painter().layout_job(job);
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let elided = g.elided;
    ui.painter().galley(rect.min, g, color);
    if elided {
        resp.on_hover_text(text);
    }
}

/// 14×14, 1.3 px outline, radius 3; checked: filled ([`theme::main`]) with a
/// dark tick.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str, color: Color32) -> Response {
    let g = galley(ui, label, theme::font(theme::SIZE_BODY), color);
    let text_w = if label.is_empty() {
        0.0
    } else {
        8.0 + g.size().x
    };
    let (rect, mut resp) = ui.allocate_exact_size(vec2(14.0 + text_w, 22.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *checked, label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let b = theme::snap(
            ui.ctx(),
            Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), vec2(14.0, 14.0)),
        );
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        if *checked {
            let look = look(ui);
            p.rect_filled(
                b,
                CornerRadius::same(theme::R_CHECK),
                faded(ui, anim::mix(look.fill, look.hover, h)),
            );
            let p = on_main(ui);
            icons::paint(&p, Icon::Check, b.center(), 12.0, theme::ON_ACC);
        } else {
            let edge = anim::mix(DIM, MUTED, h);
            p.rect_stroke(
                b,
                CornerRadius::same(theme::R_CHECK),
                Stroke::new(1.3, faded(ui, edge)),
                StrokeKind::Inside,
            );
        }
        if !label.is_empty() {
            let c = if color != TEXT {
                anim::mix(color, theme::hover(color), h)
            } else {
                color
            };
            p.galley_with_override_text_color(
                pos2(b.right() + 8.0, rect.center().y - g.size().y / 2.0),
                g,
                faded(ui, c),
            );
        }
        focus_ring(ui, &resp, rect.expand2(vec2(3.0, 0.0)), theme::R_INNER);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A 13 px circle; a dot inside when chosen.
pub fn radio(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let g = galley(ui, label, theme::font(theme::SIZE_BODY), TEXT);
    let (rect, resp) = ui.allocate_exact_size(vec2(13.0 + 8.0 + g.size().x, 22.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let c = pos2(rect.left() + 6.5, rect.center().y);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let on = look(ui).fill;
        let edge = if selected {
            on
        } else {
            anim::mix(DIM, MUTED, h)
        };
        p.circle_stroke(c, 6.0, Stroke::new(1.3, faded(ui, edge)));
        if selected {
            p.circle_filled(c, 3.2, faded(ui, on));
        }
        let color = if selected {
            TEXT
        } else {
            anim::mix(theme::hover(MUTED), TEXT, h)
        };
        p.galley_with_override_text_color(
            pos2(rect.left() + 21.0, rect.center().y - g.size().y / 2.0),
            g,
            faded(ui, color),
        );
        focus_ring(ui, &resp, rect.expand2(vec2(3.0, 0.0)), theme::R_INNER);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A radio button that sets `value` to `alt`.
pub fn radio_value<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    alt: T,
    label: &str,
) -> Response {
    let mut resp = radio(ui, *value == alt, label);
    if resp.clicked() && *value != alt {
        *value = alt;
        resp.mark_changed();
    }
    resp
}

/// One cell of [`segmented_tabs`].
#[derive(Clone, Copy)]
pub struct Tab<'a> {
    pub label: &'a str,
    /// Small, under the label: "Discord" under "20".
    pub caption: &'a str,
    pub hint: &'a str,
}

impl<'a> Tab<'a> {
    pub const fn new(label: &'a str, hint: &'a str) -> Self {
        Self {
            label,
            caption: "",
            hint,
        }
    }
}

/// Height of [`segmented_tabs`].
pub const TABS_H: f32 = theme::CONTROL_H;
/// The small caption under a cell's label.
const CAPTION: f32 = theme::MIN_TEXT;
const TABS_PAD: f32 = 4.0;
const TABS_GAP: f32 = 4.0;
/// Room on each side of the widest label, when the widget takes its own width.
const TAB_SIDE: f32 = 16.0;
/// Which cell of a segmented switch had the keyboard last.
const TABS_FOCUS: &str = "segmented-tabs-focus";

/// Width [`segmented_tabs`] takes when not told: equal cells, each as wide as
/// the widest label in bold (or its caption) with 16 on each side.
pub fn tabs_width(ui: &Ui, tabs: &[Tab]) -> f32 {
    ui.ctx().fonts_mut(|fonts| tabs_width_in(fonts, tabs))
}

/// [`tabs_width`], measured in `fonts`: the least width of the switch.
pub fn tabs_width_in(fonts: &mut FontsView<'_>, tabs: &[Tab]) -> f32 {
    let mut width =
        |text: &str, font: FontId| fonts.layout_no_wrap(text.to_string(), font, TEXT).size().x;
    let labels: Vec<f32> = tabs
        .iter()
        .map(|t| {
            width(t.label, theme::semibold(theme::SIZE_BODY))
                .max(width(t.caption, theme::font(CAPTION)))
        })
        .collect();
    tabs_width_for(&labels)
}

/// The width of a switch whose labels are `label_widths` wide: every cell as
/// wide as the widest label with 16 on each side.
pub fn tabs_width_for(label_widths: &[f32]) -> f32 {
    let n = label_widths.len().max(1) as f32;
    let widest = label_widths.iter().copied().fold(0.0, f32::max);
    n * (widest + 2.0 * TAB_SIDE).ceil() + (n - 1.0) * TABS_GAP + 2.0 * TABS_PAD
}

/// The width of each of `n` equal cells in a switch `width` wide.
pub fn tab_cell_width(width: f32, n: usize) -> f32 {
    let n = n.max(1);
    ((width - 2.0 * TABS_PAD - (n - 1) as f32 * TABS_GAP) / n as f32).max(0.0)
}

/// Room a label has in a cell `cell_w` wide; a longer one ends in "…".
pub fn tab_label_room(cell_w: f32) -> f32 {
    (cell_w - 2.0 * TAB_LABEL_SIDE).max(0.0)
}

/// Least room on each side of a label that had to be shortened.
const TAB_LABEL_SIDE: f32 = 8.0;

/// The segmented switch: a dark well with equal cells, the chosen one a plate
/// in the accent, or lighter with a thin edge where that stays off it (see
/// [`theme::main`]) and while the switch is disabled.
/// `width`: `None` for [`tabs_width`].
/// A click chooses a cell and takes the keyboard: then ← and → move along
/// (a thin light edge shows it), Esc or a click elsewhere lets go.
/// The response is marked changed when the choice changed.
pub fn segmented_tabs(
    ui: &mut Ui,
    selected: &mut usize,
    tabs: &[Tab],
    width: Option<f32>,
) -> Response {
    segmented(ui, selected, tabs, width, TABS_H)
}

/// [`segmented_tabs`] `height` high. Cells stay equal however narrow the
/// switch is: a label that does not fit its cell ends in "…".
pub fn segmented(
    ui: &mut Ui,
    selected: &mut usize,
    tabs: &[Tab],
    width: Option<f32>,
    height: f32,
) -> Response {
    let width = width.unwrap_or_else(|| tabs_width(ui, tabs));
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let rect = theme::snap(ui.ctx(), rect);
    let enabled = ui.is_enabled();
    let n = tabs.len().max(1);
    let cell_w = tab_cell_width(rect.width(), n);
    let cell = |k: usize| {
        Rect::from_min_size(
            pos2(
                rect.left() + TABS_PAD + k as f32 * (cell_w + TABS_GAP),
                rect.top() + TABS_PAD,
            ),
            vec2(cell_w, rect.height() - 2.0 * TABS_PAD),
        )
    };
    let ids: Vec<egui::Id> = (0..tabs.len()).map(|k| resp.id.with(k)).collect();
    let before = *selected;
    let mut focused = None;
    let mut hovered = vec![false; tabs.len()];
    for (k, tab) in tabs.iter().enumerate() {
        let r = ui.interact(cell(k), ids[k], Sense::click());
        let r = if tab.hint.is_empty() {
            r
        } else {
            r.on_hover_text(tab.hint)
        };
        let on = *selected == k;
        r.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, on, tab.label));
        if r.clicked() {
            *selected = k;
            r.request_focus();
        }
        if r.has_focus() {
            focused = Some(k);
        }
        if r.hovered() && enabled {
            hovered[k] = true;
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    if let Some(k) = focused {
        let id = ids[k];
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
        let (left, right) = ui.input_mut(|i| {
            (
                i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
            )
        });
        let next = (*selected + right)
            .saturating_sub(left)
            .min(tabs.len().saturating_sub(1));
        if next != *selected {
            *selected = next;
            ui.memory_mut(|m| m.request_focus(ids[next]));
        }
        // Read before writing: the context is locked inside `data_mut`.
        let now = ui.memory(|m| m.focused()).unwrap_or(id);
        ui.data_mut(|d| d.insert_temp(egui::Id::unique(TABS_FOCUS), now));
    }
    if *selected != before {
        resp.mark_changed();
    }
    // The plate: at the chosen cell, or on its way there.
    let at = anim::value(
        ui.ctx(),
        resp.id.with("plate"),
        *selected as f32,
        theme::ANIM_TAB_MS,
        anim::Kind::Ui,
    );
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let look = look(ui);
        let edge = if focused.is_some() {
            theme::FOCUS
        } else {
            theme::LINE
        };
        p.rect_filled(
            rect,
            CornerRadius::same(theme::R_CARD),
            faded(ui, theme::TRACK),
        );
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::R_CARD),
            Stroke::new(1.0, faded(ui, edge)),
            StrokeKind::Inside,
        );
        let lit: Vec<f32> = (0..tabs.len())
            .map(|k| anim::hover(ui.ctx(), ids[k], hovered[k] && *selected != k))
            .collect();
        for (k, h) in lit.iter().enumerate() {
            if *h > 0.0 {
                let c = theme::snap(ui.ctx(), cell(k));
                p.rect_filled(
                    c,
                    CornerRadius::same(theme::R),
                    theme::TAB_HOVER.gamma_multiply(*h),
                );
            }
        }
        let first = cell(0);
        let plate = theme::snap(
            ui.ctx(),
            first.translate(vec2(at * (cell_w + TABS_GAP), 0.0)),
        );
        p.rect_filled(plate, CornerRadius::same(theme::R), faded(ui, look.cell));
        p.rect_stroke(
            plate,
            CornerRadius::same(theme::R),
            Stroke::new(1.0, faded(ui, look.cell_edge)),
            StrokeKind::Inside,
        );
        for (k, tab) in tabs.iter().enumerate() {
            let c = theme::snap(ui.ctx(), cell(k));
            let on = *selected == k;
            // As light as the plate is over it, or as the hover makes it.
            let under = (1.0 - (at - k as f32).abs()).clamp(0.0, 1.0);
            let beside = anim::mix(MUTED, TEXT, lit[k]);
            // The plate passes under the words: each part of them in the
            // colour that is read on what is under it.
            let parts = if !look.accented() {
                vec![(p.clone(), anim::mix(beside, TEXT, under), MUTED)]
            } else if under > 0.999 {
                vec![(p.clone(), look.cell_text, look.cell_caption)]
            } else if under <= 0.0 {
                vec![(p.clone(), beside, MUTED)]
            } else {
                let whole = p.clip_rect();
                let (from, to) = (plate.left(), plate.right());
                let of = |clip: Rect, label, caption| {
                    (p.with_clip_rect(clip.intersect(whole)), label, caption)
                };
                vec![
                    of(whole.with_max_x(from), beside, MUTED),
                    of(
                        whole.with_min_x(from).with_max_x(to),
                        look.cell_text,
                        look.cell_caption,
                    ),
                    of(whole.with_min_x(to), beside, MUTED),
                ]
            };
            let font = if on {
                theme::semibold(theme::SIZE_BODY)
            } else {
                theme::font(theme::SIZE_BODY)
            };
            // Measured in bold either way, so a label is cut the same chosen or not.
            let label = fit_end(
                ui,
                tab.label,
                &theme::semibold(theme::SIZE_BODY),
                tab_label_room(cell_w),
            );
            for (p, color, caption) in parts {
                if tab.caption.is_empty() {
                    p.text(
                        c.center(),
                        Align2::CENTER_CENTER,
                        &label,
                        font.clone(),
                        faded(ui, color),
                    );
                    continue;
                }
                p.text(
                    c.center() - vec2(0.0, 6.0),
                    Align2::CENTER_CENTER,
                    tab.label,
                    font.clone(),
                    faded(ui, color),
                );
                p.text(
                    c.center() + vec2(0.0, 7.5),
                    Align2::CENTER_CENTER,
                    tab.caption,
                    theme::font(CAPTION),
                    faded(ui, caption),
                );
            }
        }
    }
    resp
}

/// A segmented switch has the keyboard: shortcuts other than ← and → still work.
pub fn tabs_have_focus(ctx: &egui::Context) -> bool {
    let focused = ctx.memory(|m| m.focused());
    focused.is_some()
        && ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::unique(TABS_FOCUS))) == focused
}

/// Where a [`splitter`] stands.
#[derive(Clone, Copy, PartialEq)]
pub enum Split {
    /// A vertical line at `x`, dragged left and right.
    Vertical { x: f32, y: egui::Rangef },
    /// A horizontal line at `y`, dragged up and down.
    Horizontal { y: f32, x: egui::Rangef },
}

/// What happened to a [`splitter`] this frame.
#[derive(Default)]
pub struct Splitter {
    /// The mouse's position along the drag while dragging.
    pub dragging: Option<f32>,
    /// Let go this frame.
    pub released: bool,
    /// Double click: back to the default.
    pub reset: bool,
}

/// Width of the grip of a [`splitter`], wider than its line.
const GRIP: f32 = 6.0;

/// A 1 px line between two areas, lit on hover and more while dragged, with a
/// 6 px grip. Add it after what it separates, so it is on top. Without
/// `line` (a gap already parts them) it is seen only under the mouse.
pub fn splitter(ui: &mut Ui, id: egui::Id, at: Split, line_shown: bool) -> Splitter {
    let (rect, line, cursor) = match at {
        Split::Vertical { x, y } => (
            Rect::from_x_y_ranges((x - GRIP / 2.0)..=(x + GRIP / 2.0), y),
            Rect::from_x_y_ranges((x - 0.5)..=(x + 0.5), y),
            CursorIcon::ResizeHorizontal,
        ),
        Split::Horizontal { y, x } => (
            Rect::from_x_y_ranges(x, (y - GRIP / 2.0)..=(y + GRIP / 2.0)),
            Rect::from_x_y_ranges(x, (y - 0.5)..=(y + 0.5)),
            CursorIcon::ResizeVertical,
        ),
    };
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let dragged = resp.dragged() || resp.is_pointer_button_down_on();
    let color = if dragged {
        theme::FOCUS
    } else if resp.hovered() {
        theme::EDGE_HOVER
    } else if line_shown {
        theme::LINE
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(theme::snap(ui.ctx(), line), CornerRadius::ZERO, color);
    if resp.hovered() || dragged {
        ui.ctx().set_cursor_icon(cursor);
    }
    let along = |p: Pos2| match at {
        Split::Vertical { .. } => p.x,
        Split::Horizontal { .. } => p.y,
    };
    Splitter {
        dragging: if resp.dragged() {
            resp.interact_pointer_pos().map(along)
        } else {
            None
        },
        released: resp.drag_stopped(),
        reset: resp.double_clicked(),
    }
}

/// Room of the value field right of the volume slider.
pub const VOLUME_FIELD_W: f32 = 84.0;

/// A track's volume: a 3 px line filled up to a round knob, in decibels
/// (−∞ to +12 dB, 0 dB about five sixths along) or in percent (0–200 %), and
/// a field on its right that shows the value and takes a typed one (see
/// [`framecut_core::gain::parse`]). Double click on the line or the field:
/// 0 dB (100 %). Under the line a thin meter shows the track's loudest peak at
/// this volume on a decibel scale (−60 to 0 dBFS), red where it would clip.
/// Without `field` (a narrow place) the value is only written on the right.
#[allow(clippy::too_many_arguments)]
pub fn volume(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    gain: &mut f32,
    width: f32,
    dimmed: bool,
    unit: framecut_core::gain::Unit,
    peak: Option<f32>,
    field: bool,
) -> Response {
    use framecut_core::gain;
    const VALUE_W: f32 = 50.0;
    let right = if field { VOLUME_FIELD_W + 8.0 } else { VALUE_W };
    let slider_w = (width - right).max(40.0);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(slider_w, 22.0), Sense::click_and_drag());
    let line = Rect::from_min_max(
        pos2(rect.left() + 6.0, rect.center().y - 1.5),
        pos2(rect.right() - 6.0, rect.center().y + 1.5),
    );
    if resp.double_clicked() {
        *gain = 1.0;
        resp.mark_changed();
    } else if (resp.dragged() || resp.clicked())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let v = gain::from_slider((p.x - line.left()) / line.width(), unit);
        if v != *gain {
            *gain = v;
            resp.mark_changed();
        }
    }
    let fraction = gain::slider_fraction(*gain, unit);
    let enabled = ui.is_enabled();
    let label = gain::label(*gain, unit);
    resp.widget_info(|| WidgetInfo::slider(enabled, f64::from(fraction), &label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let x = line.left() + fraction * line.width();
        let look = look(ui);
        let (fill, knob) = if dimmed {
            (DIM, DIM)
        } else {
            (look.slider, look.fill)
        };
        p.rect_filled(line, CornerRadius::same(1), faded(ui, theme::OUTLINE));
        p.rect_filled(
            Rect::from_min_max(line.min, pos2(x, line.max.y)),
            CornerRadius::same(1),
            faded(ui, fill),
        );
        // 0 dB (100 %): a short mark across the line.
        let zero = line.left() + gain::slider_fraction(1.0, unit) * line.width();
        theme::vline(
            p,
            zero,
            (line.top() - 3.0)..=(line.bottom() + 3.0),
            faded(ui, MUTED),
        );
        // The loudest peak at this volume, −60…0 dBFS.
        if let Some(peak) = peak.filter(|_| !dimmed) {
            let level = gain::meter_fraction(peak * *gain);
            let meter = Rect::from_min_max(
                pos2(line.left(), line.bottom() + 4.0),
                pos2(line.left() + level * line.width(), line.bottom() + 6.0),
            );
            let color = if gain::may_clip(*gain, Some(peak)) {
                theme::CLIP
            } else {
                MUTED.gamma_multiply(0.6)
            };
            if meter.width() > 0.0 {
                p.rect_filled(meter, CornerRadius::same(1), faded(ui, color));
            }
        }
        let hovered = (resp.hovered() || resp.dragged()) && enabled;
        p.circle_filled(
            pos2(x, line.center().y),
            if hovered { 6.5 } else { 6.0 },
            faded(ui, knob),
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    let resp = resp.on_hover_text(&label);
    if !field {
        let (r, _) = ui.allocate_exact_size(vec2(VALUE_W, 22.0), Sense::hover());
        ui.painter().text(
            pos2(r.right(), r.center().y),
            Align2::RIGHT_CENTER,
            &label,
            theme::font(theme::SIZE_CAPTION),
            faded(ui, MUTED),
        );
        return resp;
    }
    // The value, typed in either unit.
    let mut typed = *gain;
    value_field(
        ui,
        ("volume-field", &id_salt),
        &mut typed,
        VOLUME_FIELD_W,
        Some(1.0),
        |g| gain::label(*g, unit),
        |text| gain::parse(text, unit),
    )
    .on_hover_text(t("widget.volume_field_hint"));
    let mut resp = resp;
    if typed != *gain {
        *gain = typed;
        resp.mark_changed();
    }
    resp
}

/// Width of the speed field, and its distance from the slider.
pub const SPEED_FIELD_W: f32 = 66.0;
pub const SPEED_GAP: f32 = 8.0;

/// The playback speed: a slider of the fixed steps of
/// [`framecut_core::speed::SCALE`] (0,1× to 10×, evenly apart, the knob
/// going to the nearest) and a field on its right for any speed between
/// («1,0×», typed as «1,5», «1,5x» or «150%»; one between two steps puts the
/// knob between them); without `slider` the field alone. Double click on
/// either: 1×. While the knob is dragged the speed shown follows it, and
/// `changed()` comes once it is let go, so that playback is not started over
/// at every step. Above 4×, where playback is silent, a crossed loudspeaker
/// stands in the field and «звук выкл.» is said on hover. `reverse`: J plays
/// backward at this speed, shown in the field («−2×»).
pub fn speed(
    ui: &mut Ui,
    speed: &mut f64,
    width: f32,
    height: f32,
    slider: bool,
    reverse: Option<f64>,
) -> Response {
    use framecut_core::speed as sp;
    let id = ui.make_persistent_id("playback-speed");
    let dragging_id = id.with("dragging");
    let mut changed = false;
    let mut resp = None;
    if slider {
        let slider_w = (width - SPEED_FIELD_W - SPEED_GAP).max(40.0);
        let (rect, r) = ui.allocate_exact_size(vec2(slider_w, height), Sense::click_and_drag());
        let line = Rect::from_min_max(
            pos2(rect.left() + 7.0, rect.center().y - 1.5),
            pos2(rect.right() - 7.0, rect.center().y + 1.5),
        );
        let mut shown = ui
            .data(|d| d.get_temp::<f64>(dragging_id))
            .unwrap_or(*speed);
        if r.double_clicked() {
            shown = 1.0;
            changed = true;
            ui.data_mut(|d| d.remove::<f64>(dragging_id));
        } else if let Some(p) = r
            .interact_pointer_pos()
            .filter(|_| r.dragged() || r.clicked())
        {
            shown = sp::from_slider(f64::from((p.x - line.left()) / line.width()));
            if r.dragged() && !r.drag_stopped() {
                ui.data_mut(|d| d.insert_temp(dragging_id, shown));
            } else {
                changed = true;
            }
        }
        if r.drag_stopped() {
            changed = true;
            ui.data_mut(|d| d.remove::<f64>(dragging_id));
        }
        if changed {
            *speed = shown;
        }
        let enabled = ui.is_enabled();
        let label = sp::label(shown);
        r.widget_info(|| WidgetInfo::slider(enabled, shown, &label));
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            let look = look(ui);
            p.rect_filled(line, CornerRadius::same(1), faded(ui, theme::OUTLINE));
            let x = line.left() + sp::slider_fraction(shown) as f32 * line.width();
            p.rect_filled(
                Rect::from_min_max(line.min, pos2(x, line.max.y)),
                CornerRadius::same(1),
                faded(ui, look.slider),
            );
            for mark in sp::MARKS {
                let mx = line.left() + sp::slider_fraction(mark) as f32 * line.width();
                theme::vline(
                    p,
                    mx,
                    (line.top() - 3.0)..=(line.bottom() + 3.0),
                    faded(ui, MUTED),
                );
            }
            let hovered = (r.hovered() || r.dragged()) && enabled;
            p.circle_filled(
                pos2(x, line.center().y),
                if hovered { 6.5 } else { 6.0 },
                faded(ui, look.fill),
            );
        }
        if r.hovered() && enabled {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let about = if sp::sounds_at(shown) {
            label
        } else {
            format!("{label}: {}", t("speed.sound_off"))
        };
        resp = Some(r.on_hover_text(format!("{about}\n{}", t("view.speed_hint"))));
        if let Some(d) = ui.data(|d| d.get_temp::<f64>(dragging_id)) {
            // The field follows the knob while it moves.
            let mut v = d;
            let at = ui.cursor().left_center();
            value_field(
                ui,
                ("speed-field", 0),
                &mut v,
                SPEED_FIELD_W,
                None,
                |v| sp::label(*v),
                sp::parse,
            );
            if !sp::sounds_at(d) {
                sound_off_mark(ui, at);
            }
            return resp.expect("set above");
        }
    }
    let mut typed = *speed;
    let silent = reverse.is_none() && !sp::sounds_at(typed);
    let at = ui.cursor().left_center();
    let field = value_field(
        ui,
        ("speed-field", 0),
        &mut typed,
        SPEED_FIELD_W.min(width),
        Some(1.0),
        |v| match reverse {
            Some(r) => framecut_core::tr!("speed.reverse_short", speed = sp::label(r)),
            None => sp::label(*v),
        },
        sp::parse,
    );
    let hint = t("view.speed_field_hint");
    let field = field.on_hover_text(if silent {
        let off = t("speed.sound_off");
        format!("{}: {off}\n{hint}", sp::label(typed))
    } else {
        hint.to_string()
    });
    // While a speed is typed its text has the whole field.
    if silent && !field.has_focus() {
        sound_off_mark(ui, at);
    }
    if typed != *speed {
        *speed = typed;
        changed = true;
    }
    let mut out = resp.unwrap_or(field);
    if changed {
        out.mark_changed();
    }
    out
}

/// The crossed loudspeaker in the speed field, by its left edge (`at` is the
/// middle of that edge): above 4× playback is silent.
fn sound_off_mark(ui: &Ui, at: egui::Pos2) {
    let center = at + vec2(6.0 + SOUND_OFF_SIZE / 2.0, 0.0);
    icons::paint(
        ui.painter(),
        Icon::Muted,
        center,
        SOUND_OFF_SIZE,
        faded(ui, MUTED),
    );
}

/// Side of [`sound_off_mark`]: «10,0×» stays clear of it.
const SOUND_OFF_SIZE: f32 = 13.0;

/// Height of every button with a label.
pub const BUTTON_H: f32 = theme::CONTROL_H;

/// The main action: filled ([`theme::main`]), dark bold text.
pub fn primary_button(ui: &mut Ui, label: &str, size: Vec2, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let on = enabled && ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, on, label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && on);
        let (fill, color) = if !on {
            (theme::BUTTON_OFF, theme::BUTTON_OFF_TEXT)
        } else {
            let look = look(ui);
            (anim::mix(look.fill, look.hover, h), theme::ON_ACC)
        };
        p.rect_filled(
            theme::snap(ui.ctx(), rect),
            CornerRadius::same(theme::R_BUTTON),
            fill,
        );
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            theme::semibold(theme::SIZE_BUTTON),
            color,
        );
        focus_ring(ui, &resp, rect, theme::R_BUTTON);
    }
    if resp.hovered() && on {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A quiet button for secondary actions in dialogs: a field's surface with
/// a thin edge, lighter on hover.
pub fn button(ui: &mut Ui, label: &str) -> Response {
    let g = galley(ui, label, theme::semibold(theme::SIZE_BODY), TEXT);
    let pad = ui.spacing().button_padding.x;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(g.size().x + 2.0 * pad, BUTTON_H), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let edge = if resp.is_pointer_button_down_on() {
            theme::FIELD_FOCUS
        } else {
            theme::FIELD_EDGE
        };
        ui.painter().rect_filled(
            r,
            CornerRadius::same(theme::R_BUTTON),
            anim::mix(theme::FIELD, theme::FIELD_HOVER, h),
        );
        ui.painter().rect_stroke(
            r,
            CornerRadius::same(theme::R_BUTTON),
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        ui.painter()
            .galley_with_override_text_color(r.center() - g.size() / 2.0, g, TEXT);
        focus_ring(ui, &resp, r, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Every link of the program: muted, lighter and underlined under the mouse.
pub fn link(ui: &mut Ui, label: &str) -> Response {
    link_sized(ui, label, theme::SIZE_BODY)
}

/// [`link`] in a size of the scale.
pub fn link_sized(ui: &mut Ui, label: &str, size: f32) -> Response {
    let enabled = ui.is_enabled();
    let g = galley(ui, label, theme::font(size), MUTED);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(g.size().x, g.size().y.max(20.0)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Link, enabled, label));
    if ui.is_rect_visible(rect) {
        // Disabled: the Ui paints it at 0.45 itself.
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let color = anim::mix(MUTED, TEXT, h);
        let top = rect.center().y - g.size().y / 2.0;
        if h > 0.0 {
            let y = theme::crisp(ui.ctx(), top + g.size().y - 1.0);
            ui.painter()
                .hline(rect.x_range(), y, Stroke::new(1.0, color.gamma_multiply(h)));
        }
        ui.painter()
            .galley_with_override_text_color(pos2(rect.left(), top), g, color);
        focus_ring(ui, &resp, rect.expand2(vec2(4.0, 0.0)), theme::R_INNER);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Corner radius of a frame drawn 2 outside a control rounded by `radius`:
/// the two corners have one centre.
fn ring_radius(radius: u8) -> u8 {
    radius + 2
}

/// A thin light frame around a control that has the keyboard (Tab).
pub fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, radius: u8) {
    if resp.has_focus() && ui.memory(|m| m.focused()) == Some(resp.id) {
        let r = theme::snap(ui.ctx(), rect.expand(2.0));
        ui.painter().rect_stroke(
            r,
            CornerRadius::same(ring_radius(radius)),
            Stroke::new(1.3, theme::FOCUS),
            StrokeKind::Inside,
        );
    }
}

/// The switch of a setting: 40×22, fully rounded. On: a filled track
/// ([`theme::main`]) with a dark knob on the right; off: a dark track with a
/// grey knob on the left.
/// The knob runs across in [`theme::ANIM_TOGGLE_MS`]. Space or Enter switches
/// it when it has the keyboard.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *on, label));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let t = anim::toggle(ui.ctx(), resp.id.with("toggle"), *on, theme::ANIM_TOGGLE_MS);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let off_track = anim::mix(theme::TOGGLE_OFF, theme::hover(theme::TOGGLE_OFF), h);
        let look = look(ui);
        let on_track = anim::mix(look.fill, look.hover, h);
        let p = ui.painter();
        p.rect_filled(
            r,
            CornerRadius::same(11),
            faded(ui, anim::mix(off_track, on_track, t)),
        );
        let x = r.left() + 11.0 + t * (r.width() - 22.0);
        let p = if *on { on_main(ui) } else { p.clone() };
        p.circle_filled(
            pos2(x, r.center().y),
            8.0,
            faded(ui, anim::mix(MUTED, theme::ON_ACC, t)),
        );
        focus_ring(ui, &resp, r, 11);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Height of a keycap.
pub const KEYCAP_H: f32 = 24.0;
const KEYCAP_GAP: f32 = 6.0;
const KEYCAP_PAD: f32 = 8.0;

/// How wide [`keycaps`] draws `parts`.
pub fn keycaps_width(ui: &Ui, parts: &[String]) -> f32 {
    let caps: f32 = parts
        .iter()
        .map(|p| {
            (galley(ui, p, theme::semibold(theme::SIZE_CAPTION), TEXT)
                .size()
                .x
                + 2.0 * KEYCAP_PAD)
                .max(KEYCAP_H)
        })
        .sum();
    caps + KEYCAP_GAP * parts.len().saturating_sub(1) as f32
}

/// A shortcut as keys side by side: «Ctrl» «Shift» «E». Each a dark cap with
/// a thin edge, 24 high, 6 apart. `waiting`: a frame around them
/// while the next press is awaited (then `parts` says so). Clickable.
pub fn keycaps(ui: &mut Ui, parts: &[String], waiting: bool, label: &str) -> Response {
    let width = keycaps_width(ui, parts);
    let pad = if waiting { 6.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width + 2.0 * pad, KEYCAP_H + 2.0 * pad),
        Sense::click(),
    );
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let edge = anim::mix(theme::KEYCAP_EDGE, theme::EDGE_HOVER, h);
        let mut x = rect.left() + pad;
        for part in parts {
            let g = galley(ui, part, theme::semibold(theme::SIZE_CAPTION), TEXT);
            let w = (g.size().x + 2.0 * KEYCAP_PAD).max(KEYCAP_H);
            let cap = theme::snap(
                ui.ctx(),
                Rect::from_min_size(pos2(x, rect.top() + pad), vec2(w, KEYCAP_H)),
            );
            let p = ui.painter();
            p.rect_filled(
                cap,
                CornerRadius::same(theme::R_BUTTON),
                faded(ui, theme::FIELD),
            );
            p.rect_stroke(
                cap,
                CornerRadius::same(theme::R_BUTTON),
                Stroke::new(1.0, faded(ui, edge)),
                StrokeKind::Inside,
            );
            p.galley_with_override_text_color(
                cap.center() - g.size() / 2.0,
                g,
                faded(ui, if waiting { MUTED } else { TEXT }),
            );
            x += w + KEYCAP_GAP;
        }
        if waiting {
            let r = theme::snap(ui.ctx(), rect);
            ui.painter().rect_stroke(
                r,
                CornerRadius::same(ring_radius(theme::R_BUTTON)),
                Stroke::new(1.3, theme::FOCUS),
                StrokeKind::Inside,
            );
        } else {
            focus_ring(ui, &resp, rect, theme::R_BUTTON);
        }
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// The text of every field, its hint and its unit: one size.
pub const FIELD_FONT: f32 = theme::SIZE_BODY;
/// From a field's edges to its text, the same on both sides.
pub const FIELD_PAD: f32 = theme::PAD_CARD;
/// Between the text and what stands on the field's right (a unit, a key).
const FIELD_GAP: f32 = 8.0;

/// What a text field shows besides its text.
#[derive(Clone, Copy, Debug, Default)]
pub struct Field<'a> {
    /// Muted, while the field is empty.
    pub hint: &'a str,
    /// The key that puts the keyboard in the field («Ctrl+F»), dim on the
    /// right while the field is empty and not in use.
    pub shortcut: &'a str,
    /// A unit after the text («МБ», «с»), always on the right.
    pub suffix: &'a str,
    /// Put the keyboard in the field now.
    pub focus: bool,
    /// The text edit's own id, for a field whose state is kept outside it.
    pub id: Option<egui::Id>,
    /// The text against the right, before the unit (numbers).
    pub right: bool,
    /// Room kept free at the field's right edge, for a button over it.
    pub reserve: f32,
    /// Marked as wrong: an edge in the warning colour.
    pub error: bool,
}

/// Every text field of the program: the field's surface, radius 6, always
/// [`theme::FIELD_H`] high whatever is typed and in any language, its text,
/// hint and unit centred on the field's middle line. A click anywhere on the
/// field (its margins too) puts the keyboard in it. Returns the text edit's
/// response.
pub fn text_field(ui: &mut Ui, text: &mut String, width: f32, field: Field<'_>) -> Response {
    // Clicked, but no stop for Tab: that is the text in it.
    let (rect, around) = ui.allocate_exact_size(vec2(width, theme::FIELD_H), Sense::CLICK);
    let r = theme::snap(ui.ctx(), rect);
    let font = theme::font(FIELD_FONT);
    let suffix = (!field.suffix.is_empty()).then(|| galley(ui, field.suffix, font.clone(), MUTED));
    let shortcut = (!field.shortcut.is_empty()).then(|| {
        galley(
            ui,
            field.shortcut,
            theme::font(theme::SIZE_CAPTION),
            theme::KEY_HINT,
        )
    });
    let right = suffix
        .as_ref()
        .or(shortcut.as_ref())
        .map_or(0.0, |g| g.size().x + FIELD_GAP)
        + field.reserve;
    // The text edit takes the field's whole height and centres its line in
    // it, so the text, its hint and the caret share the middle line with
    // whatever is drawn on the right.
    let text_rect = Rect::from_min_max(
        pos2(r.left() + FIELD_PAD, r.top()),
        pos2(
            (r.right() - FIELD_PAD - right).max(r.left() + FIELD_PAD + 20.0),
            r.bottom(),
        ),
    );
    // The field's surface goes under the text: its place is taken first.
    let under = ui.painter().add(egui::Shape::Noop);
    let mut edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(field.hint).font(font.clone()).color(DIM))
        .font(font)
        .text_color(TEXT)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .align(if field.right {
            Align2::RIGHT_CENTER
        } else {
            Align2::LEFT_CENTER
        })
        .desired_width(text_rect.width());
    if let Some(id) = field.id {
        edit = edit.id(id);
    }
    let mut edit = ui.put(text_rect, edit);
    if field.focus || (around.clicked() && !edit.has_focus()) {
        edit.request_focus();
    }
    // Esc puts back the text the field had when the keyboard came in.
    let before_id = edit.id.with("before-typing");
    if edit.gained_focus() {
        ui.data_mut(|d| d.insert_temp(before_id, text.clone()));
    } else if edit.lost_focus()
        && let Some(before) = ui.data_mut(|d| d.remove_temp::<String>(before_id))
        && escaped(ui, edit.id)
        && *text != before
    {
        *text = before;
        edit.mark_changed();
    }
    // A press anywhere else (the picture, the timeline, a panel's background,
    // a button) takes the keyboard out of the field: the caret goes, and a
    // field that keeps a value takes what is typed, as Enter does.
    if edit.has_focus() && pressed_outside(ui, r) {
        edit.surrender_focus();
    }
    if around.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    let lit = edit.has_focus();
    let h = anim::hover(
        ui.ctx(),
        edit.id.with("field"),
        (edit.hovered() || around.hovered()) && ui.is_enabled(),
    );
    let p = ui.painter();
    p.set(
        under,
        egui::Shape::rect_filled(
            r,
            CornerRadius::same(theme::R),
            anim::mix(theme::FIELD, theme::FIELD_HOVER, h),
        ),
    );
    let edge = if field.error {
        theme::WARN
    } else if lit {
        theme::FIELD_FOCUS
    } else {
        theme::FIELD_EDGE
    };
    p.rect_stroke(
        r,
        CornerRadius::same(theme::R),
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    let right_at = pos2(r.right() - FIELD_PAD - field.reserve, r.center().y);
    if let Some(g) = suffix {
        p.galley(
            theme::snap(
                ui.ctx(),
                Align2::RIGHT_CENTER.anchor_size(right_at, g.size()),
            )
            .min,
            g,
            MUTED,
        );
    } else if let Some(g) = shortcut
        && !lit
        && text.is_empty()
    {
        p.galley(
            theme::snap(
                ui.ctx(),
                Align2::RIGHT_CENTER.anchor_size(right_at, g.size()),
            )
            .min,
            g,
            theme::KEY_HINT,
        );
    }
    edit
}

/// Whether the pointer was pressed this frame somewhere outside `rect`.
fn pressed_outside(ui: &Ui, rect: Rect) -> bool {
    ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| !rect.contains(p))
    })
}

/// How the keyboard left a field: Enter, Tab or a press elsewhere keep what
/// is typed; Esc puts back the value it had before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Keep,
    Revert,
}

/// The value a field is left with. Kept: what is typed, read by `parse` and
/// brought into range by `fit`; something unreadable gives `last`, the last
/// good value. Reverted: `start`, the value before the typing began.
pub fn leave_value<T>(
    typed: &str,
    last: T,
    start: T,
    leave: Leave,
    parse: impl Fn(&str) -> Option<T>,
    fit: impl Fn(T) -> T,
) -> T {
    match leave {
        Leave::Revert => start,
        Leave::Keep => parse(typed).map_or(last, fit),
    }
}

/// Whether Esc left the field `id` this frame (it had the keyboard before).
fn escaped(ui: &Ui, id: egui::Id) -> bool {
    ui.input(|i| i.key_pressed(egui::Key::Escape)) && ui.memory(|m| m.had_focus_last_frame(id))
}

/// How a one-off typing field was left: Enter, Tab or a press elsewhere
/// take what is typed; Esc drops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryEnd {
    Commit,
    Cancel,
}

/// A field opened over something shown (the time code) to type a new value
/// into: the keyboard goes in at once (`first`), and the field says when it
/// is left and how.
pub fn entry(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    text: &mut String,
    width: f32,
    first: bool,
) -> Option<EntryEnd> {
    let id = ui.make_persistent_id(id_salt);
    let escape = escaped(ui, id);
    let resp = text_field(
        ui,
        text,
        width,
        Field {
            id: Some(id),
            focus: first,
            ..Field::default()
        },
    );
    if first {
        // The whole text selected: typing replaces it.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            );
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), id);
        }
        return None;
    }
    if escape {
        return Some(EntryEnd::Cancel);
    }
    (!resp.has_focus()).then_some(EntryEnd::Commit)
}

/// A value of any kind in a [`text_field`]: shown by `show`, read from what
/// is typed by `parse`. While the keyboard is in it, a readable text is taken
/// at once; leaving with Enter, Tab or a press elsewhere keeps what is there
/// (something unreadable gives the last good value back), Esc puts back the
/// value before the typing. A double click gives `reset`, when there is one.
/// `changed()` when the value changed.
pub fn value_field<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut T,
    width: f32,
    reset: Option<T>,
    show: impl Fn(&T) -> String,
    parse: impl Fn(&str) -> Option<T>,
) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let (typed_id, start_id) = (id.with("typed"), id.with("start"));
    let escape = escaped(ui, id);
    let typed: Option<String> = ui.data(|d| d.get_temp(typed_id));
    let mut text = typed.clone().unwrap_or_else(|| show(value));
    let before = value.clone();
    let mut resp = text_field(
        ui,
        &mut text,
        width,
        Field {
            id: Some(id),
            right: true,
            ..Field::default()
        },
    );
    if let Some(r) = reset.filter(|_| resp.double_clicked()) {
        *value = r;
        resp.surrender_focus();
        ui.data_mut(|d| {
            d.remove::<String>(typed_id);
            d.remove::<T>(start_id);
        });
    } else if resp.has_focus() {
        if ui.data(|d| d.get_temp::<T>(start_id)).is_none() {
            ui.data_mut(|d| d.insert_temp(start_id, value.clone()));
        }
        if resp.changed()
            && let Some(v) = parse(&text)
        {
            *value = v;
        }
        ui.data_mut(|d| d.insert_temp(typed_id, text));
    } else if typed.is_some() {
        let start = ui
            .data(|d| d.get_temp::<T>(start_id))
            .unwrap_or_else(|| value.clone());
        let leave = if escape { Leave::Revert } else { Leave::Keep };
        *value = leave_value(&text, value.clone(), start, leave, &parse, |v| v);
        ui.data_mut(|d| {
            d.remove::<String>(typed_id);
            d.remove::<T>(start_id);
        });
    }
    if *value != before {
        resp.mark_changed();
    }
    resp
}

/// A search field: [`text_field`] with `shortcut` shown on its right.
pub fn search_field(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    shortcut: &str,
    width: f32,
    focus: bool,
) -> Response {
    text_field(
        ui,
        text,
        width,
        Field {
            hint,
            shortcut,
            focus,
            ..Field::default()
        },
    )
}

/// How a [`number_field`] reads and writes its number.
#[derive(Clone, Copy, Debug)]
pub struct Number<'a> {
    pub min: f64,
    pub max: f64,
    /// Decimals kept; trailing zeros are not shown.
    pub decimals: usize,
    /// What ↑ and ↓ add and take away.
    pub step: f64,
    /// The unit on the field's right.
    pub suffix: &'a str,
}

/// `text` as a number, with either separator and any spaces: «2,5», "2.5", «1 000».
pub fn parse_number(text: &str) -> Option<f64> {
    let plain: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{202f}')
        .map(|c| if c == ',' { '.' } else { c })
        .collect();
    plain.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn round_to(value: f64, decimals: usize) -> f64 {
    let k = 10f64.powi(decimals as i32);
    (value * k).round() / k
}

/// A number typed into a [`text_field`]: the language's decimal separator,
/// either one accepted. A number in range is taken as it is typed; leaving
/// the field takes what is there brought into range (or puts back the last
/// good number). ↑ and ↓ step it. `changed()` when the number changed.
pub fn number_field(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut f64,
    width: f32,
    n: Number<'_>,
) -> Response {
    number_field_with(ui, id_salt, value, width, n, Field::default())
}

/// [`number_field`] with more of the field's look: `look` gives everything
/// but the unit and the id.
pub fn number_field_with(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut f64,
    width: f32,
    n: Number<'_>,
    look: Field<'_>,
) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let (typed_id, start_id) = (id.with("typed"), id.with("start"));
    let shown = |v: f64| framecut_core::i18n::decimal_trimmed(v, n.decimals);
    let fit = |v: f64| round_to(v.clamp(n.min, n.max), n.decimals);
    let escape = escaped(ui, id);
    // While the keyboard is in it, what is typed stays as typed.
    let typed: Option<String> = ui.data(|d| d.get_temp(typed_id));
    let mut text = typed.clone().unwrap_or_else(|| shown(*value));
    let before = *value;
    let mut resp = text_field(
        ui,
        &mut text,
        width,
        Field {
            suffix: n.suffix,
            id: Some(id),
            ..look
        },
    );
    if resp.has_focus() {
        if ui.data(|d| d.get_temp::<f64>(start_id)).is_none() {
            ui.data_mut(|d| d.insert_temp(start_id, *value));
        }
        let (up, down) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            )
        });
        if up || down {
            let base = parse_number(&text).unwrap_or(*value);
            *value = fit(if up { base + n.step } else { base - n.step });
            text = shown(*value);
        } else if resp.changed()
            && let Some(v) = parse_number(&text)
            && (n.min..=n.max).contains(&v)
        {
            *value = round_to(v, n.decimals);
        }
        ui.data_mut(|d| d.insert_temp(typed_id, text));
    } else if typed.is_some() {
        // The keyboard left it: what is there, brought into range (Enter, a
        // press elsewhere), or with Esc the number before the typing.
        let start = ui.data(|d| d.get_temp::<f64>(start_id)).unwrap_or(*value);
        let leave = if escape { Leave::Revert } else { Leave::Keep };
        *value = leave_value(&text, *value, start, leave, parse_number, fit);
        ui.data_mut(|d| {
            d.remove::<String>(typed_id);
            d.remove::<f64>(start_id);
        });
    }
    if *value != before {
        resp.mark_changed();
    }
    resp
}

/// From an icon to the text it stands beside, in a menu or a side list.
const ICON_GAP: f32 = 10.0;

/// An item of a menu with its icon, as egui draws the items without one: the
/// icon is muted, lighter when the item is under the mouse or has the
/// keyboard. Disabled, the `Ui` fades all of it.
pub struct MenuItem<'a> {
    icon: Icon,
    label: &'a str,
    danger: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(icon: Icon, label: &'a str) -> Self {
        Self {
            icon,
            label,
            danger: false,
        }
    }

    /// Takes something away: the icon and the text are red.
    pub fn danger(self) -> Self {
        Self {
            danger: true,
            ..self
        }
    }
}

impl egui::Widget for MenuItem<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let pad = ui.spacing().button_padding;
        let g = galley(ui, self.label, theme::font(theme::SIZE_BODY), TEXT);
        let size = vec2(
            icons::SIZE + ICON_GAP + g.size().x + 2.0 * pad.x,
            (g.size().y + 2.0 * pad.y).max(ui.spacing().interact_size.y),
        );
        // A menu gives all its items the width of the longest.
        let (rect, resp) = ui.allocate_at_least(size, Sense::click());
        let enabled = ui.is_enabled();
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, self.label));
        if ui.is_rect_visible(rect) {
            let look = *ui.style().interact(&resp);
            ui.painter().rect(
                rect,
                look.corner_radius,
                look.weak_bg_fill,
                look.bg_stroke,
                StrokeKind::Inside,
            );
            let lit = enabled && (resp.hovered() || resp.has_focus());
            let (icon, text) = if self.danger {
                (theme::CLIP, theme::CLIP)
            } else {
                let h = anim::hover(ui.ctx(), resp.id, lit);
                (anim::mix(MUTED, TEXT, h), look.text_color())
            };
            let left = rect.left() + pad.x;
            let middle = rect.center().y;
            let center = pos2(left + icons::SIZE / 2.0, middle);
            icons::paint(ui.painter(), self.icon, center, icons::SIZE, icon);
            let at = pos2(left + icons::SIZE + ICON_GAP, middle - g.size().y / 2.0);
            ui.painter().galley_with_override_text_color(at, g, text);
        }
        resp
    }
}

/// An item of a side list with its icon: `height` high, a lighter plate when
/// chosen or under the mouse, radius 6.
pub fn nav_item(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    width: f32,
    height: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, selected, label));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled && !selected);
        let p = ui.painter();
        if selected {
            p.rect_filled(r, CornerRadius::same(theme::R), theme::ROW_SEL);
        } else if h > 0.0 {
            p.rect_filled(
                r,
                CornerRadius::same(theme::R),
                theme::TRACK.gamma_multiply(h),
            );
        }
        let (font, color) = if selected {
            (theme::semibold(theme::SIZE_BODY), TEXT)
        } else {
            (theme::font(theme::SIZE_BODY), anim::mix(MUTED, TEXT, h))
        };
        let left = r.left() + theme::PAD_CARD;
        let center = pos2(left + icons::SIZE / 2.0, r.center().y);
        icons::paint(p, icon, center, icons::SIZE, color);
        let left = left + icons::SIZE + ICON_GAP;
        let shown = fit_end(ui, label, &font, r.right() - theme::PAD_CARD - left);
        p.text(
            pos2(left, r.center().y),
            Align2::LEFT_CENTER,
            shown,
            font,
            color,
        );
        focus_ring(ui, &resp, r, theme::R);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Play's circle in the transport row: [`icons::PLAY_HIT`] across.
pub const PLAY_R: f32 = icons::PLAY_HIT / 2.0;

/// A filled circle ([`theme::main`]) with a dark play triangle or pause bars,
/// `radius` big: the icons at full size in the transport's circle (radius
/// 20), in step with it when smaller.
pub fn play_button(ui: &mut Ui, playing: bool, radius: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(radius * 2.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| {
        WidgetInfo::labeled(
            Role::Button,
            enabled,
            if playing {
                t("widget.pause")
            } else {
                t("widget.play")
            },
        )
    });
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        // The circle on whole pixels, so its edge is even all round.
        let c = theme::snap(ui.ctx(), rect).center();
        let look = look(ui);
        let fill = if resp.is_pointer_button_down_on() && enabled {
            look.pressed
        } else if resp.hovered() && enabled {
            look.hover
        } else {
            look.fill
        };
        p.circle_filled(c, radius, faded(ui, fill));
        let scale = (radius / PLAY_R).min(1.0);
        icons::paint_transport(
            &on_main(ui),
            if playing { Icon::Pause } else { Icon::Play },
            c,
            scale,
            theme::ON_ACC,
        );
        focus_ring(ui, &resp, rect, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A frame step (or another transport icon) on its own click area, `size`
/// across (at least [`icons::STEP_HIT`]): the text colour; on hover lighter
/// on a #262626 plate; pressed, a #2e2e2e plate; disabled at 0.45;
/// `active` (a mode that is on) marked by a thin plate, never a coloured fill.
pub fn transport_button(ui: &mut Ui, icon: Icon, size: f32, active: bool, hint: &str) -> Response {
    let side = size.max(icons::STEP_HIT);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, active, hint));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let p = ui.painter();
        let pressed = resp.is_pointer_button_down_on() && enabled;
        if pressed {
            p.rect_filled(r, CornerRadius::same(theme::R_BUTTON), theme::CONTROL);
        } else if h > 0.0 {
            p.rect_filled(
                r,
                CornerRadius::same(theme::R_BUTTON),
                theme::TAB_HOVER.gamma_multiply(h),
            );
        }
        if active && !pressed {
            p.rect_stroke(
                r,
                CornerRadius::same(theme::R_BUTTON),
                Stroke::new(1.0, theme::OUTLINE),
                StrokeKind::Inside,
            );
        }
        let color = anim::mix(TEXT, theme::PRIMARY_HOVER, h);
        match icon {
            Icon::Play | Icon::Pause | Icon::PrevFrame | Icon::NextFrame => {
                icons::paint_transport(p, icon, r.center(), 1.0, faded(ui, color))
            }
            _ => icons::paint(p, icon, r.center(), icons::SIZE, faded(ui, color)),
        }
        focus_ring(ui, &resp, r, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if hint.is_empty() {
        resp
    } else {
        resp.on_hover_text(hint)
    }
}

/// Side of [`icon_toggle`].
pub const ICON_TOGGLE: f32 = icons::STEP_HIT;

/// A checkbox drawn as an icon: on, in the accent on a plate; off, muted,
/// on a plate only under the mouse. `label` is its name for screen readers,
/// `hint` is said on hover.
pub fn icon_toggle(
    ui: &mut Ui,
    icon: Icon,
    checked: &mut bool,
    label: &str,
    hint: &str,
) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::splat(ICON_TOGGLE), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *checked, label));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let (plate, color) = if *checked {
            (theme::SELECTED, theme::acc(ui.ctx()))
        } else {
            (theme::HOVER.gamma_multiply(h), MUTED)
        };
        ui.painter()
            .rect_filled(r, CornerRadius::same(theme::R_BUTTON), plate);
        icons::paint(
            ui.painter(),
            icon,
            r.center(),
            icons::TOGGLE_SIZE,
            faded(ui, color),
        );
        focus_ring(ui, &resp, r, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(hint)
}

/// A 16-point icon that acts as a button, `size` across (at least 28):
/// muted, white on hover, dim when off.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, hint: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size.max(icons::HIT)), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    if ui.is_rect_visible(rect) {
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        if h > 0.0 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::R_BUTTON),
                theme::hover(theme::BG).gamma_multiply(h),
            );
        }
        let color = anim::mix(MUTED, TEXT, h);
        icons::paint(ui.painter(), icon, rect.center(), icons::SIZE, color);
        focus_ring(ui, &resp, rect, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if hint.is_empty() {
        resp
    } else {
        resp.on_hover_text(hint)
    }
}

/// An icon button of the window's top row: 32 across, muted; on hover the
/// text colour on a #262626 plate; disabled at 0.45.
pub fn toolbar_button(ui: &mut Ui, icon: Icon, hint: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(TOOLBAR_BUTTON), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        if h > 0.0 {
            ui.painter().rect_filled(
                r,
                CornerRadius::same(theme::R_BUTTON),
                theme::TAB_HOVER.gamma_multiply(h),
            );
        }
        icons::paint(
            ui.painter(),
            icon,
            r.center(),
            icons::SIZE,
            faded(ui, anim::mix(MUTED, TEXT, h)),
        );
        focus_ring(ui, &resp, r, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if hint.is_empty() {
        resp
    } else {
        resp.on_hover_text(hint)
    }
}

/// Side of [`toolbar_button`].
pub const TOOLBAR_BUTTON: f32 = 32.0;

/// An icon on a button of the theme's control colour, as egui draws its
/// buttons: `size` big (at least 28 high), lighter on hover.
pub fn icon_box_button(ui: &mut Ui, icon: Icon, size: Vec2, hint: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(size.x.max(icons::HIT), size.y.max(icons::HIT)),
        Sense::click(),
    );
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    if ui.is_rect_visible(rect) {
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        let fill = anim::mix(theme::CONTROL, theme::hover(theme::CONTROL), h);
        ui.painter().rect_filled(
            theme::snap(ui.ctx(), rect),
            CornerRadius::same(theme::R_BUTTON),
            faded(ui, fill),
        );
        let color = if enabled { TEXT } else { MUTED };
        icons::paint(ui.painter(), icon, rect.center(), icons::SIZE, color);
        focus_ring(ui, &resp, rect, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if hint.is_empty() {
        resp
    } else {
        resp.on_hover_text(hint)
    }
}

/// The title row of our windows, in place of egui's (whose cross and arrow
/// have sharp ends): the title, a chevron that folds the window when
/// `folded` is given, a cross on the right. True when the cross is clicked.
pub fn window_header(ui: &mut Ui, title: &str, folded: Option<&mut bool>) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP_TIGHT;
        if let Some(folded) = folded {
            let (icon, hint) = if *folded {
                (Icon::ChevronRight, t("widget.unfold"))
            } else {
                (Icon::ChevronDown, t("widget.fold"))
            };
            if icon_button(ui, icon, icons::HIT, hint).clicked() {
                *folded = !*folded;
            }
        }
        text(ui, title, theme::semibold(theme::SIZE_BODY), TEXT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = icon_button(ui, Icon::Close, icons::HIT, t("common.close")).clicked();
        });
    });
    close
}

/// The arrow of a drop-down list (`egui::ComboBox::icon`): our chevron, up
/// while the list is open, in the colour egui gives the list's text.
pub fn combo_icon(ui: &Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, open: bool) {
    let icon = if open {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let size = icons::SIZE.min(rect.height().max(12.0));
    icons::paint(
        ui.painter(),
        icon,
        rect.center(),
        size,
        visuals.fg_stroke.color,
    );
}

/// A status dot, 8 px.
pub fn dot(painter: &egui::Painter, center: Pos2, color: Color32) {
    painter.circle_filled(center, 4.0, color);
}

/// A dashed outline of a rectangle with rounded corners, `dash` long with
/// `gap` between, running on around the corners.
pub fn dashed_rounded_rect(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0_f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    const STEPS: u32 = 10;
    let mut points = Vec::with_capacity(4 * (STEPS as usize + 1) + 1);
    for (center, from) in corners {
        for k in 0..=STEPS {
            let a = (from + 90.0 * k as f32 / STEPS as f32).to_radians();
            points.push(center + vec2(a.cos(), a.sin()) * r);
        }
    }
    points.push(points[0]);
    painter.extend(egui::Shape::dashed_line(&points, stroke, dash, gap));
}

/// A 1 px separator across the available width, with room around it.
pub fn divider(ui: &mut Ui, space: f32) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), space * 2.0 + 1.0),
        Sense::hover(),
    );
    theme::hline(ui.painter(), rect.x_range(), rect.center().y, theme::LINE);
}

/// How high every bar is; its ends are round.
const BAR_H: f32 = 6.0;

/// The done part of a bar over `rect`, `w` wide. Its end may be between
/// pixels: rounded, a slow one would hop.
fn bar_done(p: &egui::Painter, rect: Rect, w: f32) {
    if w > 0.5 {
        let done = Rect::from_min_size(rect.min, vec2(w.max(BAR_H), rect.height()));
        p.add(
            egui::epaint::RectShape::filled(done, BAR_H / 2.0, theme::main(p.ctx()).fill)
                .with_round_to_pixels(false),
        );
    }
}

/// How much of something is taken, as the bar of [`progress_bar`]: nothing
/// runs here, so it is in its place at once.
pub fn share_bar(ui: &mut Ui, share: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, BAR_H), Sense::hover());
    let rect = theme::snap(ui.ctx(), rect);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, BAR_H / 2.0, theme::BAR_BG);
    bar_done(&p, rect, rect.width() * share.clamp(0.0, 1.0));
}

/// The bar of work that runs: 6 high, round ends, filled ([`theme::main`]).
/// `None`: the amount is not known yet, a piece runs along it.
pub fn progress_bar(ui: &mut Ui, fraction: Option<f32>, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, BAR_H), Sense::hover());
    let rect = theme::snap(ui.ctx(), rect);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, BAR_H / 2.0, theme::BAR_BG);
    match fraction {
        Some(f) => {
            // Glides between the updates of the work instead of stepping.
            let f = anim::progress(ui.ctx(), resp.id, f.clamp(0.0, 1.0));
            bar_done(&p, rect, rect.width() * f);
        }
        None => {
            // A third of the bar crossing it every 1.4 s.
            let piece = rect.width() * 0.32;
            let t = (ui.input(|i| i.time) / 1.4).fract() as f32;
            let x = rect.left() - piece + t * (rect.width() + piece);
            p.rect_filled(
                Rect::from_min_size(pos2(x, rect.top()), vec2(piece, rect.height())),
                BAR_H / 2.0,
                theme::main(ui.ctx()).fill,
            );
            anim::next_of_progress(ui.ctx());
        }
    }
    resp
}

/// A button's place while its work runs: `label` over a bar that fills it,
/// and with `cancel` a ✕ on the right. True when that is pressed.
pub fn progress_button(ui: &mut Ui, label: &str, fraction: f32, size: Vec2, cancel: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, label));
    let r = theme::snap(ui.ctx(), rect);
    let side = if cancel { r.height().min(40.0) } else { 0.0 };
    let cross = r.with_min_x(r.right() - side);
    let x = cancel.then(|| {
        let x = ui.interact(cross, resp.id.with("cancel"), Sense::click());
        x.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("common.cancel")));
        x.on_hover_text(format!("{} (Esc)", t("common.cancel")))
    });
    let share = anim::fill(ui.ctx(), resp.id, fraction.clamp(0.0, 1.0));
    let corners = CornerRadius::same(theme::R_BUTTON);
    // The label in the middle of what ✕ leaves, smaller when it is long.
    let room = r.width() - side - 12.0;
    let width = |ui: &Ui, font: FontId| galley(ui, label, font, TEXT).size().x;
    let font = [theme::SIZE_BUTTON, theme::SIZE_BODY]
        .map(theme::semibold)
        .into_iter()
        .find(|f| width(ui, f.clone()) <= room)
        .unwrap_or(theme::semibold(theme::SIZE_CAPTION));
    let shown = fit_end(ui, label, &font, room);
    let job = theme::tabular(ui.ctx(), &shown, font, TEXT);
    let text = ui.painter().layout_job(job);
    let middle = pos2(r.left() + (r.width() - side) / 2.0, r.center().y);
    // On each side of the bar's end: dark on light, light on dark.
    for (part, done) in fill_parts(r, share, ui.ctx().pixels_per_point()) {
        let fill = anim::mix(theme::BAR_BG, theme::main(ui.ctx()).fill, done);
        let color = anim::mix(TEXT, theme::ON_ACC, done);
        let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(part));
        p.rect_filled(r, corners, fill);
        p.galley_with_override_text_color(middle - text.size() / 2.0, text.clone(), color);
        if let Some(x) = &x {
            if x.hovered() {
                let plate = cross.shrink(6.0);
                p.rect_filled(plate, corners, color.gamma_multiply(0.14));
            }
            icons::paint(&p, Icon::Close, cross.center(), icons::SIZE, color);
        }
    }
    let Some(x) = x else { return false };
    focus_ring(ui, &x, cross.shrink(4.0), theme::R_INNER);
    if x.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    x.clicked()
}

/// A bar over `r` (on whole pixels) filled up to `share`: its parts and how
/// much of each is filled. What is cut off is cut at whole pixels, so the one
/// the end falls into is a part of its own, in between: the end moves by less
/// than a pixel instead of hopping from one to the next.
fn fill_parts(r: Rect, share: f32, ppp: f32) -> Vec<(Rect, f32)> {
    let end = r.width() * ppp * share.clamp(0.0, 1.0);
    let x = |px: f32| (r.left() + px / ppp).min(r.right());
    let (whole, part) = (end.floor(), end.fract());
    let next = if part > 0.0 { whole + 1.0 } else { whole };
    [
        (r.with_max_x(x(whole)), 1.0),
        (r.with_min_x(x(whole)).with_max_x(x(next)), part),
        (r.with_min_x(x(next)), 0.0),
    ]
    .into_iter()
    .filter(|(part, _)| part.width() > 0.0)
    .collect()
}

/// A vertical gradient over `rect`, from `top` to `bottom`.
pub fn gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A vertical scroll area in our style. The content gets the width less a
/// 10-point column on the right that holds a thin bar (6 wide, radius 3, no
/// track) and is never covered: nothing moves when the bar shows. The bar
/// shows while the pointer is over the area, while dragged and for a moment
/// after scrolling. A 12-point shade of `bg` at the top and the bottom says
/// there is more; it goes away at that end. `area` is egui's area with its
/// sizes; `add` gets the content's width.
/// The most of a log shown under «Подробности».
pub const LOG_TAIL: usize = 16 * 1024;

/// The end of a log file, read once per failure.
pub fn log_tail(path: &std::path::Path) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return t("export.log_unreadable").into();
    };
    let from = bytes.len().saturating_sub(LOG_TAIL);
    let text = String::from_utf8_lossy(&bytes[from..]).into_owned();
    if from > 0 {
        format!(
            "…\n{}",
            text.split_once('\n')
                .map_or(text.as_str(), |(_, rest)| rest)
        )
    } else {
        text
    }
}

/// A log in small monospace on the preview's dark ground, scrolled when
/// taller than `max_height`.
pub fn log_box(ui: &mut Ui, text: &str, max_height: f32) {
    let area = egui::ScrollArea::vertical()
        .max_height(max_height)
        .auto_shrink([false, true]);
    egui::Frame::new()
        .fill(theme::PREVIEW_BG)
        .corner_radius(CornerRadius::same(theme::R))
        .inner_margin(egui::Margin::same(theme::GAP as i8))
        .show(ui, |ui| {
            scroll_area(ui, "log-box", area, theme::PREVIEW_BG, |ui, cw| {
                ui.set_width(cw);
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .font(FontId::monospace(theme::MIN_TEXT))
                            .color(MUTED),
                    )
                    .wrap(),
                );
            });
        });
}

pub fn scroll_area<R>(
    ui: &mut Ui,
    salt: &str,
    area: egui::ScrollArea,
    bg: Color32,
    add: impl FnOnce(&mut Ui, f32) -> R,
) -> R {
    let key = ui.make_persistent_id(salt).with("bar");
    let width = ui.available_width();
    let content_w = (width - theme::SCROLL_COLUMN).max(1.0);
    let jump: Option<f32> = ui.data_mut(|d| d.remove_temp(key.with("jump")));
    let mut area = area
        .id_salt(salt)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(y) = jump {
        area = area.vertical_scroll_offset(y);
    }
    let out = area.show(ui, |ui| {
        ui.set_width(content_w);
        add(ui, content_w)
    });
    let view = out.inner_rect;
    let content_h = out.content_size.y;
    let offset = jump.unwrap_or(out.state.clamped_offset().y);
    let max = (content_h - view.height()).max(0.0);
    if max < 0.5 || view.height() < 8.0 {
        return out.inner;
    }
    let ctx = ui.ctx().clone();
    let painter = ui.painter_at(view);
    const SHADE: f32 = 12.0;
    let shade = |amount: f32| bg.gamma_multiply((amount / SHADE).clamp(0.0, 1.0));
    let content = Rect::from_min_max(view.min, pos2(view.left() + content_w, view.bottom()));
    gradient(
        &painter,
        Rect::from_min_max(content.min, pos2(content.right(), content.top() + SHADE)),
        shade(offset),
        Color32::TRANSPARENT,
    );
    gradient(
        &painter,
        Rect::from_min_max(pos2(content.left(), content.bottom() - SHADE), content.max),
        Color32::TRANSPARENT,
        shade(max - offset),
    );

    let x = view.right() - (theme::SCROLL_COLUMN + theme::SCROLL_W) / 2.0;
    let track = Rect::from_min_max(
        pos2(x, view.top() + 2.0),
        pos2(x + theme::SCROLL_W, view.bottom() - 2.0),
    );
    let handle_h = (track.height() * view.height() / content_h)
        .clamp(24.0_f32.min(track.height()), track.height());
    let travel = (track.height() - handle_h).max(1.0);
    let at = |offset: f32| {
        Rect::from_min_size(
            pos2(track.left(), track.top() + offset / max * travel),
            vec2(theme::SCROLL_W, handle_h),
        )
    };
    let resp = ui.interact(track.expand2(vec2(2.0, 0.0)), key, Sense::click_and_drag());
    let mut moved_to = None;
    if resp.dragged() {
        moved_to = Some(offset + resp.drag_delta().y * max / travel);
    } else if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
        && !at(offset).contains(p)
    {
        moved_to = Some((p.y - track.top() - handle_h / 2.0) / travel * max);
    }
    let offset = match moved_to {
        Some(y) => {
            let y = y.clamp(0.0, max);
            ui.data_mut(|d| d.insert_temp(key.with("jump"), y));
            ctx.request_repaint();
            y
        }
        None => offset,
    };
    // Shown for a moment after the content moved, however it moved.
    let now = ctx.input(|i| i.time);
    let (last, since) = ui
        .data(|d| d.get_temp::<(f32, f64)>(key.with("moved")))
        .unwrap_or((offset, f64::MIN));
    let since = if (last - offset).abs() > 0.5 {
        now
    } else {
        since
    };
    ui.data_mut(|d| d.insert_temp(key.with("moved"), (offset, since)));
    let recent = now - since < 0.8;
    if recent {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let show = ui.rect_contains_pointer(view) || resp.dragged() || recent;
    let alpha = anim::toggle(&ctx, key.with("shown"), show, theme::ANIM_DIALOG_MS);
    if alpha > 0.0 {
        let color = if resp.dragged() || resp.is_pointer_button_down_on() {
            theme::SCROLL_DRAG
        } else if resp.hovered() {
            theme::SCROLL_HOVER
        } else {
            theme::SCROLL
        };
        ui.painter().rect_filled(
            at(offset),
            CornerRadius::same(3),
            color.gamma_multiply(alpha),
        );
    }
    out.inner
}

/// 12 px semibold capitals with 0.6 between letters, dim.
pub fn section_title(ui: &mut Ui, title: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &title.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: theme::semibold(theme::MIN_TEXT),
            color: DIM,
            extra_letter_spacing: 0.6,
            ..Default::default()
        },
    );
    ui.add(egui::Label::new(job).selectable(false))
}

/// The name of a field, over it: 12 px, muted.
pub fn field_label(ui: &mut Ui, label: &str) -> Response {
    text(ui, label, theme::font(theme::SIZE_CAPTION), MUTED)
}

/// A note under a field: 12 px, dim.
pub fn hint(ui: &mut Ui, note: &str) -> Response {
    text(ui, note, theme::font(theme::MIN_TEXT), DIM)
}

/// A secondary action in dialogs: no fill, a 1 px edge, [`BUTTON_H`] high.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    secondary_button_sized(ui, label, None)
}

/// How wide [`secondary_button`] is.
pub fn secondary_width(ui: &Ui, label: &str) -> f32 {
    galley(ui, label, theme::semibold(theme::SIZE_BODY), TEXT)
        .size()
        .x
        + 32.0
}

/// [`secondary_button`] of a given `size`; `None` for the label's own.
pub fn secondary_button_sized(ui: &mut Ui, label: &str, size: Option<Vec2>) -> Response {
    let g = galley(ui, label, theme::semibold(theme::SIZE_BODY), TEXT);
    let (rect, resp) = ui.allocate_exact_size(
        size.unwrap_or(vec2(g.size().x + 32.0, BUTTON_H)),
        Sense::click(),
    );
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let r = theme::snap(ui.ctx(), rect);
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && enabled);
        if h > 0.0 {
            ui.painter().rect_filled(
                r,
                CornerRadius::same(theme::R_BUTTON),
                theme::FIELD_HOVER.gamma_multiply(h),
            );
        }
        let edge = anim::mix(theme::OUTLINE, theme::FIELD_FOCUS, h);
        ui.painter().rect_stroke(
            r,
            CornerRadius::same(theme::R_BUTTON),
            Stroke::new(1.0, faded(ui, edge)),
            StrokeKind::Inside,
        );
        ui.painter().galley_with_override_text_color(
            r.center() - g.size() / 2.0,
            g,
            faded(ui, TEXT),
        );
        focus_ring(ui, &resp, r, theme::R_BUTTON);
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// `text` cut at the end with "…" to fit `width` in `font`.
pub fn fit_end(ui: &Ui, text: &str, font: &FontId, width: f32) -> String {
    let fits = |t: &str| galley(ui, t, font.clone(), TEXT).size().x <= width;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if fits(&candidate) {
            low = mid
        } else {
            high = mid - 1
        }
    }
    chars[..low].iter().collect::<String>() + "…"
}

/// A small heading over a block of settings: 12 px, muted.
pub fn caption(ui: &mut Ui, label: &str) -> Response {
    text(ui, label, theme::font(theme::SIZE_CAPTION), MUTED)
}

/// egui's spinner in the muted color.
pub fn spinner(ui: &mut Ui) -> Response {
    ui.add(egui::Spinner::new().size(14.0).color(MUTED))
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    #[test]
    fn segmented_cells_are_equal_and_as_wide_as_the_longest_label() {
        let labels = [30.0, 92.0, 55.0];
        let width = tabs_width_for(&labels);
        let cell = tab_cell_width(width, labels.len());
        // Every cell holds the longest label with 16 on each side.
        assert!(cell >= 92.0 + 2.0 * TAB_SIDE - 0.01, "{cell}");
        // The cells and the gaps make up the switch.
        let total = 3.0 * cell + 2.0 * TABS_GAP + 2.0 * TABS_PAD;
        assert!((total - width).abs() < 0.01, "{total} vs {width}");
        // Squeezed: still equal, the labels get less room and end in "…".
        let squeezed = tab_cell_width(width * 0.6, 3);
        assert!(squeezed < cell && tab_label_room(squeezed) < 92.0);
        assert_eq!(tab_cell_width(0.0, 3), 0.0);
        assert_eq!(tab_label_room(4.0), 0.0);
    }
}

/// The main controls in every accent: what is on them is read, whatever the
/// mouse does and while they are disabled.
#[cfg(test)]
mod main_tests {
    use super::*;
    use eframe::egui::{Shape, epaint::ClippedShape};
    use framecut_core::config::Rgb;
    use theme::Main;

    /// The 24 offered, and some of one's own: the darkest, full ones and grey.
    fn accents() -> Vec<Rgb> {
        let own = [
            [0, 0, 0],
            [0, 0, 0x40],
            [0, 0, 255],
            [255, 0, 0],
            [0x60, 0, 0],
            [0, 255, 0],
            [0x80, 0, 0x80],
            [0x77, 0x77, 0x77],
            [255, 255, 0],
            [255, 255, 255],
        ];
        let offered = theme::ACCENTS.into_iter().map(|(_, c)| c);
        offered.chain(own.map(Rgb)).collect()
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum State {
        Idle,
        Hovered,
        Pressed,
        Disabled,
    }
    const STATES: [State; 4] = [State::Idle, State::Hovered, State::Pressed, State::Disabled];

    /// A colour drawn and where.
    #[derive(Clone, Copy, Debug)]
    struct Ink {
        color: Color32,
        rect: Rect,
        clip: Rect,
        text: bool,
    }

    fn inks(shapes: &[ClippedShape]) -> Vec<Ink> {
        fn walk(s: &Shape, clip: Rect, out: &mut Vec<Ink>) {
            let (color, text) = match s {
                Shape::Vec(v) => return v.iter().for_each(|s| walk(s, clip, out)),
                Shape::Rect(r) => (r.fill, false),
                Shape::Circle(c) => (c.fill, false),
                Shape::Path(p) => (p.fill, false),
                Shape::LineSegment { stroke, .. } => (stroke.color, false),
                Shape::Text(t) => {
                    let own = t.galley.job.sections[0].format.color;
                    let color = t.override_text_color.unwrap_or(own);
                    (color.gamma_multiply(t.opacity_factor), true)
                }
                _ => return,
            };
            if color != Color32::TRANSPARENT {
                out.push(Ink {
                    color,
                    rect: s.visual_bounding_rect(),
                    clip,
                    text,
                });
            }
        }
        let mut out = Vec::new();
        shapes
            .iter()
            .for_each(|c| walk(&c.shape, c.clip_rect, &mut out));
        out
    }

    struct Stage {
        ctx: egui::Context,
        time: f64,
        accent: (Rgb, bool),
    }

    impl Stage {
        fn new(accent: Rgb, timeline_only: bool) -> Self {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            Self {
                ctx,
                time: 0.0,
                accent: (accent, timeline_only),
            }
        }

        fn pass(
            &mut self,
            secs: f64,
            events: Vec<egui::Event>,
            add: &mut dyn FnMut(&mut Ui) -> Rect,
        ) -> (Rect, Vec<Ink>) {
            self.time += secs;
            theme::set_accent(&self.ctx, self.accent.0, self.accent.1);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut place = Rect::NOTHING;
            let mut out = self.ctx.run_ui(input, |ui| {
                ui.add_space(20.0);
                place = add(ui);
            });
            out.textures_delta.clear();
            (place, inks(&out.shapes))
        }

        /// `add` in `state`, all its glides over.
        fn shot(&mut self, state: State, add: fn(&mut Ui) -> Rect) -> (Rect, Vec<Ink>) {
            let mut add = |ui: &mut Ui| ui.add_enabled_ui(state != State::Disabled, add).inner;
            let (place, _) = self.pass(1.0, vec![egui::Event::PointerGone], &mut add);
            let at = place.center();
            let mut events = Vec::new();
            if state != State::Idle {
                events.push(egui::Event::PointerMoved(at));
            }
            self.pass(1.0, events, &mut add);
            let press = egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            };
            let events = if state == State::Pressed {
                vec![press]
            } else {
                Vec::new()
            };
            self.pass(0.1, events, &mut add);
            self.pass(0.1, Vec::new(), &mut add)
        }
    }

    /// What `ink` looks like over `under`.
    fn over(under: Color32, ink: Color32) -> Color32 {
        under.blend(ink)
    }

    /// The filled body at `place` and the marks drawn on it after, as they
    /// are seen on a panel.
    fn body_and_marks(place: Rect, inks: &[Ink]) -> (Color32, Vec<Color32>) {
        let first = inks
            .iter()
            .position(|i| !i.text && i.rect.expand(1.0).contains_rect(place))
            .expect("a body");
        let body = over(theme::SIDE, inks[first].color);
        let on = inks[first + 1..].iter();
        let marks: Vec<Color32> = on.map(|i| over(body, i.color)).collect();
        assert!(!marks.is_empty(), "nothing on it");
        (body, marks)
    }

    fn save(ui: &mut Ui) -> Rect {
        primary_button(ui, "Export", vec2(160.0, BUTTON_H), true).rect
    }
    fn save_off(ui: &mut Ui) -> Rect {
        primary_button(ui, "Export", vec2(160.0, BUTTON_H), false).rect
    }
    fn play(ui: &mut Ui) -> Rect {
        play_button(ui, false, PLAY_R).rect
    }
    fn pause(ui: &mut Ui) -> Rect {
        play_button(ui, true, PLAY_R).rect
    }
    fn ticked(ui: &mut Ui) -> Rect {
        let r = checkbox(ui, &mut true, "", TEXT).rect;
        Rect::from_center_size(r.center(), vec2(14.0, 14.0))
    }
    fn switched_on(ui: &mut Ui) -> Rect {
        toggle(ui, &mut true, "on").rect
    }

    #[test]
    fn what_is_on_the_accent_is_read_in_every_state() {
        type Add = fn(&mut Ui) -> Rect;
        let all: [(&str, Add); 5] = [
            ("button", save),
            ("play", play),
            ("pause", pause),
            ("checkbox", ticked),
            ("switch", switched_on),
        ];
        let mut least = [f32::MAX; 2];
        for accent in accents() {
            let shown = theme::readable(theme::rgb(accent));
            let look = Main::of(shown);
            // The main button that cannot be pressed is grey in any accent.
            let (place, inks) = Stage::new(accent, false).shot(State::Hovered, save_off);
            let grey = (theme::BUTTON_OFF, vec![theme::BUTTON_OFF_TEXT]);
            assert_eq!(body_and_marks(place, &inks), grey);
            for (name, add) in all {
                for state in STATES {
                    if (name, state) == ("button", State::Disabled) {
                        continue;
                    }
                    let about = format!("{name} {state:?} {accent}");
                    let (place, inks) = Stage::new(accent, false).shot(state, add);
                    let (body, marks) = body_and_marks(place, &inks);
                    let contrast = marks
                        .iter()
                        .map(|m| theme::contrast(*m, body))
                        .fold(f32::MAX, f32::min);
                    let expected = match (state, name) {
                        (State::Idle, _) => look.fill,
                        (State::Pressed, "play" | "pause") => look.pressed,
                        (State::Hovered | State::Pressed, _) => look.hover,
                        (State::Disabled, _) => {
                            // Grey and faded, its mark is not.
                            assert!(marks.iter().all(|m| *m == theme::ON_ACC), "{about}");
                            over(theme::SIDE, theme::PRIMARY.gamma_multiply(0.45))
                        }
                    };
                    let off = |a: u8, b: u8| a.abs_diff(b) <= 1;
                    assert!(
                        off(body.r(), expected.r())
                            && off(body.g(), expected.g())
                            && off(body.b(), expected.b()),
                        "{about}: {body:?}, not {expected:?}"
                    );
                    let k = usize::from(state == State::Disabled);
                    least[k] = least[k].min(contrast);
                    if state != State::Disabled {
                        assert!(contrast >= theme::ACC_CONTRAST, "{about}: {contrast}");
                    }
                }
            }
        }
        println!("least contrast: {:.2}, disabled {:.2}", least[0], least[1]);
        assert!(least[1] >= 3.0, "{}", least[1]);
    }

    /// Three cells, the one in the middle chosen; the place of that cell.
    fn tabs(ui: &mut Ui) -> Rect {
        let tabs = ["10", "20", "50"].map(|label| Tab {
            label,
            caption: "Discord",
            hint: "",
        });
        let rect = segmented_tabs(ui, &mut 1, &tabs, Some(330.0)).rect;
        let w = tab_cell_width(rect.width(), 3);
        Rect::from_center_size(rect.center(), vec2(w, rect.height() - 2.0 * TABS_PAD))
    }

    #[test]
    fn the_chosen_cell_is_read_in_every_state() {
        for accent in accents() {
            let shown = theme::readable(theme::rgb(accent));
            for state in STATES {
                let (cell, inks) = Stage::new(accent, false).shot(state, tabs);
                let about = format!("{accent} {state:?}");
                let plate = inks
                    .iter()
                    .filter(|i| !i.text && (i.rect.width() - cell.width()).abs() < 2.0)
                    .find(|i| (i.rect.center() - cell.center()).length() < 1.5)
                    .expect("the plate");
                let under = over(over(theme::SIDE, theme::TRACK), plate.color);
                let words: Vec<_> = inks
                    .iter()
                    .filter(|i| i.text && cell.contains(i.rect.center()))
                    .collect();
                assert_eq!(words.len(), 2, "{about}: once each, {words:?}");
                let least = words
                    .iter()
                    .map(|w| theme::contrast(over(under, w.color), under))
                    .fold(f32::MAX, f32::min);
                if state == State::Disabled {
                    // As without the accent, in greys.
                    let white = Stage::new(accent, true).shot(state, tabs).1;
                    assert!(white.iter().any(|i| i.color == plate.color), "{about}");
                    let label = theme::contrast(over(under, words[0].color), under);
                    assert!(label >= 3.0, "{about}: {label}");
                } else {
                    assert_eq!(plate.color, shown, "{about}");
                    assert!(least >= theme::ACC_CONTRAST, "{about}: {least}");
                }
            }
        }
    }

    /// The plate on its way to another cell: the words are dark over it and
    /// light beside it, never the other way.
    #[test]
    fn words_are_read_while_the_plate_passes() {
        let blue = theme::ACCENTS[13].1;
        let mut stage = Stage::new(blue, false);
        let labels = ["Without loss", "Precise", "To a size"];
        let tabs = labels.map(|label| Tab::new(label, ""));
        let (mut from, mut between) = (0, 0);
        for k in 0..60 {
            if k == 2 {
                from = 2;
            }
            anim::set_gate(&stage.ctx, anim::Gate::of(true, true, false));
            let mut add = |ui: &mut Ui| segmented_tabs(ui, &mut from, &tabs, Some(360.0)).rect;
            let (_, inks) = stage.pass(0.01, Vec::new(), &mut add);
            let plate = inks
                .iter()
                .find(|i| !i.text && i.color == theme::rgb(blue))
                .expect("the plate")
                .rect;
            let mut words = 0;
            for w in inks.iter().filter(|i| i.text) {
                let seen = w.rect.intersect(w.clip);
                if !seen.is_positive() {
                    continue;
                }
                words += 1;
                if w.color == theme::ON_ACC {
                    assert!(seen.left() >= plate.left() - 0.6, "{k}: {seen} {plate}");
                    assert!(seen.right() <= plate.right() + 0.6, "{k}: {seen} {plate}");
                } else {
                    assert!(w.color == MUTED || w.color == TEXT, "{:?}", w.color);
                    let both = seen.intersect(plate);
                    assert!(both.width() <= 0.6, "{k}: {seen} {plate}");
                }
            }
            between += usize::from(words > 3);
        }
        assert!(between > 2, "cut by the plate in {between} frames");
    }

    #[test]
    fn the_words_over_a_running_bar_are_read() {
        for accent in accents() {
            let shown = theme::readable(theme::rgb(accent));
            let mut stage = Stage::new(accent, false);
            let mut add = |ui: &mut Ui| {
                let size = vec2(300.0, 40.0);
                let at = Rect::from_min_size(ui.cursor().min, size);
                progress_button(ui, "Exporting 50 %", 0.5, size, true);
                at
            };
            let mut last = Vec::new();
            for _ in 0..8 {
                last = stage.pass(1.0, Vec::new(), &mut add).1;
            }
            // Each fill, then what is written in its part.
            let mut fill = None;
            let (mut on_accent, mut on_dark) = (0, 0);
            for i in &last {
                if i.rect.width() > 250.0 && !i.text {
                    fill = Some(i.color);
                } else if let Some(under) = fill.filter(|_| i.text) {
                    let read = theme::contrast(i.color, under);
                    if under == shown {
                        assert!(read >= theme::ACC_CONTRAST, "{accent}: {read}");
                        on_accent += 1;
                    } else if under == theme::BAR_BG {
                        assert!(read >= theme::ACC_CONTRAST, "{accent}: {read}");
                        on_dark += 1;
                    }
                }
            }
            assert_eq!((on_accent, on_dark), (1, 1), "{accent}");
        }
    }

    /// Everything of the list, in the accent or white as before.
    #[test]
    fn the_main_controls_are_in_the_accent_or_white() {
        fn volume_line(ui: &mut Ui) -> Rect {
            use framecut_core::gain::Unit;
            volume(ui, "v", &mut 0.5, 200.0, false, Unit::Db, None, false).rect
        }
        fn speed_line(ui: &mut Ui) -> Rect {
            speed(ui, &mut 2.0, 260.0, 32.0, true, None).rect
        }
        fn chosen(ui: &mut Ui) -> Rect {
            radio(ui, true, "").rect
        }
        fn bar(ui: &mut Ui) -> Rect {
            progress_bar(ui, Some(0.5), 200.0).rect
        }
        fn running(ui: &mut Ui) -> Rect {
            progress_bar(ui, None, 200.0).rect
        }
        fn share(ui: &mut Ui) -> Rect {
            share_bar(ui, 0.5, 200.0);
            ui.min_rect()
        }
        let blue = theme::ACCENTS[13].1;
        let accent = theme::rgb(blue);
        type Case = (&'static str, fn(&mut Ui) -> Rect, &'static [Color32]);
        // What is drawn in the accent, and its colours without it.
        let cases: [Case; 11] = [
            ("button", save, &[TEXT]),
            ("play", play, &[TEXT]),
            ("checkbox", ticked, &[TEXT]),
            ("switch", switched_on, &[TEXT]),
            ("radio", chosen, &[TEXT]),
            ("tabs", tabs, &[theme::CONTROL]),
            ("volume", volume_line, &[theme::FILL, TEXT]),
            ("speed", speed_line, &[theme::FILL, TEXT]),
            ("bar", bar, &[TEXT]),
            ("running", running, &[TEXT]),
            ("share", share, &[TEXT]),
        ];
        for (name, add, white) in cases {
            let fills = |timeline_only: bool| -> Vec<Color32> {
                let (_, inks) = Stage::new(blue, timeline_only).shot(State::Idle, add);
                inks.iter().filter(|i| !i.text).map(|i| i.color).collect()
            };
            let (with, without) = (fills(false), fills(true));
            assert!(with.contains(&accent), "{name}: {with:?}");
            assert!(!without.contains(&accent), "{name}: {without:?}");
            assert_eq!(with.len(), without.len(), "{name}");
            // The same shapes, in the same places of the list.
            for (a, b) in with.iter().zip(&without) {
                if *a == accent {
                    assert!(white.contains(b), "{name}: {b:?}");
                } else {
                    assert_eq!(a, b, "{name}");
                }
            }
        }
        // What is off, and the buttons that are not the main one, have none.
        fn quiet(ui: &mut Ui) -> Rect {
            checkbox(ui, &mut false, "off", TEXT);
            radio(ui, false, "off");
            toggle(ui, &mut false, "off");
            button(ui, "quiet");
            secondary_button(ui, "second");
            link(ui, "a link");
            transport_button(ui, Icon::NextFrame, 32.0, false, "");
            ui.min_rect()
        }
        for state in STATES {
            let (_, inks) = Stage::new(blue, false).shot(state, quiet);
            let look = Main::of(accent);
            let of_it = [look.fill, look.hover, look.pressed];
            assert!(inks.iter().all(|i| !of_it.contains(&i.color)), "{state:?}");
        }
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;
    use eframe::egui::{Shape, epaint::ClippedShape};

    /// Each text drawn and the box its letters cover on screen (not the
    /// line's box, which has room for accents and descenders).
    fn ink(shapes: &[ClippedShape]) -> Vec<(String, Rect)> {
        fn walk(s: &Shape, out: &mut Vec<(String, Rect)>) {
            match s {
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                Shape::Text(t) => {
                    let mut r = Rect::NOTHING;
                    for row in &t.galley.rows {
                        for g in row.row.glyphs.iter().filter(|g| g.uv_rect.size.y > 0.0) {
                            let min =
                                t.pos + row.pos.to_vec2() + g.pos.to_vec2() + g.uv_rect.offset;
                            r = r.union(Rect::from_min_size(min, g.uv_rect.size));
                        }
                    }
                    if r.is_positive() {
                        out.push((t.galley.text().to_string(), r));
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// Draws `add` for a few frames at `scale` and gives the field's place
    /// and the texts drawn.
    fn draw(scale: f32, add: impl Fn(&mut Ui) -> Response) -> (Rect, Vec<(String, Rect)>) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx.set_pixels_per_point(scale);
        let mut field = Rect::NOTHING;
        let mut texts = Vec::new();
        for k in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(f64::from(k)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // Off the pixel grid on purpose.
                ui.add_space(20.3);
                field = add(ui).rect;
            });
            out.textures_delta.clear();
            texts = ink(&out.shapes);
        }
        (field, texts)
    }

    // «Поиск», «Поиск настроек», «МБ»: capitals and lower case without tails.
    const POISK: &str = "\u{41f}\u{43e}\u{438}\u{441}\u{43a}";
    const MB: &str = "\u{41c}\u{411}";

    #[test]
    fn text_hint_and_key_sit_on_the_field_middle_line() {
        for scale in [1.0, 1.5, 2.0] {
            for (typed, hint) in [("", "Search"), ("", POISK), ("Search", "x"), (POISK, "x")] {
                let (field, texts) = draw(scale, |ui| {
                    let mut s = typed.to_string();
                    search_field(ui, &mut s, hint, "Ctrl+F", 300.0, false)
                });
                assert!(
                    (field.height() - theme::FIELD_H).abs() < 0.01,
                    "{}",
                    field.height()
                );
                let middle = field.center().y;
                let mut seen = 0;
                for (text, r) in &texts {
                    let off = r.center().y - middle;
                    assert!(
                        off.abs() <= 1.0,
                        "{scale}x: {text:?} is {off:+.2} from the middle"
                    );
                    seen += 1;
                }
                // The text or its hint, and «Ctrl+F» while empty.
                assert_eq!(seen, if typed.is_empty() { 2 } else { 1 }, "{texts:?}");
            }
        }
    }

    #[test]
    fn a_number_and_its_unit_sit_on_the_middle_line_too() {
        for scale in [1.0, 1.5] {
            let (field, texts) = draw(scale, |ui| {
                let mut v = 25.0;
                let n = Number {
                    min: 0.1,
                    max: 100.0,
                    decimals: 1,
                    step: 1.0,
                    suffix: MB,
                };
                number_field(ui, "n", &mut v, 110.0, n)
            });
            let middle = field.center().y;
            assert_eq!(texts.len(), 2, "{texts:?}");
            for (text, r) in &texts {
                assert!(
                    (r.center().y - middle).abs() <= 1.0,
                    "{scale}x: {text:?} at {:.2}, middle {middle:.2}",
                    r.center().y
                );
            }
        }
    }

    #[test]
    fn a_field_keeps_its_height_whatever_is_in_it() {
        for typed in [
            "",
            "a",
            POISK,
            "Search settings and more text than fits in the field at all",
        ] {
            let (field, _) = draw(1.0, |ui| {
                let mut s = typed.to_string();
                text_field(
                    ui,
                    &mut s,
                    200.0,
                    Field {
                        hint: POISK,
                        ..Field::default()
                    },
                )
            });
            assert!(
                (field.height() - theme::FIELD_H).abs() < 0.01,
                "{typed:?}: {}",
                field.height()
            );
        }
    }

    #[test]
    fn numbers_are_read_with_either_separator() {
        assert_eq!(parse_number("2,5"), Some(2.5));
        assert_eq!(parse_number(" 2.5 "), Some(2.5));
        assert_eq!(parse_number("1\u{a0}000"), Some(1000.0));
        assert_eq!(parse_number("12"), Some(12.0));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("inf"), None);
        assert_eq!(round_to(29.9705, 3), 29.971);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_bar_moves_by_less_than_a_pixel() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            // 300 pixels wide, on whole pixels.
            let r = Rect::from_min_size(pos2(20.0 / ppp, 8.0), vec2(300.0 / ppp, 40.0));
            let mut before = 0.0;
            for k in 0..=3000 {
                let share = k as f32 / 3000.0;
                let parts = fill_parts(r, share, ppp);
                // Side by side over the whole bar, cut at whole pixels.
                assert_eq!(parts[0].0.left(), r.left());
                assert!((parts.last().unwrap().0.right() - r.right()).abs() < 1e-3);
                for w in parts.windows(2) {
                    assert_eq!(w[0].0.right(), w[1].0.left());
                    let px = w[1].0.left() * ppp;
                    assert!((px - px.round()).abs() < 1e-2, "{px} at {share}");
                }
                // What is filled, in pixels: exactly the share, a tenth of a
                // pixel more each time.
                let filled: f32 = parts.iter().map(|(p, done)| p.width() * ppp * done).sum();
                assert!((filled - 300.0 * share).abs() < 0.02, "{filled} at {share}");
                assert!(filled >= before - 0.01 && filled - before < 0.15);
                before = filled;
            }
        }
    }

    #[test]
    fn a_field_keeps_what_is_typed_or_puts_back_the_value_before() {
        let fit = |v: f64| v.clamp(0.1, 200.0);
        // Enter or a press elsewhere: what is typed, in range.
        assert_eq!(
            leave_value("2,5", 1.0, 1.0, Leave::Keep, parse_number, fit),
            2.5
        );
        assert_eq!(
            leave_value("900", 1.0, 1.0, Leave::Keep, parse_number, fit),
            200.0
        );
        // Something unreadable: the last good value, never an error left behind.
        assert_eq!(
            leave_value("2,5x", 3.0, 1.0, Leave::Keep, parse_number, fit),
            3.0
        );
        assert_eq!(
            leave_value("", 3.0, 1.0, Leave::Keep, parse_number, fit),
            3.0
        );
        // Esc: the value before the typing, whatever was taken meanwhile.
        assert_eq!(
            leave_value("7", 7.0, 1.0, Leave::Revert, parse_number, fit),
            1.0
        );
        // Any kind of value: a volume typed in decibels.
        use framecut_core::gain::{Unit, parse};
        let v = leave_value(
            "-6 дБ",
            1.0f32,
            1.0,
            Leave::Keep,
            |t| parse(t, Unit::Db),
            |g| g,
        );
        assert!((v - 0.501).abs() < 1e-3);
        let v = leave_value(
            "тихо",
            0.8f32,
            1.0,
            Leave::Keep,
            |t| parse(t, Unit::Db),
            |g| g,
        );
        assert_eq!(v, 0.8);
    }
}
