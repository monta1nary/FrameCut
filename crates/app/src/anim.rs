//! Short cosmetic transitions of the interface, all through here: a colour
//! that runs across on hover, a value that glides to its new place, a window
//! that fades in rising a little and fades out, a block that grows open.
//!
//! What may move is decided once per frame ([`set_gate`]): nothing with the
//! setting off, after slow frames, or while the window is not in front; and
//! nothing in lists, tabs and buttons while a video plays or a file is being
//! encoded. Then every transition is instant. The player and whatever is
//! dragged never go through here: they always follow at once. The timeline's
//! view glides only when a setting says so ([`Glide`]).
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

/// An export's or a job's progress redraws a window that is not in front at
/// most this often.
pub const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// And a minimized one, where only the taskbar button shows it.
const HIDDEN_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// Called by the thread of an export or a job when it has got further: the
/// window in front takes it up with its next frame, another one with the
/// next of its rare ones.
pub fn progress_came(ctx: &Context) {
    ctx.request_repaint_after(progress_step(ctx));
}

fn progress_step(ctx: &Context) -> std::time::Duration {
    if unseen(ctx) {
        HIDDEN_EVERY
    } else if ctx.input(|i| i.focused) {
        frame_interval(ctx)
    } else {
        PROGRESS_EVERY
    }
}

/// The next frame of a bar that is moving; none while nobody sees it.
pub fn next_of_progress(ctx: &Context) {
    if !unseen(ctx) {
        ctx.request_repaint_after(progress_step(ctx));
    }
}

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

    /// Heads for `target` from wherever it is now.
    fn retarget(self, target: f32, now: f64, secs: f32) -> Self {
        if target == self.to && secs > 0.0 {
            return self;
        }
        let (here, _) = self.at(now);
        if secs <= 0.0 {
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
    let secs = secs(ctx, kind, ms);
    let now = ctx.input(|i| i.time);
    let id = id.with("glide");
    let motion = ctx
        .data(|d| d.get_temp::<Motion>(id))
        .unwrap_or_else(|| Motion::still(target, now));
    let motion = motion.retarget(target, now, secs);
    let (here, moving) = motion.at(now);
    ctx.data_mut(|d| d.insert_temp(id, motion));
    if moving {
        ctx.request_repaint();
    }
    here
}

/// Two numbers that go together (the timeline's start and length) on their
/// way to a target: in step with each other, so that whatever is the same in
/// between at both ends stays the same all the way. Kept by its owner, not in
/// egui's memory: its owner moves it once a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    here: [f64; 2],
    from: [f64; 2],
    to: [f64; 2],
    /// Not set until the first frame of the way.
    since: Option<f64>,
}

impl Glide {
    pub fn still(at: [f64; 2]) -> Self {
        Self {
            here: at,
            from: at,
            to: at,
            since: None,
        }
    }

    /// Where it is.
    pub fn now(&self) -> [f64; 2] {
        self.here
    }

    /// Where it will be.
    pub fn target(&self) -> [f64; 2] {
        self.to
    }

    /// There at once.
    pub fn jump(&mut self, to: [f64; 2]) {
        *self = Self::still(to);
    }

    /// Heads for `to` from wherever it is.
    pub fn go(&mut self, to: [f64; 2]) {
        if to != self.to {
            self.from = self.here;
            self.to = to;
            self.since = None;
        }
    }

    /// Keeps it and its target within what `fit` allows.
    pub fn within(&mut self, fit: impl Fn([f64; 2]) -> [f64; 2]) {
        self.here = fit(self.here);
        self.from = fit(self.from);
        self.to = fit(self.to);
    }

    /// Moves it to where it is at `now` on a way of `secs` seconds; whether
    /// it moves on after this frame.
    pub fn step(&mut self, now: f64, secs: f32) -> bool {
        if self.here == self.to {
            return false;
        }
        // The first frame is a step on the way already: a wheel that sends it
        // elsewhere every frame would else never let it start.
        let since = *self.since.get_or_insert(now - 1.0 / 60.0);
        let t = (now - since) / f64::from(secs);
        if secs <= 0.0 || t >= 1.0 {
            self.jump(self.to);
            return false;
        }
        let t = f64::from(theme::ease(t as f32));
        for k in 0..2 {
            self.here[k] = self.from[k] + (self.to[k] - self.from[k]) * t;
        }
        true
    }
}

/// A progress bar on its way to the last share told: straight, at one speed,
/// for a little longer than the next one takes to come, so that it neither
/// stops nor starts anew at every step. It never shows more than was told.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Flow {
    from: f32,
    to: f32,
    start: f64,
    secs: f32,
    /// Seconds between the last shares told, the latest first.
    gaps: [f32; 4],
}

impl Flow {
    /// How long a step takes against the time to the next one: the reserve
    /// for one that comes late.
    const RESERVE: f32 = 1.25;
    /// Before anything is known, and the least and the most a gap counts for.
    const GAP: f32 = 0.25;
    const GAP_MIN: f32 = 0.1;
    const GAP_MAX: f32 = 3.0;

    fn still(at: f32, now: f64) -> Self {
        Self {
            from: at,
            to: at,
            start: now,
            secs: 0.0,
            gaps: [Self::GAP; 4],
        }
    }

    /// Where it is at `now`, and whether it is still moving.
    fn at(&self, now: f64) -> (f32, bool) {
        let gone = (now - self.start) as f32;
        if self.from == self.to || gone >= self.secs {
            return (self.to, false);
        }
        let t = (gone / self.secs).max(0.0);
        (self.from + (self.to - self.from) * t, true)
    }

    /// `target` was told by `now`. Less than what is shown is a new run: it
    /// begins there at once.
    fn told(self, target: f32, now: f64) -> Self {
        if target == self.to {
            return self;
        }
        let (here, _) = self.at(now);
        if target < here {
            return Self::still(target, now);
        }
        let [a, b, c, _] = self.gaps;
        let gaps = [(now - self.start) as f32, a, b, c];
        Self {
            from: here,
            to: target,
            start: now,
            secs: Self::RESERVE * Self::usual(gaps),
            gaps,
        }
    }

    /// The longest of the last gaps; one alone that is far longer than the
    /// others (the work was getting ready, or stood still once) is no rule.
    fn usual(mut gaps: [f32; 4]) -> f32 {
        gaps.sort_by(|a, b| b.total_cmp(a));
        let [longest, next, ..] = gaps;
        let usual = if longest > 3.0 * next { next } else { longest };
        usual.clamp(Self::GAP_MIN, Self::GAP_MAX)
    }
}

/// A progress bar's share in dialogs: flows to `target` (see [`Flow`]) with
/// the window in front, else follows at once; a new run starts over at once.
pub fn progress(ctx: &Context, id: Id, target: f32) -> f32 {
    flow(ctx, id, target, gate(ctx).windows)
}

fn flow(ctx: &Context, id: Id, target: f32, moves: bool) -> f32 {
    let now = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    let id = id.with("flow");
    // Not drawn in the frame before: another run, or the bar is back.
    let flow = ctx
        .data(|d| d.get_temp::<(Flow, u64)>(id))
        .filter(|(_, seen)| moves && seen + 1 >= frame)
        .map_or_else(|| Flow::still(target, now), |(flow, _)| flow)
        .told(target, now);
    ctx.data_mut(|d| d.insert_temp(id, (flow, frame)));
    let (here, moving) = flow.at(now);
    if moving {
        next_of_progress(ctx);
    }
    here
}

/// How high a place is on its way to `target`: opening takes
/// [`theme::ANIM_OPEN_MS`], closing [`theme::ANIM_BACK_MS`]; the first
/// height seen is taken as it is.
pub fn grow(ctx: &Context, id: Id, target: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let id = id.with("grow");
    let (motion, was_moving) = ctx
        .data(|d| d.get_temp::<(Motion, bool)>(id))
        .unwrap_or((Motion::still(target, now), false));
    let ms = if target > motion.at(now).0 {
        theme::ANIM_OPEN_MS
    } else {
        theme::ANIM_BACK_MS
    };
    let motion = motion.retarget(target, now, secs(ctx, Kind::Card, ms));
    let (here, moving) = motion.at(now);
    ctx.data_mut(|d| d.insert_temp(id, (motion, moving)));
    // One frame more, as in [`fold`].
    if moving || was_moving {
        ctx.request_repaint();
    }
    here
}

/// The share of a running export's bar: as [`progress`], but at once with
/// Windows' own animations off too.
pub fn fill(ctx: &Context, id: Id, target: f32) -> f32 {
    flow(ctx, id, target, gate(ctx).cards)
}

/// When what a place shows came there (see [`swap`]), in egui's time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Came(f64);

impl Came {
    /// There from the start, or with nothing to move.
    pub const LONG_AGO: Self = Self(f64::NEG_INFINITY);

    /// How far something is that starts `after` milliseconds later and takes
    /// `ms`, eased. Asks for frames only on the way.
    pub fn t(self, ctx: &Context, after: f32, ms: f32) -> f32 {
        if !gate(ctx).cards {
            return 1.0;
        }
        let gone = (ctx.input(|i| i.time) - self.0) * 1000.0 - f64::from(after);
        let t = (gone / f64::from(ms)).clamp(0.0, 1.0) as f32;
        if t < 1.0 {
            ctx.request_repaint();
        }
        theme::ease(t)
    }
}

/// What a place showed in the last frame, and since when.
#[derive(Clone)]
struct Place {
    face: u64,
    came: Came,
    frame: u64,
    look: Arc<Vec<ClippedShape>>,
    at: egui::Pos2,
    /// What it showed before, fading out.
    before: Option<(Arc<Vec<ClippedShape>>, egui::Pos2)>,
}

/// One place showing different things in turn: when `face` is another than
/// in the frame before, its last look fades out in `ms` where it was (from
/// the place's top) while the new one, already taking clicks, fades in.
pub fn swap<R>(ui: &mut Ui, id: Id, face: u64, ms: f32, add: impl FnOnce(&mut Ui, Came) -> R) -> R {
    let ctx = ui.ctx().clone();
    let id = id.with("swap");
    let (layer, at) = (ui.layer_id(), ui.max_rect().min);
    let frame = ctx.cumulative_frame_nr();
    let mut place = ctx
        .data(|d| d.get_temp::<Place>(id))
        .filter(|p| p.frame + 1 >= frame)
        .unwrap_or_else(|| Place {
            face,
            came: Came::LONG_AGO,
            frame,
            look: Arc::default(),
            at,
            before: None,
        });
    if place.face != face {
        place.face = face;
        if gate(&ctx).cards {
            place.came = Came(ctx.input(|i| i.time));
            place.before = Some((place.look.clone(), place.at));
        } else {
            place.came = Came::LONG_AGO;
        }
    }
    let t = place.came.t(&ctx, 0.0, ms);
    if t >= 1.0 {
        place.before = None;
    }
    if let Some((look, was)) = &place.before {
        let shift = at - *was;
        for s in look.iter() {
            let clip = s.clip_rect.translate(shift).intersect(ui.clip_rect());
            let mut shape = s.shape.clone();
            shape.translate(shift);
            fade(&mut shape, 1.0 - t);
            ui.painter().with_clip_rect(clip).add(shape);
        }
    }
    let from = next_shape(&ctx, layer);
    let inner = ui
        .scope(|ui| {
            if t < 1.0 {
                // At 0 egui would not draw it at all.
                ui.multiply_opacity(t.max(0.01));
            }
            add(ui, place.came)
        })
        .inner;
    place.look = Arc::new(ctx.graphics(|g| {
        g.get(layer)
            .map(|l| l.all_entries().skip(from).cloned().collect())
            .unwrap_or_default()
    }));
    place.at = at;
    place.frame = frame;
    ctx.data_mut(|d| d.insert_temp(id, place));
    inner
}

fn next_shape(ctx: &Context, layer: LayerId) -> usize {
    ctx.graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0))
}

/// The `k`-th line of what came to a [`swap`]: fades in rising
/// [`theme::ANIM_RISE`], [`theme::ANIM_STEP_MS`] after the one before. It is
/// laid out, and takes clicks, where it ends up from the first frame.
pub fn rise<R>(ui: &mut Ui, came: Came, k: usize, add: impl FnOnce(&mut Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let t = came.t(&ctx, k as f32 * theme::ANIM_STEP_MS, theme::ANIM_ITEM_MS);
    if t >= 1.0 {
        return add(ui);
    }
    let layer = ui.layer_id();
    let from = next_shape(&ctx, layer);
    let inner = add(ui);
    ctx.graphics_mut(|g| {
        if let Some(list) = g.get_mut(layer) {
            for k in from..list.next_idx().0 {
                list.mutate_shape(ShapeIdx(k), |s| {
                    fade(&mut s.shape, t);
                    s.shape.translate(vec2(0.0, theme::ANIM_RISE * (1.0 - t)));
                });
            }
        }
    });
    inner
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
    let motion = motion.retarget(target, now, secs);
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
                    fold = crate::widgets::section(
                        ui,
                        "test",
                        "Test",
                        &mut open,
                        &Default::default(),
                        |_| {},
                        add,
                    );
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
    fn a_glide_keeps_its_two_numbers_in_step() {
        // start + 0.25 × length is 25 at both ends, so all the way.
        let mut g = Glide::still([0.0, 100.0]);
        assert!(!g.step(5.0, 0.12), "at rest");
        g.go([20.0, 20.0]);
        let mut last = g.now();
        let mut frames = 0;
        while g.step(5.0 + f64::from(frames) / 60.0, 0.12) {
            let now = g.now();
            assert!((now[0] + 0.25 * now[1] - 25.0).abs() < 1e-9);
            assert!(now[0] > last[0] && now[1] < last[1]);
            last = now;
            frames += 1;
        }
        assert_eq!(g.now(), [20.0, 20.0]);
        assert!((6..=8).contains(&frames), "{frames}");
        // Sent on every frame it still moves; with no time it is there at once.
        for k in 1..=5 {
            let before = g.now();
            g.go([20.0 + f64::from(k), 20.0]);
            assert!(g.step(9.0 + f64::from(k) / 60.0, 0.12));
            assert!(g.now()[0] > before[0]);
        }
        assert!(!g.step(9.1, 0.0));
        assert_eq!(g.now(), g.target());
    }

    #[test]
    fn a_motion_eases_to_its_target_and_stops() {
        let m = Motion::still(0.0, 0.0).retarget(1.0, 0.0, 0.15);
        let (start, moving) = m.at(0.0);
        assert_eq!((start, moving), (0.0, true));
        let (half, _) = m.at(0.075);
        // Ease-out: past the middle at half the time.
        assert!(half > 0.8 && half < 1.0, "{half}");
        assert_eq!(m.at(0.15), (1.0, false));
        assert_eq!(m.at(5.0), (1.0, false));
        // A new target mid-way starts from where it is, not from the start.
        let m2 = m.retarget(0.5, 0.075, 0.15);
        assert_eq!(m2.at(0.075).0, half);
        // Off: at once.
        assert_eq!(m.retarget(0.3, 0.1, 0.0).at(0.1), (0.3, false));
        // The same target again does not restart the run.
        assert_eq!(m.retarget(1.0, 0.1, 0.15), m);
    }

    /// A bar drawn 60 times a second and told a share, one of `told`, every
    /// time its gap is over: what is told and shown in each frame.
    fn run(told: &[(f64, f32)]) -> Vec<(f32, f32)> {
        let mut flow = Flow::still(0.0, 0.0);
        let mut frames = Vec::new();
        let (mut now, mut next, mut target) = (0.0, 0.0, 0.0);
        for &(gap, share) in told {
            next += gap;
            while now < next {
                flow = flow.told(target, now);
                frames.push((target, flow.at(now).0));
                now += 1.0 / 60.0;
            }
            target = share;
        }
        frames
    }

    #[test]
    fn a_progress_bar_flows_at_one_speed_between_its_updates() {
        // As often as ffmpeg tells, slower, and hardly ever; never on the
        // dot, and not as far each time either.
        for every in [0.2, 0.5, 2.0] {
            let told: Vec<(f64, f32)> = (1..=60)
                .map(|k| {
                    let late = [0.0, 0.08, -0.06, 0.04][k % 4];
                    (every * (1.0 + late), k as f32 / 60.0)
                })
                .collect();
            let frames = run(&told);
            // Never ahead of the work, never back.
            assert!(frames.iter().all(|(told, shown)| *shown <= told + 1e-6));
            assert!(frames.windows(2).all(|w| w[1].1 >= w[0].1));
            // Once the pace is known: always moving, about as fast.
            let from = (every * 60.0 * 8.0) as usize;
            let mean = 1.0 / 60.0 / (every * 60.0) as f32;
            for w in frames[from..].windows(2) {
                let step = w[1].1 - w[0].1;
                assert!(
                    step > 0.7 * mean && step < 1.4 * mean,
                    "every {every}: {step} of {mean}"
                );
            }
            // Behind by no more than two updates.
            let behind = frames.iter().map(|(told, shown)| told - shown);
            assert!(behind.fold(0.0, f32::max) < 2.2 / 60.0);
        }
    }

    #[test]
    fn a_long_wait_before_the_work_does_not_slow_its_bar() {
        // 5 s of getting ready, then an update every 0.2 s.
        let mut told = vec![(5.0, 0.01)];
        told.extend((2..=20).map(|k| (0.2, k as f32 / 100.0)));
        let frames = run(&told);
        let last = frames.last().unwrap();
        assert!(last.0 - last.1 < 0.022, "{last:?}");
    }

    #[test]
    fn a_new_run_of_a_bar_starts_over_at_once() {
        let mut flow = Flow::still(0.0, 0.0);
        for k in 1..=9 {
            flow = flow.told(k as f32 / 10.0, f64::from(k) * 0.2);
        }
        assert!(flow.at(1.85).1);
        let new = flow.told(0.0, 1.85);
        assert_eq!(new.at(1.85), (0.0, false));
        assert_eq!(new, Flow::still(0.0, 1.85));
        // A share a little under the last one but over what is shown: on.
        let shown = flow.at(1.85).0;
        let less = flow.told(0.89, 1.85);
        assert!(shown < 0.89 && less.at(1.85) == (shown, true));
    }

    /// Frames asked for by a bar in a window: `(shown, how soon the next)`.
    fn bar(gate: Gate, focused: bool, minimized: bool, shares: &[f32]) -> Vec<(f32, f64)> {
        let ctx = Context::default();
        let mut seen = Vec::new();
        for (k, share) in shares.iter().enumerate() {
            let mut input = egui::RawInput {
                time: Some(k as f64 / 60.0),
                focused,
                ..Default::default()
            };
            let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            window.minimized = Some(minimized);
            let mut shown = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                set_gate(ui.ctx(), gate);
                shown = fill(ui.ctx(), Id::unique("bar"), *share);
            });
            out.textures_delta.clear();
            let next = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            seen.push((shown, next.as_secs_f64()));
        }
        // egui itself draws a few frames when it starts.
        seen.split_off(5)
    }

    #[test]
    fn progress_wakes_a_window_as_often_as_it_is_seen() {
        let every = |focused: bool, minimized: bool| {
            let ctx = Context::default();
            let mut input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            window.minimized = Some(minimized);
            let mut step = std::time::Duration::ZERO;
            let mut out = ctx.run_ui(input, |ui| step = progress_step(ui.ctx()));
            out.textures_delta.clear();
            step.as_millis()
        };
        assert_eq!(every(true, false), 16);
        assert_eq!(every(false, false), 250);
        assert_eq!(every(false, true), 500);
        assert_eq!(every(true, true), 500);
    }

    #[test]
    fn a_bar_asks_for_frames_only_while_it_moves_and_is_seen() {
        let on = Gate::of(true, true, true);
        let never = std::time::Duration::MAX.as_secs_f64();
        let mut shares = vec![0.0; 10];
        shares.extend([0.5; 40]);
        let seen = bar(on, true, false, &shares);
        assert!(seen[..5].iter().all(|f| *f == (0.0, never)), "{seen:?}");
        // 60 a second (egui takes off the time a frame needs) for 0.31 s.
        let moving = &seen[5..5 + 18];
        assert!(
            moving.iter().all(|f| f.0 < 0.5 && f.1 <= 1.0 / 60.0 + 1e-6),
            "{moving:?}"
        );
        assert!(moving.windows(2).all(|w| w[1].0 > w[0].0), "{moving:?}");
        assert!(seen[25..].iter().all(|f| *f == (0.5, never)), "{seen:?}");
        // Not in front, or with animations off: there at once, no frames.
        // Minimized: none either, whatever may move.
        let still = bar(Gate::default(), false, false, &shares);
        assert!(still[5..].iter().all(|f| *f == (0.5, never)), "{still:?}");
        let hidden = bar(on, true, true, &shares);
        assert!(hidden.iter().all(|f| f.1 == never), "{hidden:?}");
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
