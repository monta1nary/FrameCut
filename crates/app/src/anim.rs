//! Short cosmetic transitions of the interface, all through here: a colour
//! that runs across on hover, a value that glides to its new place, a window
//! that fades in rising a little and fades out, a block that grows open.
//!
//! What may move is decided once per frame ([`set_gate`]): nothing with the
//! setting off, after slow frames, or while the window is not in front; and
//! nothing in lists, tabs and buttons while a video plays or a file is being
//! encoded. Then every transition is instant. The player, the timeline, its
//! handles and dragging never go through here: they always follow at once.
//!
//! State is kept by the widget's id in egui's memory, never re-created per
//! frame. A running transition asks for the next frame; once it is over
//! nothing asks, and the program sleeps again. No threads, no timers.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, Id, LayerId, Order, Rect, Sense, Ui, UiBuilder, epaint::ClippedShape,
    layers::ShapeIdx, pos2, vec2,
};
use eframe::emath::TSTransform;

use crate::theme;

/// What may move this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    /// Hover, tabs, rows, thumbnails, opening blocks: not while playing or encoding.
    pub ui: bool,
    /// Windows, dialogs, notices and progress bars.
    pub windows: bool,
    /// The cards of the export panel, also while playing or encoding: they
    /// move once, on a click. Also off when Windows' own animations are.
    pub cards: bool,
}

impl Gate {
    /// `enabled`: the setting is on and frames are quick. `focused`: the
    /// window is in front and not minimized. `busy`: a video plays or a file
    /// is being encoded.
    pub fn of(enabled: bool, focused: bool, busy: bool) -> Self {
        let windows = enabled && focused;
        Self {
            ui: windows && !busy,
            windows,
            cards: windows,
        }
    }
}

/// Which gate a transition goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ui,
    Window,
    Card,
}

fn gate_id() -> Id {
    Id::unique("anim-gate")
}

/// Set at the start of each frame, before anything is drawn.
pub fn set_gate(ctx: &Context, gate: Gate) {
    ctx.data_mut(|d| d.insert_temp(gate_id(), gate));
}

/// What was set for this frame; nothing moves if nothing was set.
pub fn gate(ctx: &Context) -> Gate {
    ctx.data(|d| d.get_temp(gate_id())).unwrap_or_default()
}

/// `ms` in seconds, or 0 (at once) when this kind may not move now.
pub fn secs(ctx: &Context, kind: Kind, ms: f32) -> f32 {
    let g = gate(ctx);
    let on = match kind {
        Kind::Ui => g.ui,
        Kind::Window => g.windows,
        Kind::Card => g.cards,
    };
    if on { ms / 1000.0 } else { 0.0 }
}

/// 0 → 1 while `on` becomes true, back to 0 when it becomes false, over `ms`
/// with the ease-out curve. The first time an id is seen it is already there.
pub fn toggle(ctx: &Context, id: Id, on: bool, ms: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, secs(ctx, Kind::Ui, ms), theme::ease)
}

/// Frames of something that moves (playback, a running bar): at most 60 a
/// second, 30 while the window is not in front.
pub fn frame_interval(ctx: &Context) -> std::time::Duration {
    let focused = ctx.input(|i| i.focused);
    std::time::Duration::from_secs_f64(if focused { 1.0 / 60.0 } else { 1.0 / 30.0 })
}

/// An export's or a job's progress redraws the window at most this often.
pub const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// Whether the window is minimized or hidden: nothing drawn is seen.
pub fn unseen(ctx: &Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        v.minimized == Some(true) || v.occluded == Some(true)
    })
}

/// Anything that is only clicked (a button, a row, a tab, a link) shows the
/// hand under the mouse, also where the widget did not set it itself. Fields,
/// sliders and the timeline set their own cursors and are left as they are.
pub fn pointer_on_clickables(ctx: &Context) {
    if ctx.output(|o| o.cursor_icon) != egui::CursorIcon::Default || ctx.dragged_id().is_some() {
        return;
    }
    let hovered = ctx.interaction_snapshot(|s| s.hovered.clone());
    let clickable = hovered.into_iter().any(|id| {
        ctx.read_response(id)
            .is_some_and(|r| r.enabled() && r.sense.senses_click() && !r.sense.senses_drag())
    });
    if clickable {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// How much a widget looks hovered: 1 under the mouse, else 0, at once (no
/// fade: one plain hover for buttons, rows and tabs).
pub fn hover(_ctx: &Context, _id: Id, hovered: bool) -> f32 {
    if hovered { 1.0 } else { 0.0 }
}

/// `a` at 0, `b` at 1.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        a.lerp_to_gamma(b, t)
    }
}

/// A value on its way from `from` to `to`, started at `start` for `secs`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    from: f32,
    to: f32,
    start: f64,
    secs: f32,
}

impl Motion {
    fn still(at: f32, now: f64) -> Self {
        Self {
            from: at,
            to: at,
            start: now,
            secs: 0.0,
        }
    }

    /// Where it is at `now`, and whether it is still moving.
    fn at(&self, now: f64) -> (f32, bool) {
        if self.secs <= 0.0 || self.from == self.to {
            return (self.to, false);
        }
        let t = ((now - self.start) as f32 / self.secs).clamp(0.0, 1.0);
        (self.from + (self.to - self.from) * theme::ease(t), t < 1.0)
    }

    /// Heads for `target` from wherever it is now. `snap_back`: a value that
    /// goes down jumps there (a new run of a progress bar).
    fn retarget(self, target: f32, now: f64, secs: f32, snap_back: bool) -> Self {
        if target == self.to && secs > 0.0 {
            return self;
        }
        let (here, _) = self.at(now);
        if secs <= 0.0 || (snap_back && target < here) {
            Self::still(target, now)
        } else {
            Self {
                from: here,
                to: target,
                start: now,
                secs,
            }
        }
    }
}

/// A value that glides to each new `target` in `ms` (ease-out) instead of
/// jumping; the first value seen is taken as it is.
pub fn value(ctx: &Context, id: Id, target: f32, ms: f32, kind: Kind) -> f32 {
    glide(ctx, id, target, secs(ctx, kind, ms), false, None)
}

/// A progress bar's share: follows `target` at most
/// [`theme::ANIM_PROGRESS_MS`] behind, drops back at once when a new run
/// starts, and asks for frames at 30 a second while it moves.
pub fn progress(ctx: &Context, id: Id, target: f32) -> f32 {
    let secs = secs(ctx, Kind::Window, theme::ANIM_PROGRESS_MS);
    // Smooth while the window is in front; behind a game, steps 4 a second.
    let step = if ctx.input(|i| i.focused) {
        std::time::Duration::from_millis(33)
    } else {
        PROGRESS_EVERY
    };
    glide(ctx, id, target, secs, true, Some(step))
}

fn glide(
    ctx: &Context,
    id: Id,
    target: f32,
    secs: f32,
    snap_back: bool,
    step: Option<std::time::Duration>,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let id = id.with("glide");
    let motion = ctx
        .data(|d| d.get_temp::<Motion>(id))
        .unwrap_or_else(|| Motion::still(target, now));
    let motion = motion.retarget(target, now, secs, snap_back);
    let (here, moving) = motion.at(now);
    ctx.data_mut(|d| d.insert_temp(id, motion));
    if moving {
        match step {
            Some(after) => ctx.request_repaint_after(after),
            None => ctx.request_repaint(),
        }
    }
    here
}

/// How far a card is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fold {
    /// 0 folded, 1 open, already eased.
    pub t: f32,
    /// On its way, the frame of the click included.
    pub moving: bool,
}

impl Fold {
    /// What shows only while the card is folded.
    pub fn back(self) -> Self {
        Self {
            t: 1.0 - self.t,
            ..self
        }
    }
}

/// Where the card `id` is on its way to `open`. Turned round midway it goes
/// back from where it is; the first time it is seen it is already there.
pub fn fold(ctx: &Context, id: Id, open: bool) -> Fold {
    let now = ctx.input(|i| i.time);
    let id = id.with("fold");
    let target = if open { 1.0 } else { 0.0 };
    let secs = secs(ctx, Kind::Card, theme::ANIM_REVEAL_MS);
    let (motion, was_moving) = ctx
        .data(|d| d.get_temp::<(Motion, bool)>(id))
        .unwrap_or((Motion::still(target, now), false));
    let motion = motion.retarget(target, now, secs, false);
    let (t, moving) = motion.at(now);
    ctx.data_mut(|d| d.insert_temp(id, (motion, moving)));
    // One frame more than the way takes: a scroll area fits its offset to
    // the new height only on the frame after.
    if moving || was_moving {
        ctx.request_repaint();
    }
    Fold { t, moving }
}

/// The part of a card that folds, under what `ui` holds already: the spacing
/// before it and its height grow with `fold`, it fades in, and what does not
/// fit yet is cut off `bleed` under its end (the card's edge). `add` always
/// lays out at the full size, so nothing in it changes place or width on the
/// way; it is not called, and nothing in it takes the keyboard, once folded.
pub fn unfold<R>(
    ui: &mut Ui,
    salt: &str,
    fold: Fold,
    bleed: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    // The widgets below keep their ids whether this shows or not.
    if fold.t <= 0.0 && !fold.moving {
        ui.skip_ahead_auto_ids(2);
        return None;
    }
    let gap = ui.spacing().item_spacing.y;
    let room = ui.max_rect();
    let top = ui.min_rect().bottom();
    let whole = Rect::from_min_max(
        pos2(room.left(), top + gap),
        pos2(room.right(), room.bottom().max(top + gap)),
    );
    let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(whole));
    let height_id = child.scope_id().with("height");
    // On the way: as high as it was the frame before. The frame of the first
    // click on a card folded since the start only measures.
    let part = (fold.t < 1.0).then(|| {
        let full: f32 = ui.data(|d| d.get_temp(height_id)).unwrap_or(0.0);
        let ppp = ui.ctx().pixels_per_point();
        ((gap + full) * fold.t * ppp).round() / ppp
    });
    if let Some(part) = part {
        let mut clip = child.clip_rect();
        clip.max.y = clip.max.y.min(top + part + bleed);
        child.set_clip_rect(clip);
        child.multiply_opacity(fold.t);
    }
    let inner = add(&mut child);
    let full = child.min_rect().height();
    ui.data_mut(|d| d.insert_temp(height_id, full));
    let bottom = top + part.unwrap_or(gap + full);
    ui.advance_cursor_after_rect(Rect::from_min_max(
        pos2(room.left(), top),
        pos2(room.right(), bottom),
    ));
    Some(inner)
}

/// Opens or closes a block: its height runs to the content's in
/// [`theme::ANIM_REVEAL_MS`] while the content fades in, and back. `add` is
/// drawn while the block is open or on its way; `None` once it is shut.
pub fn reveal<R>(ui: &mut Ui, id: Id, open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let ctx = ui.ctx().clone();
    let t = ctx.animate_bool_with_time_and_easing(
        id.with("open"),
        open,
        secs(&ctx, Kind::Ui, theme::ANIM_REVEAL_MS),
        theme::ease,
    );
    let height_id = id.with("height");
    if t <= 0.0 {
        return None;
    }
    let full: Option<f32> = ctx.data(|d| d.get_temp(height_id));
    if t >= 1.0 || full.is_none() {
        // Open, or opening with no height known yet: draw it whole once.
        let shown = ui.scope(add);
        ctx.data_mut(|d| d.insert_temp(height_id, shown.response.rect.height()));
        if t < 1.0 {
            ctx.request_repaint();
        }
        return Some(shown.inner);
    }
    let full = full.unwrap_or_default();
    let room = ui.available_rect_before_wrap();
    let shown = Rect::from_min_size(room.min, vec2(room.width(), (full * t).round()));
    let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(
        room.min,
        vec2(room.width(), f32::INFINITY),
    )));
    child.set_clip_rect(child.clip_rect().intersect(shown));
    child.multiply_opacity(t);
    let inner = add(&mut child);
    ctx.data_mut(|d| d.insert_temp(height_id, child.min_rect().height()));
    ui.allocate_rect(shown, Sense::hover());
    Some(inner)
}

/// A window, dialog or notice drawn this frame: what it looked like (for its
/// fade-out) and since when it shows.
#[derive(Clone)]
struct Shown {
    since: f64,
    frame: u64,
    shapes: Arc<Vec<ClippedShape>>,
    closing: Option<f64>,
}

fn layers_id() -> Id {
    Id::unique("anim-layers")
}

/// Fades `shape` to `opacity`, as egui's painter does.
fn fade(shape: &mut egui::Shape, opacity: f32) {
    egui::epaint::shape_transform::adjust_colors(shape, move |c| {
        if *c != Color32::PLACEHOLDER {
            *c = c.gamma_multiply(opacity);
        }
    });
}

/// Call right after a window, dialog or notice is shown, with the layer it
/// was drawn on and a key of its own. In its first
/// [`theme::ANIM_DIALOG_MS`] it fades in and rises [`theme::ANIM_RISE`];
/// `backdrop`: its first shape covers the window behind (a dialog's
/// dimming), which darkens with it but does not move. Once it is no longer
/// drawn, [`end_frame`] fades it out. Clicks go to it from its first frame.
pub fn layer(ctx: &Context, key: Id, layer: LayerId, backdrop: bool) {
    let secs = secs(ctx, Kind::Window, theme::ANIM_DIALOG_MS);
    let mut all: HashMap<Id, Shown> = ctx.data(|d| d.get_temp(layers_id())).unwrap_or_default();
    if secs <= 0.0 {
        if all.remove(&key).is_some() {
            ctx.data_mut(|d| d.insert_temp(layers_id(), all));
        }
        return;
    }
    let now = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    // Shown the frame before (or earlier in this one): it goes on.
    let since = match all.get(&key) {
        Some(s) if s.closing.is_none() && s.frame + 1 >= frame => s.since,
        _ => now,
    };
    let shapes: Vec<ClippedShape> = ctx.graphics(|g| {
        g.get(layer)
            .map(|l| l.all_entries().cloned().collect())
            .unwrap_or_default()
    });
    let t = theme::ease(((now - since) as f32 / secs).clamp(0.0, 1.0));
    if t < 1.0 {
        ctx.graphics_mut(|g| {
            if let Some(list) = g.get_mut(layer) {
                let n = list.all_entries().len();
                for k in 0..n {
                    list.mutate_shape(ShapeIdx(k), |s| fade(&mut s.shape, t));
                }
                let rise = TSTransform::from_translation(vec2(0.0, theme::ANIM_RISE * (1.0 - t)));
                list.transform_range(ShapeIdx(usize::from(backdrop).min(n)), ShapeIdx(n), rise);
            }
        });
        ctx.request_repaint();
    }
    all.insert(
        key,
        Shown {
            since,
            frame,
            shapes: Arc::new(shapes),
            closing: None,
        },
    );
    ctx.data_mut(|d| d.insert_temp(layers_id(), all));
}

/// At the end of a frame: windows that were not drawn this frame fade out
/// from their last look in [`theme::ANIM_CLOSE_MS`], on top and taking no
/// clicks, while what was behind them works already.
pub fn end_frame(ctx: &Context) {
    let mut all: HashMap<Id, Shown> = ctx.data(|d| d.get_temp(layers_id())).unwrap_or_default();
    if all.is_empty() {
        return;
    }
    let secs = secs(ctx, Kind::Window, theme::ANIM_CLOSE_MS);
    let now = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    let mut changed = false;
    all.retain(|key, s| {
        if s.frame >= frame {
            return true;
        }
        changed = true;
        if secs <= 0.0 {
            return false;
        }
        let start = *s.closing.get_or_insert(now);
        let left = 1.0 - theme::ease(((now - start) as f32 / secs).clamp(0.0, 1.0));
        if left <= 0.0 {
            return false;
        }
        let mut painter = ctx.layer_painter(LayerId::new(Order::Foreground, key.with("closing")));
        painter.set_opacity(left);
        for shape in s.shapes.iter() {
            painter
                .with_clip_rect(shape.clip_rect)
                .add(shape.shape.clone());
        }
        ctx.request_repaint();
        true
    });
    if changed {
        ctx.data_mut(|d| d.insert_temp(layers_id(), all));
    }
}

/// Whether Windows' «Показывать анимацию в Windows» is on.
#[cfg(windows)]
pub fn system_allows() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: windows_sys::core::BOOL = 1;
    // SAFETY: the call writes one BOOL to the pointer it is given.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok == 0 || on != 0
}

#[cfg(not(windows))]
pub fn system_allows() -> bool {
    true
}

/// Frames slower than this...
pub const SLOW_FRAME: f32 = 0.020;
/// ...one after another for this long (and at least [`SLOW_COUNT`] of them)
/// turn the transitions off until the program starts again.
pub const SLOW_FOR: f64 = 3.0;
pub const SLOW_COUNT: u32 = 20;

/// Watches how long frames take while transitions may run.
#[derive(Default)]
pub struct Watch {
    streak: Option<(f64, u32)>,
    pub tripped: bool,
}

impl Watch {
    /// The last frame took `cpu` seconds at `now`; true the moment the
    /// streak of slow frames grows long enough.
    pub fn frame(&mut self, cpu: Option<f32>, now: f64) -> bool {
        if self.tripped {
            return false;
        }
        match cpu {
            Some(cpu) if cpu > SLOW_FRAME => {
                let (since, count) = self.streak.get_or_insert((now, 0));
                *count += 1;
                if now - *since >= SLOW_FOR && *count >= SLOW_COUNT {
                    self.tripped = true;
                    return true;
                }
            }
            _ => self.streak = None,
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_keeps_lists_still_while_busy() {
        assert_eq!(
            Gate::of(true, true, false),
            Gate {
                ui: true,
                windows: true,
                cards: true
            }
        );
        assert_eq!(
            Gate::of(true, true, true),
            Gate {
                ui: false,
                windows: true,
                cards: true
            }
        );
        assert_eq!(Gate::of(true, false, false), Gate::default());
        assert_eq!(Gate::of(false, true, false), Gate::default());
    }

    #[test]
    fn the_curve_starts_at_0_ends_at_1_and_only_grows() {
        assert_eq!(theme::ease(0.0), 0.0);
        assert_eq!(theme::ease(1.0), 1.0);
        let at: Vec<f32> = (0..=100).map(|k| theme::ease(k as f32 / 100.0)).collect();
        assert!(at.windows(2).all(|w| w[1] > w[0]), "{at:?}");
        // Slowing down: each step is no longer than the one before.
        assert!(at.windows(3).all(|w| w[2] - w[1] <= w[1] - w[0] + 1e-6));
        // Out of range: the ends.
        assert_eq!((theme::ease(-1.0), theme::ease(2.0)), (0.0, 1.0));
    }

    /// A card asks for frames only on its way, and is at its end at once
    /// when nothing may move.
    #[test]
    fn a_card_asks_for_frames_only_while_it_runs() {
        let run = |cards: bool| {
            let ctx = Context::default();
            let mut seen = Vec::new();
            for k in 0..40 {
                let input = egui::RawInput {
                    time: Some(k as f64 * 0.016),
                    ..Default::default()
                };
                let mut open = k < 10;
                let mut fold = Fold {
                    t: 0.0,
                    moving: false,
                };
                let mut out = ctx.run_ui(input, |ui| {
                    set_gate(
                        ui.ctx(),
                        Gate {
                            cards,
                            ..Gate::default()
                        },
                    );
                    let add = |ui: &mut Ui, w: f32| {
                        ui.allocate_space(vec2(w, 200.0));
                    };
                    fold = crate::widgets::section(ui, "test", "Test", &mut open, |_| {}, add);
                });
                out.textures_delta.clear();
                let asks = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
                    < std::time::Duration::MAX;
                seen.push((fold.t, asks));
            }
            seen
        };
        let moving = run(true);
        // egui itself draws a few frames when it starts.
        assert!(
            moving[5..10].iter().all(|&f| f == (1.0, false)),
            "{moving:?}"
        );
        assert_eq!(moving[10], (1.0, true), "the frame of the click");
        assert!(
            moving[11..20].iter().all(|f| f.0 > 0.0 && f.0 < 1.0 && f.1),
            "{moving:?}"
        );
        // The end and one frame for the scroll area; egui may add one more.
        assert!(
            moving[24..].iter().all(|&f| f == (0.0, false)),
            "{moving:?}"
        );
        let still = run(false);
        assert!(still[10..].iter().all(|&f| f == (0.0, false)), "{still:?}");
    }

    #[test]
    fn a_motion_eases_to_its_target_and_stops() {
        let m = Motion::still(0.0, 0.0).retarget(1.0, 0.0, 0.15, false);
        let (start, moving) = m.at(0.0);
        assert_eq!((start, moving), (0.0, true));
        let (half, _) = m.at(0.075);
        // Ease-out: past the middle at half the time.
        assert!(half > 0.8 && half < 1.0, "{half}");
        assert_eq!(m.at(0.15), (1.0, false));
        assert_eq!(m.at(5.0), (1.0, false));
        // A new target mid-way starts from where it is, not from the start.
        let m2 = m.retarget(0.5, 0.075, 0.15, false);
        assert_eq!(m2.at(0.075).0, half);
        // Off: at once.
        assert_eq!(m.retarget(0.3, 0.1, 0.0, false).at(0.1), (0.3, false));
        // A progress bar going back starts over at once.
        let p = Motion::still(0.9, 0.0).retarget(0.1, 0.0, 0.18, true);
        assert_eq!(p.at(0.0), (0.1, false));
        // The same target again does not restart the run.
        assert_eq!(m.retarget(1.0, 0.1, 0.15, false), m);
    }

    #[test]
    fn a_progress_bar_is_never_more_than_its_time_behind() {
        // Updates every 50 ms: at each moment the shown share is at most
        // what the work reached ANIM_PROGRESS_MS ago.
        let secs = theme::ANIM_PROGRESS_MS / 1000.0;
        let mut m = Motion::still(0.0, 0.0);
        let mut real = Vec::new();
        for k in 0..100 {
            let now = k as f64 * 0.016;
            let target = ((now / 0.05).floor() * 0.01) as f32;
            real.push((now, target));
            m = m.retarget(target, now, secs, true);
            let shown = m.at(now).0;
            let behind = real
                .iter()
                .filter(|(t, _)| now - t >= secs as f64)
                .map(|(_, v)| *v)
                .fold(0.0, f32::max);
            assert!(
                shown >= behind - 1e-4,
                "at {now}: shown {shown}, real {secs} s ago {behind}"
            );
            assert!(shown <= target + 1e-4);
        }
    }

    #[test]
    fn only_a_long_run_of_slow_frames_turns_motion_off() {
        let mut w = Watch::default();
        // Slow for 2.9 s: not yet.
        for k in 0..30 {
            assert!(!w.frame(Some(0.03), k as f64 * 0.1));
        }
        // One quick frame: the count starts over.
        assert!(!w.frame(Some(0.005), 3.0));
        let mut tripped = false;
        for k in 0..40 {
            tripped |= w.frame(Some(0.03), 3.1 + k as f64 * 0.1);
        }
        assert!(tripped && w.tripped);
        // Said once.
        assert!(!w.frame(Some(0.03), 10.0));
        // Two slow frames 3 s apart (idle in between) are not a streak.
        let mut w = Watch::default();
        assert!(!w.frame(Some(0.05), 0.0));
        assert!(!w.frame(Some(0.05), 3.5));
    }

    #[test]
    fn mixing_colours_ends_on_each_side() {
        assert_eq!(mix(theme::MUTED, theme::TEXT, 0.0), theme::MUTED);
        assert_eq!(mix(theme::MUTED, theme::TEXT, 1.0), theme::TEXT);
        let m = mix(theme::MUTED, theme::TEXT, 0.5);
        assert!(m.r() > theme::MUTED.r() && m.r() < theme::TEXT.r());
    }
}
