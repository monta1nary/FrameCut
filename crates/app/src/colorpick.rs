//! Picking any colour: a square of its shades, a bar of hues and the colour's
//! code, which can be typed or pasted.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Mesh, Pos2, Rect, Response, Sense, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};
use framecut_core::config::Rgb;
use framecut_core::i18n::t;

use crate::theme;
use crate::widgets;

/// How wide the picker is, and how high its two parts are.
pub const WIDTH: f32 = 220.0;
const SHADES_H: f32 = 140.0;
const HUES_H: f32 = 16.0;
/// The square is drawn from this many cells across and down.
const CELLS: u32 = 16;

/// What the picker keeps between frames: the hue of a grey, and the
/// saturation of black, are not in the colour itself.
#[derive(Clone)]
struct State {
    hsv: [f32; 3],
    of: Rgb,
    /// The code as it is being typed.
    text: String,
}

impl State {
    fn of(color: Rgb) -> Self {
        Self {
            hsv: theme::to_hsv(theme::rgb(color)),
            of: color,
            text: color.to_string(),
        }
    }
}

/// The picker, [`WIDTH`] wide. Whether `color` was changed.
pub fn show(ui: &mut Ui, id: egui::Id, color: &mut Rgb) -> bool {
    let before = *color;
    let mut state = ui
        .data(|d| d.get_temp::<State>(id))
        .filter(|s| s.of == *color)
        .unwrap_or_else(|| State::of(*color));
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing.y = theme::GAP_MARK;

    let [h, s, v] = &mut state.hsv;
    let mut moved = false;
    let (rect, r) = area(ui, SHADES_H, t("set.accent_shades"), CursorIcon::Crosshair);
    if let Some(at) = part(&r, rect) {
        (*s, *v) = (at.x, 1.0 - at.y);
        moved = true;
    }
    let cells = |k: u32| k as f32 / CELLS as f32;
    grid(ui, rect, CELLS, CELLS, |x, y| {
        theme::from_hsv([*h, cells(x), 1.0 - cells(y)])
    });
    let at = pos2(
        egui::lerp(rect.x_range(), *s),
        egui::lerp(rect.y_range(), 1.0 - *v),
    );
    mark(ui, at, theme::from_hsv([*h, *s, *v]));

    let (rect, r) = area(
        ui,
        HUES_H,
        t("set.accent_hue"),
        CursorIcon::ResizeHorizontal,
    );
    if let Some(at) = part(&r, rect) {
        *h = at.x;
        moved = true;
    }
    grid(ui, rect, 6, 1, |x, _| {
        theme::from_hsv([x as f32 / 6.0, 1.0, 1.0])
    });
    let at = pos2(egui::lerp(rect.x_range(), *h), rect.center().y);
    mark(ui, at, theme::from_hsv([*h, 1.0, 1.0]));
    if moved {
        let c = theme::from_hsv(state.hsv);
        *color = Rgb([c.r(), c.g(), c.b()]);
        state.of = *color;
        state.text = color.to_string();
    }

    let look = widgets::Field {
        hint: "#e9b44c",
        id: Some(id.with("code")),
        error: Rgb::parse(&state.text).is_none(),
        ..widgets::Field::default()
    };
    let field = widgets::text_field(ui, &mut state.text, WIDTH, look);
    if field.changed()
        && let Some(typed) = Rgb::parse(&state.text)
        && typed != *color
    {
        *color = typed;
        state = State {
            text: state.text,
            ..State::of(typed)
        };
    }
    if !field.has_focus() {
        state.text = color.to_string();
    }
    ui.data_mut(|d| d.insert_temp(id, state));
    *color != before
}

/// Room for a part of the picker that is pressed and dragged over.
fn area(ui: &mut Ui, h: f32, name: &str, cursor: CursorIcon) -> (Rect, Response) {
    let (rect, r) = ui.allocate_exact_size(vec2(WIDTH, h), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(egui::Role::Slider, true, name));
    (rect, r.on_hover_and_drag_cursor(cursor))
}

/// Where the mouse holds it, 0 to 1 across and down.
fn part(r: &Response, rect: Rect) -> Option<Pos2> {
    let at = r.interact_pointer_pos()?;
    Some(pos2(
        ((at.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
        ((at.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
    ))
}

/// `rect` in `nx` by `ny` cells, each corner in its colour, running into each
/// other between them.
fn grid(ui: &Ui, rect: Rect, nx: u32, ny: u32, color: impl Fn(u32, u32) -> Color32) {
    let mut mesh = Mesh::default();
    for y in 0..=ny {
        for x in 0..=nx {
            let at = vec2(x as f32 / nx as f32, y as f32 / ny as f32);
            mesh.colored_vertex(rect.min + at * rect.size(), color(x, y));
        }
    }
    let line = nx + 1;
    for y in 0..ny {
        for x in 0..nx {
            let k = y * line + x;
            mesh.add_triangle(k, k + 1, k + line);
            mesh.add_triangle(k + 1, k + line, k + line + 1);
        }
    }
    ui.painter().add(mesh);
    let round = f32::from(theme::R_INNER);
    theme::mask_corners(ui.painter(), rect, round, ui.visuals().window_fill);
}

/// The chosen place: its colour in a white ring with a dark edge.
fn mark(ui: &Ui, at: Pos2, color: Color32) {
    let p = ui.painter();
    p.circle_filled(at, 8.0, theme::SHADE);
    p.circle(at, 6.0, color, Stroke::new(2.0, Color32::WHITE));
}

/// A button that shows `color`, `size` large; the click is the caller's. Its
/// `id` is its own: egui's would change with what is drawn before it, and the
/// picker open from it would close.
pub fn button(ui: &mut Ui, id: egui::Id, size: egui::Vec2, color: Color32, name: &str) -> Response {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    let edge = if r.has_focus() || r.hovered() {
        theme::FIELD_FOCUS
    } else {
        theme::FIELD_EDGE
    };
    let p = ui.painter();
    let corners = |r: u8| CornerRadius::same(r);
    p.rect_filled(rect, corners(theme::R_BUTTON), theme::FIELD);
    p.rect_filled(rect.shrink(4.0), corners(theme::R_CHECK), color);
    p.rect_stroke(
        rect,
        corners(theme::R_BUTTON),
        Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    r
}
