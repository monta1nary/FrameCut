//! Every icon of the program, in one style: rounded corners and rounded line
//! ends (as SVG's `stroke-linejoin: round` and `stroke-linecap: round`), one
//! line width, the theme's colours. Drawn as shapes, so they are smooth at
//! any scale.
//!
//! epaint has no round joins or caps, so a line gets a dot as wide as itself
//! at each end and bend, and a filled shape gets its corners replaced by arcs.

use std::f32::consts::{PI, TAU};

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

/// Width of every line icon.
pub const STROKE: f32 = 1.7;
/// Icons in rows and on buttons.
pub const SIZE: f32 = 16.0;
/// The field of [`Icon::Loop`] and [`Icon::Keyframes`], drawn at this size.
pub const TOGGLE_SIZE: f32 = 20.0;
/// A button holding an icon is at least this big.
pub const HIT: f32 = 28.0;
/// The click area of a frame step (and any transport button but Play).
pub const STEP_HIT: f32 = 32.0;
/// Play's circle, its click area.
pub const PLAY_HIT: f32 = 40.0;
/// Between the click areas of the transport buttons.
pub const TRANSPORT_GAP: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    /// A triangle pointing right.
    Play,
    /// Two bars.
    Pause,
    /// A bar and a triangle pointing left.
    PrevFrame,
    /// A triangle pointing right and a bar.
    NextFrame,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    /// A cross: close, remove.
    Close,
    Plus,
    /// The tick of a checkbox.
    Check,
    /// A frame with two side columns: the side panels.
    Panels,
    /// A rounded triangle outline with an exclamation mark.
    Warning,
    /// A screen on its stand: the computer's folders and drives.
    Computer,
    /// A video: a rounded frame with a small play triangle, the placeholder
    /// of a thumbnail.
    Film,
    /// A gear outline with a hole: the settings.
    Gear,
    /// A circle with an «i»: about the file.
    Info,
    /// A clock face: how long something takes.
    Clock,
    /// A page with a chevron on its left: the file before this one.
    PrevFile,
    /// A page with a chevron on its right: the file after this one.
    NextFile,
    /// Two arrows chasing each other: play in a loop.
    Loop,
    /// A diamond: the keyframes.
    Keyframes,
    /// A loudspeaker with a cross: playback is silent.
    Muted,
    /// Two sheets, one over the other: copy.
    Copy,
    /// Two arrows, one each way: into another format.
    Convert,
    /// A folder with its tab.
    Folder,
    /// A pencil: another name.
    Pencil,
    /// A bin with its lid.
    Bin,
    /// An arrow up out of a tray: the export.
    Export,
    /// A small play triangle in a circle: the playback.
    Playback,
    /// A keyboard: the hotkeys.
    Keyboard,
    /// A circle with its right half filled: the looks.
    Looks,
}

// --- The transport: Play, Pause and the frame steps share one grid, in
// points at scale 1, with rounded corners and ends.

/// Play's triangle: this high and this wide, its corners rounded.
pub const PLAY_H: f32 = 18.0;
pub const PLAY_W: f32 = 16.0;
/// Play's triangle sits this far right of its box's middle: its weight is
/// in the left half, so moved over it looks centred in the circle.
pub const PLAY_SHIFT: f32 = 1.5;
/// Pause: two bars this high and wide, this far apart, rounded ends.
pub const PAUSE_H: f32 = 16.0;
pub const PAUSE_W: f32 = 4.0;
pub const PAUSE_GAP: f32 = 4.0;
/// The frame steps: the bar and the triangle's base are both exactly this
/// high, top to bottom.
pub const STEP_H: f32 = 14.0;
/// The frame step's bar (ends rounded by half its width), the gap after
/// it, the triangle.
pub const STEP_BAR_W: f32 = 2.5;
pub const STEP_GAP: f32 = 2.0;
pub const STEP_TRI_W: f32 = 10.0;
/// The corners of every transport triangle.
pub const TRI_CORNER: f32 = 1.75;

/// Where each transport icon's parts go at `center`, `scale` times their
/// size, with the icon's box on the pixel grid of `ppp` pixels per point.
#[derive(Clone, Debug, PartialEq)]
pub enum TransportShape {
    /// A filled outline (a rounded triangle).
    Outline(Vec<Pos2>),
    /// A bar with ends rounded by `radius`.
    Bar(Rect, f32),
}

/// The parts of Play, Pause, PrevFrame or NextFrame; nothing for the others.
pub fn transport_shapes(icon: Icon, center: Pos2, scale: f32, ppp: f32) -> Vec<TransportShape> {
    // The icon's box starts on a pixel: its edges do not swim.
    let snap = |v: f32| (v * ppp).round() / ppp;
    let boxed = |w: f32, h: f32, dx: f32| {
        Rect::from_min_size(
            pos2(
                snap(center.x + dx * scale - w * scale / 2.0),
                snap(center.y - h * scale / 2.0),
            ),
            vec2(w, h) * scale,
        )
    };
    match icon {
        Icon::Play => {
            let b = boxed(PLAY_W, PLAY_H, PLAY_SHIFT);
            vec![TransportShape::Outline(triangle_in(
                b,
                1.0,
                TRI_CORNER * scale,
            ))]
        }
        Icon::Pause => {
            let b = boxed(2.0 * PAUSE_W + PAUSE_GAP, PAUSE_H, 0.0);
            let w = PAUSE_W * scale;
            vec![
                TransportShape::Bar(Rect::from_min_size(b.min, vec2(w, b.height())), w / 2.0),
                TransportShape::Bar(
                    Rect::from_min_size(pos2(b.right() - w, b.top()), vec2(w, b.height())),
                    w / 2.0,
                ),
            ]
        }
        Icon::PrevFrame | Icon::NextFrame => {
            let b = boxed(STEP_BAR_W + STEP_GAP + STEP_TRI_W, STEP_H, 0.0);
            let (bar_w, tri_w) = (STEP_BAR_W * scale, STEP_TRI_W * scale);
            // |◀ and ▶|: the bar on the outer side, the same height as the triangle.
            let (bar_x, tri, dir) = if icon == Icon::NextFrame {
                (
                    b.right() - bar_w,
                    Rect::from_min_size(b.min, vec2(tri_w, b.height())),
                    1.0,
                )
            } else {
                (
                    b.left(),
                    Rect::from_min_size(pos2(b.right() - tri_w, b.top()), vec2(tri_w, b.height())),
                    -1.0,
                )
            };
            vec![
                TransportShape::Outline(triangle_in(tri, dir, TRI_CORNER * scale)),
                TransportShape::Bar(
                    Rect::from_min_size(pos2(bar_x, b.top()), vec2(bar_w, b.height())),
                    bar_w / 2.0,
                ),
            ]
        }
        _ => Vec::new(),
    }
}

/// Draws a transport icon (Play, Pause, the frame steps) at `scale` times
/// its size, centred on `center`.
pub fn paint_transport(painter: &Painter, icon: Icon, center: Pos2, scale: f32, color: Color32) {
    for shape in transport_shapes(icon, center, scale, painter.ctx().pixels_per_point()) {
        match shape {
            TransportShape::Outline(points) => {
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
            TransportShape::Bar(rect, radius) => capsule(painter, rect, radius, color),
        }
    }
}

/// A bar whose ends are half circles of `radius` (half its width): exactly
/// as high as `rect`.
fn capsule(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let (top, bottom) = (rect.top() + r, rect.bottom() - r);
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), bottom)),
        0.0,
        color,
    );
    painter.circle_filled(pos2(rect.center().x, top), r, color);
    painter.circle_filled(pos2(rect.center().x, bottom), r, color);
}

/// The outline of a triangle pointing right (`dir` 1) or left (-1) with
/// corners rounded by `radius`, filling `target` exactly: rounding takes
/// a little off each corner, so the corners are pushed out until the
/// rounded outline reaches every edge of `target`.
fn triangle_in(target: Rect, dir: f32, radius: f32) -> Vec<Pos2> {
    let corners = |b: Rect| {
        if dir > 0.0 {
            [b.left_top(), pos2(b.right(), b.center().y), b.left_bottom()]
        } else {
            [
                b.right_top(),
                pos2(b.left(), b.center().y),
                b.right_bottom(),
            ]
        }
    };
    let mut b = target;
    for _ in 0..8 {
        let ink = bounds(&rounded_points(&corners(b), radius));
        b = Rect::from_min_max(
            b.min + (target.min - ink.min),
            b.max + (target.max - ink.max),
        );
    }
    rounded_points(&corners(b), radius)
}

/// The box around `points`.
fn bounds(points: &[Pos2]) -> Rect {
    points
        .iter()
        .fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)))
}

/// [`Icon::Check`] being drawn: its first `t` (0 to 1) of the way.
pub fn paint_tick(painter: &Painter, center: Pos2, size: f32, color: Color32, t: f32) {
    if t >= 1.0 {
        return paint(painter, Icon::Check, center, size, color);
    }
    let s = size / 16.0;
    let [a, b, c] = [(-4.6, 0.2), (-1.4, 3.4), (4.8, -3.4)].map(|(x, y)| center + vec2(x, y) * s);
    let (first, second) = ((b - a).length(), (c - b).length());
    let way = (first + second) * t.max(0.0);
    let line = STROKE * s.max(0.75);
    if way <= first {
        round_line(painter, &[a, a + (b - a) * (way / first)], line, color);
    } else {
        let end = b + (c - b) * ((way - first) / second);
        round_line(painter, &[a, b, end], line, color);
    }
}

/// Draws `icon`, `size` points across, centred on `center`, in `color`.
pub fn paint(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let s = size / 16.0; // the shapes below are drawn on a 16-point grid
    let at = |x: f32, y: f32| center + vec2(x, y) * s;
    let line = STROKE * s.max(0.75);
    match icon {
        Icon::Play | Icon::Pause | Icon::PrevFrame | Icon::NextFrame => {
            paint_transport(painter, icon, center, s, color)
        }
        Icon::ChevronDown => round_line(
            painter,
            &[at(-4.0, -2.0), at(0.0, 2.0), at(4.0, -2.0)],
            line,
            color,
        ),
        Icon::ChevronUp => round_line(
            painter,
            &[at(-4.0, 2.0), at(0.0, -2.0), at(4.0, 2.0)],
            line,
            color,
        ),
        Icon::ChevronRight => round_line(
            painter,
            &[at(-2.0, -4.0), at(2.0, 0.0), at(-2.0, 4.0)],
            line,
            color,
        ),
        Icon::Close => {
            round_line(painter, &[at(-4.0, -4.0), at(4.0, 4.0)], line, color);
            round_line(painter, &[at(-4.0, 4.0), at(4.0, -4.0)], line, color);
        }
        Icon::Plus => {
            round_line(painter, &[at(0.0, -5.0), at(0.0, 5.0)], line, color);
            round_line(painter, &[at(-5.0, 0.0), at(5.0, 0.0)], line, color);
        }
        Icon::Muted => {
            let body = [
                at(-6.4, -2.0),
                at(-4.0, -2.0),
                at(-0.8, -4.8),
                at(-0.8, 4.8),
                at(-4.0, 2.0),
                at(-6.4, 2.0),
            ];
            rounded_polygon(painter, &body, 0.8 * s, color);
            round_line(painter, &[at(2.2, -2.2), at(6.6, 2.2)], line, color);
            round_line(painter, &[at(2.2, 2.2), at(6.6, -2.2)], line, color);
        }
        Icon::Check => round_line(
            painter,
            &[at(-4.6, 0.2), at(-1.4, 3.4), at(4.8, -3.4)],
            line,
            color,
        ),
        Icon::Warning => {
            let corners = [at(0.0, -6.0), at(6.6, 5.4), at(-6.6, 5.4)];
            let mut outline = rounded_points(&corners, 1.6 * s);
            outline.push(outline[0]);
            round_line(painter, &outline, line, color);
            round_line(painter, &[at(0.0, -1.8), at(0.0, 1.4)], line, color);
            painter.circle_filled(at(0.0, 3.5), line * 0.6, color);
        }
        Icon::Film => {
            let frame = Rect::from_center_size(center, vec2(14.0, 11.0) * s);
            rounded_outline(painter, frame, 2.5 * s, line, color);
            rounded_polygon(
                painter,
                &[at(-1.6, -2.4), at(2.4, 0.0), at(-1.6, 2.4)],
                0.8 * s,
                color,
            );
        }
        Icon::Computer => {
            let screen = Rect::from_center_size(at(0.0, -1.6), vec2(14.0, 9.8) * s);
            rounded_outline(painter, screen, 2.0 * s, line, color);
            round_line(painter, &[at(0.0, 3.3), at(0.0, 5.9)], line, color);
            round_line(painter, &[at(-3.2, 5.9), at(3.2, 5.9)], line, color);
        }
        Icon::Panels => {
            let frame = Rect::from_center_size(center, vec2(13.0, 11.0) * s);
            rounded_outline(painter, frame, 2.5 * s, line, color);
            for x in [-2.4, 2.4] {
                let x = frame.center().x + x * s;
                round_line(
                    painter,
                    &[pos2(x, frame.top()), pos2(x, frame.bottom())],
                    line,
                    color,
                );
            }
        }
        Icon::Gear => {
            // Eight teeth: each a step out to the rim and back.
            const TEETH: usize = 8;
            let (inner, outer) = (5.0, 7.0);
            let step = std::f32::consts::TAU / TEETH as f32;
            let mut points = Vec::with_capacity(TEETH * 4);
            for k in 0..TEETH {
                let a = k as f32 * step;
                for (r, da) in [(inner, -0.3), (outer, -0.17), (outer, 0.17), (inner, 0.3)] {
                    let (sin, cos) = (a + da * step * 1.6).sin_cos();
                    points.push(at(r * cos, r * sin));
                }
            }
            // Round joins at every tooth, like the other line icons.
            painter.add(Shape::closed_line(
                rounded_points(&points, 0.6 * s),
                Stroke::new(line, color),
            ));
            painter.circle_stroke(center, 2.2 * s, Stroke::new(line, color));
        }
        Icon::Info => {
            painter.circle_stroke(center, 6.0 * s, Stroke::new(line, color));
            round_line(painter, &[at(0.0, -0.6), at(0.0, 3.0)], line, color);
            painter.circle_filled(at(0.0, -3.0), line * 0.65, color);
        }
        Icon::Clock => {
            painter.circle_stroke(center, 6.0 * s, Stroke::new(line, color));
            round_line(
                painter,
                &[at(0.0, -3.4), at(0.0, 0.0), at(2.4, 1.6)],
                line,
                color,
            );
        }
        Icon::Copy => {
            let front = Rect::from_min_max(at(-2.3, -3.2), at(6.4, 6.8));
            rounded_outline(painter, front, 2.0 * s, line, color);
            // Of the sheet behind, what the front one leaves to be seen.
            let behind = [at(2.2, -5.95), at(-5.55, -5.95), at(-5.55, 2.4)];
            round_line(painter, &bent(&behind, 1.5 * s), line, color);
        }
        Icon::Convert => {
            for dir in [1.0, -1.0] {
                let at = |x: f32, y: f32| at(x * dir, y * dir);
                round_line(painter, &[at(-6.0, -3.3), at(6.0, -3.3)], line, color);
                let head = [at(3.4, -5.9), at(6.0, -3.3), at(3.4, -0.7)];
                round_line(painter, &head, line, color);
            }
        }
        Icon::Folder => {
            let corners = [
                at(-6.3, -5.2),
                at(-1.8, -5.2),
                at(0.2, -3.2),
                at(6.3, -3.2),
                at(6.3, 5.2),
                at(-6.3, 5.2),
            ];
            painter.add(Shape::closed_line(
                rounded_points(&corners, 1.2 * s),
                Stroke::new(line, color),
            ));
        }
        Icon::Pencil => {
            let corners = [
                at(-6.0, 6.0),
                at(-5.0, 2.2),
                at(3.4, -6.2),
                at(6.2, -3.4),
                at(-2.2, 5.0),
            ];
            painter.add(Shape::closed_line(
                rounded_points(&corners, 0.9 * s),
                Stroke::new(line, color),
            ));
            round_line(painter, &[at(1.0, -3.8), at(3.8, -1.0)], line, color);
        }
        Icon::Bin => {
            round_line(painter, &[at(-6.0, -4.0), at(6.0, -4.0)], line, color);
            let handle = [at(-2.2, -4.0), at(-2.2, -6.2), at(2.2, -6.2), at(2.2, -4.0)];
            round_line(painter, &bent(&handle, 1.0 * s), line, color);
            let body = [at(-4.5, -4.0), at(-3.9, 6.2), at(3.9, 6.2), at(4.5, -4.0)];
            round_line(painter, &bent(&body, 1.5 * s), line, color);
            round_line(painter, &[at(0.0, -1.0), at(0.0, 3.2)], line, color);
        }
        Icon::Export => {
            round_line(painter, &[at(0.0, 2.2), at(0.0, -6.2)], line, color);
            let head = [at(-3.2, -3.0), at(0.0, -6.2), at(3.2, -3.0)];
            round_line(painter, &head, line, color);
            let tray = [at(-6.0, 2.4), at(-6.0, 6.0), at(6.0, 6.0), at(6.0, 2.4)];
            round_line(painter, &bent(&tray, 1.5 * s), line, color);
        }
        Icon::Playback => {
            painter.circle_stroke(center, 6.0 * s, Stroke::new(line, color));
            let triangle = [at(-1.6, -2.7), at(2.8, 0.0), at(-1.6, 2.7)];
            rounded_polygon(painter, &triangle, 0.8 * s, color);
        }
        Icon::Keyboard => {
            let frame = Rect::from_center_size(center, vec2(14.0, 11.0) * s);
            rounded_outline(painter, frame, 2.5 * s, line, color);
            for x in [-3.3, 0.0, 3.3] {
                painter.circle_filled(at(x, -1.5), line * 0.55, color);
            }
            round_line(painter, &[at(-2.3, 1.9), at(2.3, 1.9)], line, color);
        }
        Icon::Looks => {
            painter.circle_stroke(center, 6.0 * s, Stroke::new(line, color));
            let half = (0..=16)
                .map(|k| {
                    let (sin, cos) = (k as f32 / 16.0 * std::f32::consts::PI).sin_cos();
                    at(6.0 * sin, -6.0 * cos)
                })
                .collect();
            painter.add(Shape::convex_polygon(half, color, Stroke::NONE));
        }
        Icon::Loop | Icon::Keyframes => {
            let s = size / TOGGLE_SIZE;
            let line = 1.5 * s;
            let on_field = |&(x, y): &(f32, f32)| center + vec2(x - 10.0, y - 10.0) * s;
            for path in toggle_paths(icon) {
                let path: Vec<Pos2> = path.iter().map(on_field).collect();
                // Edge by edge: a sharp bend of one line would get a mitre,
                // out of its round join.
                for edge in path.windows(2) {
                    round_line(painter, edge, line, color);
                }
            }
        }
        Icon::PrevFile | Icon::NextFile => {
            // A page 14 high with rounded corners and two lines of text, the
            // chevron beside it pointing the way; lines 1.5 wide.
            let line = 1.5 * s.max(0.75);
            let dir = if icon == Icon::PrevFile { -1.0 } else { 1.0 };
            let page = Rect::from_center_size(at(-dir * 2.5, 0.0), vec2(9.0, 14.0) * s);
            rounded_outline(painter, page, 2.0 * s, line, color);
            for y in [-1.5, 1.5] {
                let y = page.center().y + y * s;
                round_line(
                    painter,
                    &[
                        pos2(page.left() + 2.8 * s, y),
                        pos2(page.right() - 2.8 * s, y),
                    ],
                    line,
                    color,
                );
            }
            round_line(
                painter,
                &[at(dir * 4.5, -3.0), at(dir * 7.5, 0.0), at(dir * 4.5, 3.0)],
                line,
                color,
            );
        }
    }
}

/// The lines of Loop or Keyframes on their 20 × 20 field, as in SVG:
/// `M4 10V9a3 3 0 0 1 3-3h9 M13.5 3.5L16 6l-2.5 2.5 M16 10v1a3 3 0 0 1-3 3H4
/// M6.5 16.5L4 14l2.5-2.5` and `M10 4l5 6-5 6-5-6z`; nothing for the others.
fn toggle_paths(icon: Icon) -> Vec<Vec<(f32, f32)>> {
    // A quarter of a circle of 3 around `c`, clockwise from the angle `from`.
    let quarter = |c: (f32, f32), from: f32| {
        (0..=8).map(move |k| {
            let (sin, cos) = (from + PI / 2.0 * k as f32 / 8.0).sin_cos();
            (c.0 + 3.0 * cos, c.1 + 3.0 * sin)
        })
    };
    match icon {
        Icon::Loop => {
            let mut over = vec![(4.0, 10.0)];
            over.extend(quarter((7.0, 9.0), PI));
            over.push((16.0, 6.0));
            let mut under = vec![(16.0, 10.0)];
            under.extend(quarter((13.0, 11.0), 0.0));
            under.push((4.0, 14.0));
            vec![
                over,
                vec![(13.5, 3.5), (16.0, 6.0), (13.5, 8.5)],
                under,
                vec![(6.5, 16.5), (4.0, 14.0), (6.5, 11.5)],
            ]
        }
        Icon::Keyframes => vec![vec![
            (10.0, 4.0),
            (15.0, 10.0),
            (10.0, 16.0),
            (5.0, 10.0),
            (10.0, 4.0),
        ]],
        _ => Vec::new(),
    }
}

/// An arrow pointing down, `size` high, with round ends and joins, lines
/// `width` wide: the drop zone's.
pub fn arrow_down(painter: &Painter, center: Pos2, size: f32, width: f32, color: Color32) {
    let s = size / 16.0;
    let at = |x: f32, y: f32| center + vec2(x, y) * s;
    round_line(painter, &[at(0.0, -7.0), at(0.0, 6.0)], width, color);
    round_line(
        painter,
        &[at(-5.5, 0.5), at(0.0, 6.0), at(5.5, 0.5)],
        width,
        color,
    );
}

/// A line through `points` with round joins and round ends.
pub fn round_line(painter: &Painter, points: &[Pos2], width: f32, color: Color32) {
    if points.len() < 2 {
        return;
    }
    painter.add(Shape::line(points.to_vec(), Stroke::new(width, color)));
    // A dot over a see-through line would show darker: such lines (none in
    // the theme's colours) keep plain ends.
    if color.a() == 255 {
        for &p in points {
            painter.circle_filled(p, width / 2.0, color);
        }
    }
}

/// An open line through `points` whose bends start `radius` before each
/// corner and end as far after it.
fn bent(points: &[Pos2], radius: f32) -> Vec<Pos2> {
    const STEPS: usize = 6;
    let mut line = Vec::new();
    for (k, &corner) in points.iter().enumerate() {
        if k == 0 || k + 1 == points.len() {
            line.push(corner);
            continue;
        }
        let from = corner + (points[k - 1] - corner).normalized() * radius;
        let to = corner + (points[k + 1] - corner).normalized() * radius;
        for n in 0..=STEPS {
            let t = n as f32 / STEPS as f32;
            line.push(from.lerp(corner, t).lerp(corner.lerp(to, t), t));
        }
    }
    line
}

/// A filled convex polygon whose corners are arcs of `radius`.
pub fn rounded_polygon(painter: &Painter, corners: &[Pos2], radius: f32, color: Color32) {
    painter.add(Shape::convex_polygon(
        rounded_points(corners, radius),
        color,
        Stroke::NONE,
    ));
}

/// The outline of a rectangle with rounded corners, `width` wide, inside `rect`.
fn rounded_outline(painter: &Painter, rect: Rect, radius: f32, width: f32, color: Color32) {
    let r = rect.shrink(width / 2.0);
    let points = rounded_points(
        &[
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ],
        (radius - width / 2.0).max(0.5),
    );
    painter.add(Shape::closed_line(points, Stroke::new(width, color)));
}

/// The outline of a convex polygon with each corner cut by an arc of
/// `radius` (smaller where an edge is too short for it), clockwise or not.
fn rounded_points(corners: &[Pos2], radius: f32) -> Vec<Pos2> {
    let n = corners.len();
    let mut points = Vec::with_capacity(n * 8);
    for i in 0..n {
        let (prev, v, next) = (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
        let (to_prev, to_next) = (prev - v, next - v);
        let (a, b) = (to_prev.normalized(), to_next.normalized());
        let angle = a.dot(b).clamp(-1.0, 1.0).acos();
        if angle < 1e-3 || angle > PI - 1e-3 {
            points.push(v);
            continue;
        }
        let half = angle / 2.0;
        // How far from the corner the arc meets each edge: at most 45 % of
        // the shorter edge, so neighbouring arcs never cross.
        let reach = (radius / half.tan()).min(0.45 * to_prev.length().min(to_next.length()));
        let r = reach * half.tan();
        let center = v + (a + b).normalized() * (r / half.sin());
        let (from, to) = (v + a * reach, v + b * reach);
        let start = angle_of(from - center);
        let mut sweep = angle_of(to - center) - start;
        if sweep > PI {
            sweep -= TAU;
        } else if sweep < -PI {
            sweep += TAU;
        }
        let steps = 6;
        for k in 0..=steps {
            let t = start + sweep * k as f32 / steps as f32;
            points.push(center + vec2(t.cos(), t.sin()) * r);
        }
    }
    points
}

fn angle_of(v: Vec2) -> f32 {
    v.y.atan2(v.x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_corners_stay_inside_the_shape() {
        let triangle = [pos2(0.0, 0.0), pos2(16.0, 8.0), pos2(0.0, 16.0)];
        let points = rounded_points(&triangle, 2.0);
        assert_eq!(points.len(), 3 * 7);
        for p in &points {
            assert!(
                p.x >= -0.01 && p.x <= 16.01 && p.y >= -0.01 && p.y <= 16.01,
                "{p:?}"
            );
        }
        // The sharp tip is cut off: no point reaches it.
        assert!(points.iter().all(|p| p.distance(pos2(16.0, 8.0)) > 1.0));
        // Still convex: every turn goes the same way.
        let n = points.len();
        let turns: Vec<f32> = (0..n)
            .map(|i| {
                let (a, b, c) = (points[i], points[(i + 1) % n], points[(i + 2) % n]);
                (b - a).x * (c - b).y - (b - a).y * (c - b).x
            })
            .filter(|t| t.abs() > 1e-4)
            .collect();
        assert!(turns.iter().all(|t| *t > 0.0) || turns.iter().all(|t| *t < 0.0));
    }

    #[test]
    fn the_loop_and_the_keyframes_stay_on_their_field() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1) < 0.01;
        let [over, _, under, _] = &toggle_paths(Icon::Loop)[..] else {
            panic!()
        };
        // Up, round the corner, to the right; the other is it turned round.
        assert!(
            near(over[1], (4.0, 9.0)) && near(over[9], (7.0, 6.0)),
            "{over:?}"
        );
        assert!(near(under[1], (16.0, 11.0)) && near(under[9], (13.0, 14.0)));
        for (a, b) in over.iter().zip(under) {
            assert!(near(*a, (20.0 - b.0, 20.0 - b.1)), "{a:?} {b:?}");
        }
        for icon in [Icon::Loop, Icon::Keyframes] {
            let all: Vec<Pos2> = toggle_paths(icon)
                .concat()
                .iter()
                .map(|p| pos2(p.0, p.1))
                .collect();
            // In the middle of the field, the line's width inside it.
            let b = bounds(&all);
            assert!((b.center() - pos2(10.0, 10.0)).length() < 0.01, "{b:?}");
            assert!(b.min.x >= 0.75 && b.min.y >= 0.75, "{b:?}");
        }
    }

    /// The box a transport shape covers.
    fn covers(shape: &TransportShape) -> Rect {
        match shape {
            TransportShape::Outline(points) => bounds(points),
            TransportShape::Bar(rect, _) => *rect,
        }
    }

    #[test]
    fn a_frame_steps_bar_and_triangle_are_one_height() {
        for icon in [Icon::PrevFrame, Icon::NextFrame] {
            for ppp in [1.0, 1.25, 1.5, 2.0] {
                let shapes = transport_shapes(icon, pos2(100.3, 50.7), 1.0, ppp);
                let [tri, bar] = [covers(&shapes[0]), covers(&shapes[1])];
                // Both exactly STEP_H, top to bottom, on one middle line.
                assert!(
                    (tri.height() - STEP_H).abs() < 0.01,
                    "{icon:?} {ppp}: triangle {}",
                    tri.height()
                );
                assert!(
                    (bar.height() - STEP_H).abs() < 0.01,
                    "{icon:?} {ppp}: bar {}",
                    bar.height()
                );
                assert!(
                    (tri.top() - bar.top()).abs() < 0.01
                        && (tri.bottom() - bar.bottom()).abs() < 0.01
                );
                assert!((tri.width() - STEP_TRI_W).abs() < 0.01, "{}", tri.width());
                assert!((bar.width() - STEP_BAR_W).abs() < 0.01);
                // 2 between them, the bar on the outer side.
                let gap = if icon == Icon::NextFrame {
                    bar.left() - tri.right()
                } else {
                    tri.left() - bar.right()
                };
                assert!((gap - STEP_GAP).abs() < 0.01, "{icon:?}: gap {gap}");
                // The group in the middle of its button (within the pixel it is snapped to).
                let group = tri.union(bar);
                assert!(
                    (group.center().x - 100.3).abs() <= 0.5 / ppp + 0.01
                        && (group.center().y - 50.7).abs() <= 0.5 / ppp + 0.01
                );
                // Its top edge on a whole pixel.
                assert!(
                    ((group.top() * ppp) - (group.top() * ppp).round()).abs() < 0.01,
                    "{ppp}: {}",
                    group.top()
                );
            }
        }
    }

    #[test]
    fn play_is_big_and_sits_right_of_its_box_middle_pause_bars_match() {
        let c = pos2(200.0, 100.0);
        let play = covers(&transport_shapes(Icon::Play, c, 1.0, 1.0)[0]);
        assert!(
            (play.height() - PLAY_H).abs() < 0.01 && (play.width() - PLAY_W).abs() < 0.01,
            "{play:?}"
        );
        // Within the half pixel its box is snapped by.
        assert!(
            (play.center().x - c.x - PLAY_SHIFT).abs() <= 0.51
                && (play.center().y - c.y).abs() <= 0.51,
            "{play:?}"
        );
        // Its weight (the corners' mean) lands near the circle's middle.
        let TransportShape::Outline(points) = &transport_shapes(Icon::Play, c, 1.0, 1.0)[0] else {
            panic!()
        };
        let mean = points.iter().fold(vec2(0.0, 0.0), |s, p| s + p.to_vec2()) / points.len() as f32;
        assert!((mean.x - c.x).abs() < 1.5, "{}", mean.x - c.x);

        let bars: Vec<Rect> = transport_shapes(Icon::Pause, c, 1.0, 1.0)
            .iter()
            .map(covers)
            .collect();
        assert_eq!(bars.len(), 2);
        for b in &bars {
            assert_eq!((b.width(), b.height()), (PAUSE_W, PAUSE_H));
        }
        assert_eq!(bars[1].left() - bars[0].right(), PAUSE_GAP);
        // Smaller Play buttons scale the icons with them.
        let half = covers(&transport_shapes(Icon::Play, c, 0.5, 1.0)[0]);
        assert!((half.height() - PLAY_H / 2.0).abs() < 0.01);
    }

    /// The icons of the menus and of the settings' sections: each fills most
    /// of its 16 points, in the middle, and nothing of it is outside, so they
    /// look alike beside their texts.
    #[test]
    fn the_icons_beside_texts_are_of_one_size() {
        for icon in [
            Icon::Film,
            Icon::Copy,
            Icon::Convert,
            Icon::Folder,
            Icon::Pencil,
            Icon::Bin,
            Icon::Gear,
            Icon::Export,
            Icon::Playback,
            Icon::Keyboard,
            Icon::Looks,
            Icon::Info,
        ] {
            let ctx = eframe::egui::Context::default();
            let c = pos2(50.0, 50.0);
            let mut out = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
                paint(ui.painter(), icon, c, SIZE, Color32::WHITE);
            });
            out.textures_delta.clear();
            let covered = (out.shapes.iter())
                .map(|s| s.shape.visual_bounding_rect())
                .filter(|r| r.is_positive())
                .reduce(Rect::union)
                .unwrap();
            let field = Rect::from_center_size(c, Vec2::splat(SIZE));
            assert!(
                field.expand(0.1).contains_rect(covered),
                "{icon:?} {covered:?}"
            );
            assert!(covered.width() >= 12.5, "{icon:?} {covered:?}");
            assert!(covered.height() >= 10.5, "{icon:?} {covered:?}");
            assert!(
                (covered.center() - c).length() < 0.6,
                "{icon:?} {covered:?}"
            );
        }
    }

    #[test]
    fn a_radius_too_big_for_the_edges_is_made_smaller() {
        let thin = Rect::from_min_size(pos2(0.0, 0.0), vec2(2.0, 10.0));
        let points = rounded_points(
            &[
                thin.left_top(),
                thin.right_top(),
                thin.right_bottom(),
                thin.left_bottom(),
            ],
            5.0,
        );
        for p in &points {
            assert!(thin.expand(0.01).contains(*p), "{p:?}");
        }
    }
}
