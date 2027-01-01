//! The timeline: ruler, thumbnails, waveforms, playhead and the frame around
//! the cut with a handle at each end, all on one time axis, with a column of
//! track names on the left.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Mesh, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use framecut_core::config::WaveMode;
use framecut_core::export::TrackSetting;
use framecut_core::i18n::{self, t};
use framecut_core::process::lock;
use framecut_core::timefmt::{ruler_step, tick_label, timecode};
use framecut_core::tr;
use framecut_core::waveform;

use crate::anim::{self, Glide};
use crate::media::{Media, ThumbKey, ThumbStore};
use crate::theme::{self, BG, DIM, MUTED, SHADE, TEXT};
use crate::widgets;

/// How far left and right of its end of the cut (pixels) a handle can be
/// grabbed, and how far outwards once it stands outside the frame.
const HANDLE_HIT: f32 = 9.0;
const HANDLE_HIT_OUT: f32 = 12.0;
/// The handles can be grabbed this far above and below the tracks too.
const OVERHANG: f32 = 6.0;
/// The line of the frame around the cut; it lies outside the tracks above
/// and below them, and on their ends at the sides.
const FRAME: f32 = 2.0;
/// A handle is a short stick: its middle is this far from its end of the cut.
const STICK_OFF: f32 = 6.0;
/// Its width and height, and both under the mouse: it grows from one to the
/// other. Only the look: where it can be grabbed stays the same.
const STICK: (f32, f32) = (3.0, 18.0);
const STICK_ACTIVE: (f32, f32) = (4.0, 24.0);
/// A cut narrower than this has its handles outside the frame...
const HANDLES_OUT: f32 = 52.0;
/// ...until it is wider than this: between the two they stay where they are,
/// so that they do not jump back and forth about one width.
const HANDLES_IN: f32 = 60.0;
/// The thin strip of the whole file over the ruler, and how far above and
/// below it the cut on it can be taken; never narrower than this.
const STRIP: f32 = 8.0;
const STRIP_GRAB: (f32, f32) = (4.0, 8.0);
const STRIP_GRAB_W: f32 = 12.0;
/// Ruler labels are at least this far apart.
const LABEL_GAP: f64 = 80.0;
/// Ticks on the ruler: long ones with a label, short ones between them.
const MAJOR_TICK: f32 = 8.0;
const MINOR_TICK: f32 = 4.0;
/// The waveform is sampled every this many pixels.
const WAVE_STEP: f32 = 2.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Handle {
    Start,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Drag {
    #[default]
    None,
    Scrub,
    Handle(Handle),
    /// The whole cut, by its part of the strip over the ruler.
    Whole,
}

impl Drag {
    /// The cut or an end of it is dragged.
    pub fn moves_cut(self) -> bool {
        matches!(self, Drag::Handle(_) | Drag::Whole)
    }
}

#[derive(Default)]
pub struct Output {
    /// The user clicked or dragged the playhead here.
    pub seek: Option<f64>,
    pub scrubbing: bool,
    /// A handle is being dragged and its end of the cut is here; or the whole
    /// cut is, and it starts here.
    pub handle_moved: Option<f64>,
    /// A drag (playhead or handle) has just ended.
    pub drag_ended: bool,
    pub tracks_changed: bool,
    /// The waveform switch by a track's name was clicked.
    pub wave_toggled: bool,
}

/// What to draw besides the tracks.
#[derive(Clone, Copy)]
pub struct Look {
    /// The compact window's smaller rows.
    pub compact: bool,
    pub keyframes: bool,
    /// The thin "fragments" strip over the ruler (side panels open).
    pub fragments: bool,
    /// The height to fill, the tracks stretched or squeezed to it; `None`:
    /// the tracks' own heights.
    pub height: Option<f32>,
    /// Panels are being resized: draw the thumbnails there are, ask for no new ones.
    pub hold_thumbs: bool,
    /// Waveforms as they are, or each made as tall as the track allows.
    pub wave: WaveMode,
    /// Track volumes in decibels or percent.
    pub volume_unit: framecut_core::gain::Unit,
    /// The view glides to where the wheel or the playhead takes it (the
    /// setting; only while windows may move, see [`anim::Gate`]).
    pub smooth: bool,
}

/// The lowest and the natural height of the timeline with `audio` tracks.
pub fn heights(look: Look, audio: usize) -> (f32, f32) {
    let dims = Dims::new(look);
    let low = Dims {
        video_h: dims.min_video_h(),
        ..dims
    };
    (low.height(audio), dims.height(audio))
}

/// How a handle was taken: it keeps its distance to the mouse, and a press
/// alone moves nothing.
#[derive(Clone, Copy, Default)]
struct Grab {
    /// The mouse, less the end of the cut, when pressed.
    offset: f32,
    x: f32,
    view: [f64; 2],
    /// The time under the mouse and the cut, when pressed.
    time: f64,
    cut: (f64, f64),
    moved: bool,
}

pub struct Timeline {
    /// The part of the file in view: its start and its length, seconds.
    view: Glide,
    /// [`Look::smooth`] as last drawn, if it could be.
    smooth: bool,
    /// The pass the mouse was last over the tracks in.
    hovered_in: Option<u64>,
    /// The wheel's turns taken from egui ([`Self::take_wheel`]).
    wheel: Vec<egui::Event>,
    /// The cut was brought into view: the view stays there until the playhead
    /// plays into it or is moved ([`Self::follow_playing`]).
    holds_cut: bool,
    /// The button was held when the file opened, on something of the file
    /// before: it takes nothing of this one until it is let go.
    held_before: bool,
    pub drag: Drag,
    grab: Grab,
    /// The handles stand outside the frame, and how far out they are (0–1).
    handles_out: bool,
    handles: Glide,
    /// Each track's waveform as last drawn: made again only when the view,
    /// the track or what is read of the sound changes.
    waves: Vec<(WaveKey, std::sync::Arc<Mesh>)>,
    /// How wide ruler labels are at each step, for the current scale.
    label_rooms: Vec<(u64, bool, f64)>,
    rooms_ppp: f32,
    /// The clock the widths were measured for (frames or milliseconds).
    rooms_clock: framecut_core::timefmt::Clock,
    /// The times under the frame as text, for the cut they were made of.
    times: Option<((u64, u64), [String; 3])>,
}

/// What a drawn waveform depends on.
#[derive(Clone, Copy, PartialEq)]
struct WaveKey {
    view: (u64, u64),
    columns: usize,
    row: [u32; 4],
    gain: u32,
    color: Color32,
    clips: Option<u32>,
    known: u64,
}

/// Sizes of the parts.
#[derive(Clone, Copy)]
struct Dims {
    header_w: f32,
    strip_h: f32,
    ruler_h: f32,
    video_h: f32,
    audio_h: f32,
    gap: f32,
    audio_radius: u8,
    times_h: f32,
}

impl Dims {
    fn new(look: Look) -> Self {
        if look.compact {
            Self {
                header_w: COMPACT_HEADER_W,
                strip_h: 0.0,
                ruler_h: 18.0,
                video_h: 32.0,
                audio_h: 20.0,
                gap: 6.0,
                audio_radius: theme::R_INNER,
                times_h: 24.0,
            }
        } else {
            Self {
                header_w: HEADER_W,
                strip_h: if look.fragments { STRIP + 12.0 } else { 0.0 },
                ruler_h: 22.0,
                video_h: 48.0,
                audio_h: 40.0,
                gap: theme::TRACK_GAP,
                audio_radius: theme::R,
                times_h: 28.0,
            }
        }
    }

    /// From the top of the ruler to the first track: room for the handles' tops.
    fn tracks_top(&self) -> f32 {
        self.strip_h + self.ruler_h + OVERHANG + 2.0
    }

    fn tracks_height(&self, audio: usize) -> f32 {
        self.video_h + audio as f32 * (self.gap + self.audio_h)
    }

    fn height(&self, audio: usize) -> f32 {
        self.tracks_top() + self.tracks_height(audio) + OVERHANG + self.times_h
    }

    /// The picture row is never lower than this; audio rows keep their height
    /// (the name and the volume need it).
    fn min_video_h(&self) -> f32 {
        (self.video_h * 2.0 / 3.0).round()
    }

    /// Rows stretched so the whole is `height` high: the picture row up to
    /// twice its height, the rest to the audio rows. Lower than the natural
    /// height, only the picture row gives up room.
    fn fit(mut self, height: Option<f32>, audio: usize) -> Self {
        let Some(height) = height else { return self };
        let extra = height - self.height(audio);
        if extra < 0.0 {
            self.video_h = (self.video_h + extra).max(self.min_video_h()).floor();
            return self;
        }
        let rows = self.video_h + audio as f32 * self.audio_h;
        let grow = (rows + extra) / rows;
        let video = (self.video_h * grow).min(self.video_h * 2.0).floor();
        if audio > 0 {
            self.audio_h += ((extra - (video - self.video_h)) / audio as f32).floor();
        }
        self.video_h = video;
        self
    }
}

/// Darkens the part `x` of a track, keeping its rounded ends.
fn shade(painter: &egui::Painter, track: Rect, x: std::ops::RangeInclusive<f32>, radius: u8) {
    let (from, to) = (x.start().max(track.left()), x.end().min(track.right()));
    if to <= from {
        return;
    }
    let at_left = from <= track.left() + 0.5;
    let at_right = to >= track.right() - 0.5;
    let r = |on: bool| if on { radius } else { 0 };
    let corners = CornerRadius {
        nw: r(at_left),
        sw: r(at_left),
        ne: r(at_right),
        se: r(at_right),
    };
    painter.rect_filled(
        Rect::from_x_y_ranges(from..=to, track.y_range()),
        corners,
        SHADE,
    );
}

/// The waveform's outline: per column the loudest level either way, times
/// `gain`, within 0..=1, averaged with its neighbours (3 points) to smooth
/// it. `None` where the sound is not read yet.
fn wave_envelope(columns: &[Option<(f32, f32)>], gain: f32) -> Vec<Option<f32>> {
    let level: Vec<Option<f32>> = columns
        .iter()
        .map(|c| c.map(|(lo, hi)| (hi.max(-lo) * gain).clamp(0.0, 1.0)))
        .collect();
    (0..level.len())
        .map(|k| {
            level[k]?;
            let near = level[k.saturating_sub(1)..(k + 2).min(level.len())]
                .iter()
                .flatten();
            let (sum, n) = near.fold((0.0, 0), |(s, n), v| (s + v, n + 1));
            Some(sum / n as f32)
        })
        .collect()
}

/// The waveform as one filled shape mirrored around `cy`: a strip of
/// triangles for each run of columns that are read, 2 points a column.
fn wave_mesh(
    envelope: &[Option<f32>],
    left: f32,
    step: f32,
    cy: f32,
    half: f32,
    color: Color32,
) -> Mesh {
    let mut mesh = Mesh::default();
    let mut run = false;
    for (k, level) in envelope.iter().enumerate() {
        let Some(level) = level else {
            run = false;
            continue;
        };
        // Silence still shows as a hairline.
        let h = (level * half).max(0.5);
        let x = left + k as f32 * step;
        let n = mesh.vertices.len() as u32;
        if !run {
            // A run starts half a step early, so a lone column still shows.
            mesh.colored_vertex(pos2(x - step / 2.0, cy - h), color);
            mesh.colored_vertex(pos2(x - step / 2.0, cy + h), color);
            mesh.colored_vertex(pos2(x, cy - h), color);
            mesh.colored_vertex(pos2(x, cy + h), color);
            mesh.add_triangle(n, n + 1, n + 2);
            mesh.add_triangle(n + 1, n + 3, n + 2);
            run = true;
            continue;
        }
        mesh.colored_vertex(pos2(x, cy - h), color);
        mesh.colored_vertex(pos2(x, cy + h), color);
        mesh.add_triangle(n - 2, n - 1, n);
        mesh.add_triangle(n - 1, n + 1, n);
    }
    mesh
}

/// The part of the file from `start`, `span` long, within the file and not
/// closer than it can be zoomed in.
fn clamp_view([start, span]: [f64; 2], duration: f64, width: f32, frame: f64) -> [f64; 2] {
    // Zoomed in fully, a frame is about 60 pixels wide.
    let min_span = (frame * width as f64 / 60.0).max(frame * 4.0).min(duration);
    let span = span.clamp(min_span, duration);
    [start.clamp(0.0, (duration - span).max(0.0)), span]
}

/// What wheel events scroll and zoom by, all at once: as egui counts them
/// ([`egui::InputState::smooth_scroll_delta`] and `zoom_delta`), without
/// spreading them over the next frames.
fn wheel_sum(events: &[egui::Event], options: &egui::InputOptions, page: f32) -> (egui::Vec2, f32) {
    let (mut scroll, mut zoom) = (egui::Vec2::ZERO, 1.0);
    for event in events {
        let egui::Event::MouseWheel {
            unit,
            delta,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        let delta = match unit {
            egui::MouseWheelUnit::Point => *delta,
            egui::MouseWheelUnit::Line => options.line_scroll_speed * *delta,
            egui::MouseWheelUnit::Page => page * *delta,
        };
        let both = delta.x + delta.y;
        if modifiers.matches_any(options.zoom_modifier) {
            zoom *= (options.scroll_zoom_speed * both).exp();
            continue;
        }
        let across = modifiers.matches_any(options.horizontal_scroll_modifier);
        let down = modifiers.matches_any(options.vertical_scroll_modifier);
        scroll += match (across, down) {
            (true, false) => vec2(both, 0.0),
            (false, true) => vec2(0.0, both),
            _ => delta,
        };
    }
    (scroll, zoom)
}

impl Timeline {
    pub fn new(duration: f64) -> Self {
        Self {
            view: Glide::still([0.0, duration]),
            smooth: false,
            hovered_in: None,
            wheel: Vec::new(),
            holds_cut: false,
            held_before: true,
            drag: Drag::None,
            grab: Grab::default(),
            handles_out: false,
            handles: Glide::still([0.0; 2]),
            waves: Vec::new(),
            label_rooms: Vec::new(),
            rooms_ppp: 0.0,
            rooms_clock: Default::default(),
            times: None,
        }
    }

    pub fn fit(&mut self, duration: f64) {
        self.view.jump([0.0, duration]);
    }

    /// The part of the file in view, as drawn, and where it is going.
    #[cfg(test)]
    pub fn views(&self) -> [[f64; 2]; 2] {
        [self.view.now(), self.view.target()]
    }

    /// The view goes to `to`: gliding there, or at once.
    fn head_for(&mut self, to: [f64; 2]) {
        if self.smooth {
            self.view.go(to);
        } else {
            self.view.jump(to);
        }
    }

    /// Scrolls so that the cut, `was` before it changed, is visible, as far
    /// zoomed in as it is. A cut longer than the view: its end that moved,
    /// the cut beside it.
    pub fn show_cut(&mut self, cut: (f64, f64), was: (f64, f64)) {
        self.holds_cut = true;
        let [start, span] = self.view.target();
        let seen = |t: f64| t >= start - 1e-6 && t <= start + span + 1e-6;
        let length = cut.1 - cut.0;
        let (shown, to_start) = if length <= span {
            (seen(cut.0) && seen(cut.1), cut.0 < start)
        } else if cut.0 != was.0 {
            (seen(cut.0), true)
        } else {
            (seen(cut.1), false)
        };
        if shown {
            return;
        }
        let mut room = span * 0.05;
        if length <= span {
            room = room.min((span - length) / 2.0);
        }
        let to = if to_start {
            cut.0 - room
        } else {
            cut.1 + room - span
        };
        self.head_for([to, span]);
    }

    /// [`Self::follow`] while playing: a cut just brought into view stays
    /// there as long as the playhead is elsewhere.
    pub fn follow_playing(&mut self, t: f64) {
        let [start, span] = self.view.target();
        if !self.holds_cut || (start..=start + span).contains(&t) {
            self.follow(t);
        }
    }

    /// Scrolls so that `t` is visible.
    pub fn follow(&mut self, t: f64) {
        self.holds_cut = false;
        let [start, span] = self.view.target();
        if t < start || t > start + span {
            self.head_for([t - span * 0.05, span]);
        }
    }

    /// Before egui sees a frame's input: takes the wheel's turns over the
    /// timeline while it glides. egui would spread each over 0.1 s by itself
    /// and draw as often as the screen can meanwhile.
    pub fn take_wheel(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.wheel.clear();
        // Drawn with the mouse over it in the pass before this one.
        let over = self
            .hovered_in
            .is_some_and(|pass| pass + 1 >= ctx.cumulative_pass_nr());
        if !self.smooth || !over {
            return;
        }
        let wheel = |e: &mut egui::Event| matches!(e, egui::Event::MouseWheel { .. });
        self.wheel.extend(input.events.extract_if(.., wheel));
    }

    /// The timeline: ruler, the picture row and a row per audio track, the
    /// frame around the cut with its times under it, and the track names on
    /// the left.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        media: &mut Media,
        tracks: &mut [TrackSetting],
        cursor: f64,
        sel: &mut (f64, f64),
        fast: bool,
        look: Look,
    ) -> Output {
        let mut out = Output::default();
        let info = media.info.clone();
        let duration = info.duration;
        let frame = info.video.frame_duration();
        let audio_rows = info.audio.len();
        let mut dims = Dims::new(look).fit(look.height, audio_rows);
        if look.compact {
            dims.header_w = compact_header_w(ui, &info.audio);
        }

        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), dims.height(audio_rows)),
            Sense::hover(),
        );
        let width = (rect.right() - rect.left() - dims.header_w).max(1.0);
        // At least 1 wide: a window squeezed under its minimum must not turn the lanes inside out.
        let lanes_x = (rect.left() + dims.header_w)..=(rect.left() + dims.header_w + width);
        let left = rect.left() + dims.header_w;
        let tracks_top = rect.top() + dims.tracks_top();
        let tracks_bottom = tracks_top + dims.tracks_height(audio_rows);
        // Where the mouse scrubs: ruler and tracks. The handles' zones lie on
        // top of it, a little higher and lower than the tracks.
        let lanes = Rect::from_x_y_ranges(
            lanes_x.clone(),
            (rect.top() + dims.strip_h)..=(tracks_bottom + OVERHANG),
        );
        let fit = |view: [f64; 2]| clamp_view(view, duration, width, frame);
        self.smooth = look.smooth && anim::gate(ui.ctx()).windows;
        self.view.within(fit);

        // Wheel: zoom around the mouse; Shift+wheel or a horizontal swipe: scroll.
        let wheel = std::mem::take(&mut self.wheel);
        self.hovered_in = None;
        if ui.rect_contains_pointer(lanes) {
            self.hovered_in = Some(ui.ctx().cumulative_pass_nr());
            let options = ui.ctx().options(|o| o.input_options);
            let (scroll, zoom, shift, hover) = ui.input(|i| {
                let (taken, zoomed) = wheel_sum(&wheel, &options, i.viewport_rect().height());
                (
                    i.smooth_scroll_delta + taken,
                    i.zoom_delta() * zoomed,
                    i.modifiers.shift,
                    i.pointer.hover_pos(),
                )
            });
            let mut factor = zoom as f64;
            let pan_px = if shift {
                scroll.x + scroll.y
            } else {
                factor *= (scroll.y as f64 * 0.004).exp();
                scroll.x
            };
            let mut to = self.view.target();
            if (factor - 1.0).abs() > 1e-6 {
                let x = hover.map_or(lanes.center().x, |p| p.x.clamp(lanes.left(), lanes.right()));
                let frac = ((x - left) / width) as f64;
                // What is under the mouse now stays there, all the way: both
                // ends of the way have it there, and between them the start
                // and the length change in step.
                let [start, span] = self.view.now();
                let anchor = start + frac * span;
                to[1] = fit([to[0], to[1] / factor])[1];
                to[0] = anchor - frac * to[1];
            }
            if pan_px != 0.0 {
                to[0] -= pan_px as f64 / width as f64 * to[1];
            }
            self.head_for(fit(to));
        }
        let now = ui.input(|i| i.time);
        let scroll_secs = if self.smooth {
            theme::ANIM_SCROLL_MS / 1000.0
        } else {
            0.0
        };
        if self.view.step(now, scroll_secs) {
            ui.ctx()
                .request_repaint_after(anim::frame_interval(ui.ctx()));
        }

        // Pointer: two kinds of places. The handles can be grabbed only about
        // their ends of the cut (see `handle_zones`); everywhere else over the
        // ruler and the tracks a press moves the playhead. Each is a widget of
        // its own; the handles come after the scrub area, so egui gives a
        // press on them to them. Dragging goes by the view as it is drawn,
        // also while it glides, so what is dragged stays under the mouse.
        let t2x = |s: &Self, t: f64| {
            let [start, span] = s.view.now();
            left + ((t - start) / span) as f32 * width
        };
        let x2t = |s: &Self, x: f32| {
            let [start, span] = s.view.now();
            start + ((x - left) / width) as f64 * span
        };
        let (pressed, down, pointer, origin) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
            )
        });
        let scrub = ui.interact(
            lanes,
            ui.scope_id().with("timeline-scrub"),
            Sense::click_and_drag(),
        );
        let (b_top, b_bottom) = (tracks_top - OVERHANG, tracks_bottom + OVERHANG);
        let ends = (t2x(self, sel.0), t2x(self, sel.1));
        self.handles_out = handles_out(self.handles_out, ends.1 - ends.0);
        let grips = handle_zones(ends, (b_top, b_bottom), lanes.x_range(), self.handles_out);
        let grips: Vec<(Handle, egui::Response)> = grips
            .into_iter()
            .filter_map(|(handle, zone)| {
                let zone = zone?;
                let id = ui.scope_id().with(match handle {
                    Handle::Start => "timeline-start",
                    Handle::End => "timeline-end",
                });
                Some((handle, ui.interact(zone, id, Sense::click_and_drag())))
            })
            .collect();
        // The cut on the strip of the whole file moves whole.
        let strip = Rect::from_x_y_ranges(lanes_x.clone(), rect.top()..=(rect.top() + STRIP));
        let whole = strip_zone(ends, strip)
            .filter(|_| look.fragments)
            .map(|zone| {
                let id = ui.scope_id().with("timeline-whole");
                ui.interact(zone, id, Sense::click_and_drag())
            });
        self.held_before &= down && !pressed;
        // A press (or a click quicker than a frame) picks what it moves.
        if self.drag == Drag::None && !self.held_before {
            // The left button only, as before.
            let grabbed = |r: &egui::Response| {
                (r.is_pointer_button_down_on() && (pressed || down)) || r.clicked()
            };
            if let Some((handle, _)) = grips.iter().find(|(_, r)| grabbed(r)) {
                self.drag = Drag::Handle(*handle);
            } else if whole.as_ref().is_some_and(grabbed) {
                self.drag = Drag::Whole;
            } else if grabbed(&scrub) {
                self.drag = Drag::Scrub;
            }
            let end = match self.drag {
                Drag::Handle(Handle::End) => ends.1,
                _ => ends.0,
            };
            let x = origin.or(pointer).map_or(end, |p| p.x);
            self.grab = Grab {
                offset: x - end,
                x,
                view: self.view.now(),
                time: x2t(self, x),
                cut: *sel,
                moved: false,
            };
        }
        let whole_lit = self.drag == Drag::Whole
            || (self.drag == Drag::None && whole.as_ref().is_some_and(|r| r.hovered()));
        if whole_lit {
            ui.ctx().set_cursor_icon(if self.drag == Drag::Whole {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        let hovered_handle = grips
            .iter()
            .find(|(_, r)| r.hovered())
            .map(|(handle, _)| *handle)
            .filter(|_| self.drag == Drag::None);
        let held = matches!(self.drag, Drag::Handle(_));
        if hovered_handle.is_some() || held {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if self.drag != Drag::None {
            // A quick click can press and release within one frame: it still counts.
            match pointer.filter(|_| down || pressed) {
                Some(p) => {
                    let handle = matches!(self.drag, Drag::Handle(_));
                    let x = if handle { p.x - self.grab.offset } else { p.x };
                    self.grab.moved |= p.x != self.grab.x || self.view.now() != self.grab.view;
                    // Dragging past an edge scrolls the view.
                    let edge = if x < lanes.left() {
                        x - lanes.left()
                    } else if x > lanes.right() {
                        x - lanes.right()
                    } else {
                        0.0
                    };
                    if edge != 0.0 && (self.drag == Drag::Scrub || self.grab.moved) {
                        let [start, span] = self.view.now();
                        let by = edge as f64 / width as f64 * span * 0.15;
                        self.view.jump(fit([start + by, span]));
                        ui.ctx().request_repaint();
                    }
                    let t = x2t(self, x.clamp(lanes.left(), lanes.right())).clamp(0.0, duration);
                    match self.drag {
                        // Pressed and not moved yet: the cut stays as it is.
                        Drag::Handle(h) if !self.grab.moved => {
                            out.handle_moved = Some(match h {
                                Handle::Start => sel.0,
                                Handle::End => sel.1,
                            });
                        }
                        Drag::Whole => {
                            if self.grab.moved {
                                let (from, to) = self.grab.cut;
                                let start = from + t - self.grab.time;
                                *sel = place_whole(media, start, to - from, duration, frame, fast);
                            }
                            out.handle_moved = Some(sel.0);
                        }
                        Drag::Scrub => {
                            out.seek = Some(t);
                            out.scrubbing = true;
                        }
                        Drag::Handle(Handle::Start) => {
                            sel.0 = place_start(media, t, sel.1, frame, fast);
                            out.handle_moved = Some(sel.0);
                        }
                        Drag::Handle(Handle::End) => {
                            sel.1 = t.clamp((sel.0 + frame).min(duration), duration);
                            out.handle_moved = Some(sel.1);
                        }
                        Drag::None => {}
                    }
                }
                None => {
                    self.drag = Drag::None;
                    out.drag_ended = true;
                }
            }
        }

        // The handle to draw large: the one dragged, wherever the mouse is;
        // let go of, the one the mouse is on, in that very frame already, or
        // it would shrink a little and grow again.
        let large = match self.drag {
            Drag::Handle(handle) => Some(handle),
            _ if held => grips
                .iter()
                .find(|(_, r)| r.contains_pointer())
                .map(|(handle, _)| *handle),
            _ => hovered_handle,
        };

        let [vs, span] = self.view.now();
        let ve = vs + span;
        let x_of = |t: f64| left + ((t - vs) / span) as f32 * width;
        let ruler = Rect::from_x_y_ranges(
            lanes_x.clone(),
            (rect.top() + dims.strip_h)..=(rect.top() + dims.strip_h + dims.ruler_h),
        );
        let video =
            Rect::from_x_y_ranges(lanes_x.clone(), tracks_top..=(tracks_top + dims.video_h));
        let audio_row = |k: usize| {
            let top = video.bottom() + dims.gap + k as f32 * (dims.gap + dims.audio_h);
            Rect::from_x_y_ranges(lanes_x.clone(), top..=(top + dims.audio_h))
        };
        let painter = ui.painter_at(rect);
        let (hs, he) = (x_of(sel.0), x_of(sel.1));

        let accent = theme::acc(ui.ctx());
        // Fragments: the whole file, the selected one in the accent.
        if look.fragments {
            let file = Rect::from_x_y_ranges(
                x_of(0.0).max(strip.left())..=x_of(duration).min(strip.right()),
                strip.y_range(),
            );
            painter.rect_filled(file, CornerRadius::same(theme::R_INNER), theme::FRAGMENT);
            let active = Rect::from_x_y_ranges(
                hs.max(strip.left())..=he.min(strip.right()),
                strip.y_range(),
            );
            if active.width() > 0.0 {
                let color = if whole_lit {
                    theme::hover(accent)
                } else {
                    accent
                };
                painter.rect_filled(active, CornerRadius::same(theme::R_INNER), color);
            }
        }

        // Ruler: a label right of each long tick, labels at least 80 points
        // apart and never touching; four short ticks between long ones.
        let pps = width as f64 / span;
        let label_font = theme::font(theme::SIZE_CAPTION);
        let ctx = ui.ctx().clone();
        let hours = duration >= 3600.0;
        let clock = framecut_core::timefmt::clock();
        if self.rooms_ppp != ctx.pixels_per_point() || self.rooms_clock != clock {
            self.rooms_ppp = ctx.pixels_per_point();
            self.rooms_clock = clock;
            self.label_rooms.clear();
            // The times under the frame are written anew too.
            self.times = None;
        }
        let rooms = std::cell::RefCell::new(std::mem::take(&mut self.label_rooms));
        let room = |step: f64| {
            if let Some(&(_, _, w)) = rooms
                .borrow()
                .iter()
                .find(|(s, h, _)| *s == step.to_bits() && *h == hours)
            {
                return w;
            }
            // The widest label at this step: all digits are as wide (tabular).
            let sample = framecut_core::timefmt::widest_tick_label(step);
            let w = f64::from(
                painter
                    .layout_job(theme::tabular(&ctx, &sample, label_font.clone(), MUTED))
                    .size()
                    .x,
            ) + 12.0;
            rooms.borrow_mut().push((step.to_bits(), hours, w));
            w
        };
        let major = ruler_step(pps, LABEL_GAP, room);
        self.label_rooms = rooms.into_inner();
        // Short ticks: five between labels, or whole frames at a step of frames.
        let per_major = framecut_core::timefmt::minor_per_major(major);
        let minor = major / per_major as f64;
        let mut i = (vs / minor).floor() as i64;
        while (i as f64) * minor <= ve {
            let x = x_of(i as f64 * minor);
            if i % per_major == 0 {
                theme::vline(
                    &painter,
                    x,
                    (ruler.bottom() - MAJOR_TICK)..=ruler.bottom(),
                    DIM,
                );
                let label = theme::tabular(
                    &ctx,
                    &tick_label(i as f64 * minor, major),
                    label_font.clone(),
                    MUTED,
                );
                let galley = painter.layout_job(label);
                let at = pos2(x + 4.0, ruler.bottom() - MAJOR_TICK - galley.size().y / 2.0);
                painter.galley(at, galley, MUTED);
            } else {
                theme::vline(
                    &painter,
                    x,
                    (ruler.bottom() - MINOR_TICK)..=ruler.bottom(),
                    theme::SELECTED,
                );
            }
            i += 1;
        }
        // Thumbnails on a grid of frame numbers, so they stay put while scrolling.
        let r = theme::R as f32;
        painter.rect_filled(video, CornerRadius::same(theme::R), theme::TRACK);
        draw_thumbnails(
            &ui.painter_at(video),
            &mut media.thumbs,
            &info,
            video,
            [(vs, span), self.view.target().into()],
            duration,
            look.hold_thumbs,
        );
        theme::mask_corners(&painter, video, r, BG);

        // Waveforms: the first track (the game) lighter than the others.
        // Normalized, each is drawn as tall as its loudest sample allows (to
        // 90 %); the sound is not changed. Thin red marks where the sound
        // reaches full scale with the track's volume: it will clip.
        let mut wave_gains = vec![None; audio_rows];
        // The loudest sample of each track, for the level under its volume.
        let mut peaks: Vec<Option<f32>> = vec![None; audio_rows];
        {
            let waveform = lock(&media.waveform);
            for k in 0..audio_rows {
                let row = audio_row(k);
                painter.rect_filled(row, CornerRadius::same(dims.audio_radius), theme::TRACK);
                let Some(track) = waveform.tracks.get(k) else {
                    continue;
                };
                let setting = tracks.get(k).copied().unwrap_or_default();
                let base = if k == 0 {
                    theme::WAVE_GAME
                } else {
                    theme::WAVE_MIC
                };
                let (color, gain) = if setting.enabled {
                    (base, setting.volume)
                } else {
                    (base.gamma_multiply(0.22), 1.0)
                };
                let loudest = track.loudest();
                if let Some(slot) = peaks.get_mut(k).filter(|_| loudest > 0.0) {
                    *slot = Some(loudest);
                }
                let shape = match look.wave {
                    WaveMode::Normalized => waveform::normal_gain(loudest),
                    WaveMode::Normal => 1.0,
                };
                if let Some(slot) = wave_gains.get_mut(k).filter(|_| loudest > 0.0) {
                    *slot = Some(shape);
                }
                let wave = row.shrink2(vec2(0.0, 3.0));
                let cy = wave.center().y;
                let half = wave.height() / 2.0;
                // Only what is in view, one point every two pixels.
                let columns = (width / WAVE_STEP).round().max(1.0) as usize;
                let step = width / columns as f32;
                theme::hline(&painter, wave.x_range(), cy, color.gamma_multiply(0.5));
                let key = WaveKey {
                    view: (vs.to_bits(), ve.to_bits()),
                    columns,
                    row: [row.left(), row.top(), row.right(), row.bottom()].map(f32::to_bits),
                    gain: (gain * shape).to_bits(),
                    color,
                    clips: setting.enabled.then_some(setting.volume.to_bits()),
                    known: track.known_seconds().to_bits(),
                };
                if self.waves.len() <= k {
                    self.waves.resize(
                        k + 1,
                        (
                            WaveKey {
                                columns: usize::MAX,
                                ..key
                            },
                            Default::default(),
                        ),
                    );
                }
                if self.waves[k].0 != key {
                    let peaks = track.columns(vs, ve, columns);
                    let envelope = wave_envelope(&peaks, gain * shape);
                    let mut mesh = wave_mesh(&envelope, left + step / 2.0, step, cy, half, color);
                    if setting.enabled {
                        for (c, peak) in peaks.iter().enumerate() {
                            let Some((lo, hi)) = peak else { continue };
                            if hi.max(-lo) * setting.volume >= waveform::CLIPPED {
                                let x = left + c as f32 * step;
                                for y in [
                                    row.top()..=row.top() + CLIP_MARK,
                                    row.bottom() - CLIP_MARK..=row.bottom(),
                                ] {
                                    mesh.add_colored_rect(
                                        Rect::from_x_y_ranges(x..=x + step, y),
                                        theme::CLIP,
                                    );
                                }
                            }
                        }
                    }
                    self.waves[k] = (key, std::sync::Arc::new(mesh));
                }
                painter.add(Shape::Mesh(self.waves[k].1.clone()));
                theme::mask_corners(&painter, row, dims.audio_radius as f32, BG);
            }
        }

        // Keyframe marks once zoomed in enough to tell them apart.
        if look.keyframes && span <= 600.0 {
            let [from, length] = self.view.target();
            media.need_index(from, from + length);
            let index = lock(&media.index);
            let keys = index.keyframes_between(vs, ve);
            if (keys.len() as f32) < width / 5.0 {
                for &k in keys {
                    let x = x_of(k);
                    theme::vline(&painter, x, video.y_range(), theme::KEY_MARK);
                    crate::icons::rounded_polygon(
                        &painter,
                        &[
                            pos2(x - 3.0, ruler.bottom()),
                            pos2(x + 3.0, ruler.bottom()),
                            pos2(x, ruler.bottom() - 4.0),
                        ],
                        0.8,
                        MUTED,
                    );
                }
            }
        }

        // Outside the selection and past the file's end the tracks are darker.
        let end_x = x_of(duration);
        let all_tracks: Vec<(Rect, u8)> = std::iter::once((video, theme::R))
            .chain((0..audio_rows).map(|k| (audio_row(k), dims.audio_radius)))
            .collect();
        for &(track, radius) in &all_tracks {
            shade(&painter, track, track.left()..=hs, radius);
            shade(
                &painter,
                track,
                he.max(track.left())..=track.right(),
                radius,
            );
            if end_x < track.right() {
                shade(&painter, track, end_x..=track.right(), radius);
            }
        }

        // The frame around the cut, open where the cut goes on out of view,
        // and its handles.
        self.handles_out = handles_out(self.handles_out, he - hs);
        self.handles
            .go([f64::from(u8::from(self.handles_out)), 0.0]);
        let handles_secs = anim::secs(ui.ctx(), anim::Kind::Window, theme::ANIM_HANDLES_MS);
        if self.handles.step(now, handles_secs) {
            ui.ctx()
                .request_repaint_after(anim::frame_interval(ui.ctx()));
        }
        let out_by = self.handles.now()[0] as f32;
        // Both every frame, in view or not: neither is left halfway.
        let grown = [Handle::Start, Handle::End].map(|handle| {
            let id = ui.scope_id().with(("timeline-stick", handle));
            let to = f32::from(u8::from(large == Some(handle)));
            let ms = theme::ANIM_HANDLES_MS;
            anim::value(ui.ctx(), id, to, ms, anim::Kind::Window)
        });
        let tall = (tracks_top - FRAME)..=(tracks_bottom + FRAME);
        if let Some((frame, clip)) = cut_frame((hs, he), tall, lanes.x_range()) {
            let radius = f32::from(theme::R_CUT).min(frame.width() / 2.0) as u8;
            ui.painter_at(clip).rect_stroke(
                frame,
                CornerRadius::same(radius),
                Stroke::new(FRAME, accent),
                StrokeKind::Inside,
            );
            let around = ui.painter_at(rect.expand2(vec2(HANDLE_HIT_OUT, 0.0)));
            let ends = [(Handle::Start, hs), (Handle::End, he)];
            for ((handle, x), grown) in ends.into_iter().zip(grown) {
                if !in_view(x, lanes.x_range()) {
                    continue;
                }
                let sizes = [false, true].map(|large| stick_rect(handle, x, frame, out_by, large));
                stick(&around, sizes, out_by, grown);
            }
        }

        // Start and end under the frame, the length between them.
        let times_y = b_bottom + dims.times_h / 2.0 + 2.0;
        let cut = (sel.0.to_bits(), sel.1.to_bits());
        if self.times.as_ref().is_none_or(|(at, _)| *at != cut) {
            self.times = Some((
                cut,
                [timecode(sel.0), timecode(sel.1), timecode(sel.1 - sel.0)],
            ));
        }
        let [start_t, end_t, len_t] = &self.times.as_ref().expect("just made").1;
        let start_g = painter.layout_job(theme::tabular(
            ui.ctx(),
            start_t,
            theme::semibold(theme::SIZE_BODY),
            TEXT,
        ));
        let end_g = painter.layout_job(theme::tabular(
            ui.ctx(),
            end_t,
            theme::semibold(theme::SIZE_BODY),
            TEXT,
        ));
        let len_g = painter.layout_job(theme::tabular(
            ui.ctx(),
            len_t,
            theme::font(theme::SIZE_BODY),
            MUTED,
        ));
        let (sw, ew, lw) = (start_g.size().x, end_g.size().x, len_g.size().x);
        let (min_x, max_x) = (lanes.left(), lanes.right());
        // Normally the start's text begins at its end of the frame and the end's text ends at its own.
        // Not `clamp`: lanes narrower than the texts would make it panic.
        let within = |x: f32, low: f32, high: f32| x.min(high).max(low);
        let mut start_x = within(hs, min_x, max_x - sw);
        let mut end_x = within(he - ew, min_x, max_x - ew);
        if start_x + sw + 12.0 > end_x {
            // Too close: the times move outwards.
            start_x = within(hs - sw, min_x, max_x - sw - ew - 12.0);
            end_x = within(he, start_x + sw + 12.0, max_x - ew);
        }
        let row_top = |g: &std::sync::Arc<egui::Galley>| times_y - g.size().y / 2.0;
        let len_x = within((hs + he) / 2.0 - lw / 2.0, min_x, max_x - lw);
        let len_fits = len_x > start_x + sw + 12.0 && len_x + lw + 12.0 < end_x;
        painter.galley(pos2(start_x, row_top(&start_g)), start_g, TEXT);
        painter.galley(pos2(end_x, row_top(&end_g)), end_g, TEXT);
        if len_fits {
            painter.galley(pos2(len_x, row_top(&len_g)), len_g, MUTED);
        }

        // Playhead: a white line with a small triangle on top.
        let cx = x_of(cursor);
        if cx >= lanes.left() && cx <= lanes.right() {
            painter.vline(
                theme::crisp(ui.ctx(), cx),
                ruler.top()..=tracks_bottom,
                Stroke::new(1.5, TEXT),
            );
            crate::icons::rounded_polygon(
                &painter,
                &[
                    pos2(cx - 5.0, ruler.top()),
                    pos2(cx + 5.0, ruler.top()),
                    pos2(cx, ruler.top() + 6.0),
                ],
                1.2,
                TEXT,
            );
        }

        // While the cut or an end is dragged, its length over its right end.
        if self.drag.moves_cut() {
            let text = painter.layout_job(theme::tabular(
                ui.ctx(),
                &self.times.as_ref().expect("made above").1[2],
                theme::semibold(theme::SIZE_CAPTION),
                theme::ON_ACC,
            ));
            let size = text.size() + 2.0 * PLATE_PAD;
            let plate = plate_rect(he, size, lanes.x_range(), rect.top()..=tracks_top - FRAME);
            painter.rect_filled(plate, CornerRadius::same(theme::R_INNER), accent);
            painter.galley(plate.min + PLATE_PAD, text, theme::ON_ACC);
        }

        // Track names: a click mutes; under each audio name its volume.
        let column = |top: f32, h: f32| {
            Rect::from_min_size(pos2(rect.left(), top), vec2(dims.header_w - HEADER_GAP, h))
        };
        if !look.compact {
            let mut child =
                ui.new_child(UiBuilder::new().max_rect(column(ruler.top(), ruler.height())));
            if widgets::link_sized(&mut child, t("timeline.whole"), theme::SIZE_CAPTION)
                .on_hover_text(t("timeline.whole_hint"))
                .clicked()
            {
                self.fit(duration);
            }
        }
        let name_size = if look.compact {
            theme::SIZE_CAPTION
        } else {
            theme::SIZE_BODY
        };
        let mut child =
            ui.new_child(UiBuilder::new().max_rect(column(video.top(), video.height())));
        child.vertical_centered_justified(|ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                widgets::text(ui, t("timeline.video"), theme::font(name_size), TEXT);
            });
        });
        for (k, stream) in info.audio.iter().enumerate() {
            let row = audio_row(k);
            let Some(setting) = tracks.get_mut(k) else {
                continue;
            };
            let name = stream.label(k);
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(("track", k))
                    .max_rect(column(row.top(), row.height())),
            );
            child.spacing_mut().item_spacing.y = theme::GAP_LINE;
            let text = RichText::new(&name).font(theme::font(name_size));
            let text = if setting.enabled {
                text.color(TEXT)
            } else {
                text.color(DIM).strikethrough()
            };
            let name_rect = if look.compact {
                column(row.top(), row.height())
            } else {
                column(row.top() + 1.0, 20.0)
            };
            // The waveform switch at the end of the name's line: «×3,2» when
            // normalized, «×1» as it is.
            let name_rect = match wave_gains.get(k).copied().flatten() {
                Some(shape) if name_rect.width() > 2.0 * WAVE_SWITCH_W => {
                    let switch = Rect::from_min_max(
                        pos2(name_rect.right() - WAVE_SWITCH_W, name_rect.top()),
                        name_rect.max,
                    );
                    if wave_switch(ui, switch, k, look.wave, shape).clicked() {
                        out.wave_toggled = true;
                    }
                    Rect::from_min_max(name_rect.min, pos2(switch.left() - 4.0, name_rect.bottom()))
                }
                _ => name_rect,
            };
            let mut name_ui = child.new_child(
                UiBuilder::new()
                    .max_rect(name_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let r = name_ui
                .add(
                    egui::Label::new(text)
                        .selectable(false)
                        .truncate()
                        .sense(Sense::click()),
                )
                .on_hover_text(tr!(
                    "timeline.track_hint",
                    name = stream.label(k),
                    codec = stream.codec,
                    channels = stream.channels,
                    rate = stream.sample_rate,
                ));
            if r.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if r.clicked() {
                setting.enabled = !setting.enabled;
                out.tracks_changed = true;
            }
            if !look.compact {
                // Under the name, also when the row is made higher.
                let slider = Rect::from_min_size(
                    pos2(rect.left(), row.top() + 21.0),
                    vec2(dims.header_w - HEADER_GAP, 18.0),
                );
                let mut s_ui = child.new_child(
                    UiBuilder::new()
                        .max_rect(slider)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                s_ui.spacing_mut().item_spacing.x = 0.0;
                let mut gain = setting.volume;
                if widgets::volume(
                    &mut s_ui,
                    ("track-volume", k),
                    &mut gain,
                    slider.width(),
                    !setting.enabled,
                    look.volume_unit,
                    peaks.get(k).copied().flatten(),
                    false,
                )
                .changed()
                {
                    setting.volume = gain.clamp(0.0, framecut_core::gain::max_gain());
                    out.tracks_changed = true;
                }
            }
        }
        out
    }
}

/// Room for the track names, with the gap to the lanes: in the full window;
/// in the compact one, from this much (see [`compact_header_w`]).
const HEADER_W: f32 = 132.0;
const COMPACT_HEADER_W: f32 = 72.0;
/// Between the names and the lanes.
const HEADER_GAP: f32 = 12.0;

/// The compact window has nothing but the names left of the lanes: as wide as
/// the longest of them, up to the full window's; a longer one ends in "…".
fn compact_header_w(ui: &Ui, audio: &[framecut_core::probe::AudioStream]) -> f32 {
    let width = |text: &str| {
        let font = theme::font(theme::SIZE_CAPTION);
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT);
        galley.size().x
    };
    let names = audio.iter().enumerate().map(|(k, s)| width(&s.label(k)));
    // 1: the label is cut when it is a hair wider than its place.
    let widest = names.fold(width(t("timeline.video")), f32::max) + 1.0;
    (widest + HEADER_GAP)
        .ceil()
        .clamp(COMPACT_HEADER_W, HEADER_W)
}

/// The width of the waveform switch by a track's name.
const WAVE_SWITCH_W: f32 = 34.0;
/// The height of a clip mark at the top and the bottom of a track.
const CLIP_MARK: f32 = 2.0;

/// «×3,2» or «×1» by a track's name; a click turns normalizing on or off
/// for every track.
fn wave_switch(
    ui: &mut Ui,
    rect: Rect,
    track: usize,
    mode: WaveMode,
    shape: f32,
) -> egui::Response {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("timeline-wave", track)),
        Sense::click(),
    );
    let text = match mode {
        WaveMode::Normalized => tr!("timeline.wave_gain", value = i18n::decimal(shape as f64, 1)),
        WaveMode::Normal => t("timeline.wave_raw").to_string(),
    };
    let hint = match mode {
        WaveMode::Normalized => tr!(
            "timeline.wave_normalized_hint",
            value = i18n::decimal(shape as f64, 1)
        ),
        WaveMode::Normal => t("timeline.wave_normal_hint").to_string(),
    };
    let color = if response.hovered() { TEXT } else { MUTED };
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::R_BUTTON), theme::CONTROL);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        theme::font(theme::MIN_TEXT),
        color,
    );
    widgets::focus_ring(ui, &response, rect, theme::R_BUTTON);
    response.on_hover_text(hint)
}

/// Where each handle can be grabbed: its end of the cut `x` ±[`HANDLE_HIT`]
/// across (further outwards when it stands `out`side the frame), `y` (a
/// little over the tracks to a little under them) down, cut across to the
/// `lanes` with as much room beside them. Handles closer than two zones split
/// the room between them in the middle, so the two never overlap. `None`: the
/// handle is out of sight.
fn handle_zones(
    x: (f32, f32),
    y: (f32, f32),
    lanes: egui::Rangef,
    out: bool,
) -> [(Handle, Option<Rect>); 2] {
    let (hs, he) = x;
    let mid = (hs + he) / 2.0;
    let reach = if out { HANDLE_HIT_OUT } else { HANDLE_HIT };
    let zone = |from: f32, to: f32| {
        let (from, to) = (from.max(lanes.min - reach), to.min(lanes.max + reach));
        (to > from).then(|| Rect::from_x_y_ranges(from..=to, y.0..=y.1))
    };
    [
        (Handle::Start, zone(hs - reach, (hs + HANDLE_HIT).min(mid))),
        (Handle::End, zone((he - HANDLE_HIT).max(mid), he + reach)),
    ]
}

/// Where the whole cut, its ends at `x`, can be taken on the `strip` of the
/// file: higher than the strip itself, and wide enough for a short cut too.
/// `None`: the cut is out of view.
fn strip_zone((hs, he): (f32, f32), strip: Rect) -> Option<Rect> {
    let (from, to) = (hs.max(strip.left()), he.min(strip.right()));
    if to < from {
        return None;
    }
    let more = (STRIP_GRAB_W - (to - from)).max(0.0) / 2.0;
    let (up, down) = STRIP_GRAB;
    Some(Rect::from_x_y_ranges(
        (from - more)..=(to + more),
        (strip.top() - up)..=(strip.bottom() + down),
    ))
}

/// Whether the handles of a cut `width` pixels wide stand outside its frame,
/// having stood there or not (`was`).
fn handles_out(was: bool, width: f32) -> bool {
    width < if was { HANDLES_IN } else { HANDLES_OUT }
}

/// Whether an end of the cut at `x` is in view, its line on the edge too.
fn in_view(x: f32, lanes: egui::Rangef) -> bool {
    x >= lanes.min - 0.5 && x <= lanes.max + 0.5
}

/// The frame around the cut from `hs` to `he`, `y` high, and what of it is
/// drawn: an end out of view leaves it open there. Never narrower than its
/// two lines. `None`: the cut is out of view.
fn cut_frame(
    (hs, he): (f32, f32),
    y: std::ops::RangeInclusive<f32>,
    lanes: egui::Rangef,
) -> Option<(Rect, Rect)> {
    if he < lanes.min - 0.5 || hs > lanes.max + 0.5 {
        return None;
    }
    // Ends far out of view are not told apart by pixels: near is enough.
    let far = 4.0 * f32::from(theme::R_CUT);
    let (from, to) = (hs.max(lanes.min - far), he.min(lanes.max + far));
    let short = (2.0 * FRAME - (to - from)).max(0.0) / 2.0;
    let frame = Rect::from_x_y_ranges((from - short)..=(to + short), y);
    let mut clip = frame.expand(1.0);
    if !in_view(hs, lanes) {
        clip.min.x = lanes.min;
    }
    if !in_view(he, lanes) {
        clip.max.x = lanes.max;
    }
    Some((frame, clip))
}

/// A handle of the cut's end at `x`: a stick in the middle of the frame's
/// height, inside the frame (`out` 0), outside it (1) or on its way.
fn stick_rect(handle: Handle, x: f32, frame: Rect, out: f32, large: bool) -> Rect {
    let inwards = match handle {
        Handle::Start => 1.0,
        Handle::End => -1.0,
    };
    let (w, h) = if large { STICK_ACTIVE } else { STICK };
    let h = h.min((frame.height() - 4.0 * FRAME).max(0.0));
    let x = x + inwards * STICK_OFF * (1.0 - 2.0 * out);
    Rect::from_center_size(pos2(x, frame.center().y), vec2(w, h))
}

/// Draws a handle: light with a dark edge on the picture, in the accent
/// outside the frame. It is as large as the first of `sizes` (`grown` 0), as
/// the second (1) or on its way.
fn stick(painter: &egui::Painter, sizes: [Rect; 2], out: f32, grown: f32) {
    let fill = |around: f32, color: Color32| {
        let [small, large] = sizes.map(|r| r.expand(around));
        let still = grown <= 0.0 || grown >= 1.0;
        let rect = if grown <= 0.0 {
            small
        } else if still {
            large
        } else {
            // Rectangles are drawn on whole pixels, and this one grows by a
            // few of them only: it would go in jerks. So it goes between them,
            // from where the small one is drawn to where the large one is.
            let [small, large] = [small, large].map(|r| theme::snap(painter.ctx(), r));
            small.lerp_towards(&large, grown)
        };
        let round = CornerRadius::same((rect.width() / 2.0).round() as u8);
        let shape = egui::epaint::RectShape::filled(rect, round, color);
        painter.add(if still {
            shape
        } else {
            shape.with_round_to_pixels(false)
        });
    };
    let accent = theme::acc(painter.ctx());
    let accent = anim::mix(accent, theme::hover(accent), grown);
    fill(1.0, BG.gamma_multiply(0.7 * (1.0 - out)));
    fill(0.0, anim::mix(TEXT, accent, out));
}

/// The room around the length on its plate.
const PLATE_PAD: egui::Vec2 = vec2(6.0, 1.5);

/// Where the plate with the cut's length goes: over the cut's right end `x`,
/// just above the bottom of `room`, whole within the `lanes`.
fn plate_rect(
    x: f32,
    size: egui::Vec2,
    lanes: egui::Rangef,
    room: std::ops::RangeInclusive<f32>,
) -> Rect {
    // Not `clamp`: lanes narrower than the plate would make it panic.
    let left = (x - size.x / 2.0).min(lanes.max - size.x).max(lanes.min);
    let top = (room.end() - 3.0 - size.y).max(*room.start());
    Rect::from_min_size(pos2(left, top), size)
}

/// The start of the cut. In the fast mode it sticks to keyframes, because a copy
/// can only begin at one.
fn place_start(media: &Media, t: f64, end: f64, frame: f64, fast: bool) -> f64 {
    let latest = (end - frame).max(0.0);
    let mut s = t.min(latest);
    if fast {
        media.need_index(s - 10.0, s + 10.0);
        let index = lock(&media.index);
        if let Some(k) = index.nearest_keyframe(s) {
            s = if k <= latest {
                k
            } else {
                index.keyframe_at_or_before(latest).unwrap_or(s)
            };
        }
    }
    s.max(0.0)
}

/// The whole cut, `length` long, moved to `start`: within the file, as long
/// as it was; in the fast mode its start sticks to keyframes.
fn place_whole(
    media: &Media,
    start: f64,
    length: f64,
    duration: f64,
    frame: f64,
    fast: bool,
) -> (f64, f64) {
    // The start may be anywhere up to the last place the cut fits in.
    let last = (duration - length).max(0.0);
    let start = place_start(media, start.max(0.0), last + frame, frame, fast).min(last);
    (start, (start + length).min(duration))
}

fn draw_thumbnails(
    painter: &egui::Painter,
    thumbs: &mut ThumbStore,
    info: &framecut_core::MediaInfo,
    lane: Rect,
    // The view, and where it will stop when it glides: only the thumbnails
    // there are asked for.
    [(vs, span), goal]: [(f64, f64); 2],
    duration: f64,
    hold: bool,
) {
    let (tw, th) = thumbs.size;
    let thumb_w = tw as f32 * lane.height() / th as f32;
    let fps = info.video.fps();
    let grid = |(vs, span): (f64, f64)| {
        let pps = lane.width() as f64 / span;
        let mut step_frames: u64 = 1;
        while (step_frames as f64 / fps) * pps < thumb_w as f64 {
            step_frames *= 2;
        }
        let slot = step_frames as f64 / fps;
        let first = (vs / slot).floor().max(0.0) as u64;
        let last = ((vs + span).min(duration - 1e-6) / slot).floor().max(0.0) as u64;
        // Coarse grids show the nearest earlier keyframe: much faster to decode.
        (step_frames, slot, first..=last, slot < 4.0)
    };
    let (step_frames, _, slots, exact) = grid(goal);
    let center = goal.0 + goal.1 / 2.0;
    let mut wanted: Vec<ThumbKey> = slots.map(|i| (i * step_frames, exact)).collect();
    wanted.sort_by(|a, b| {
        let da = (a.0 as f64 / fps - center).abs();
        let db = (b.0 as f64 / fps - center).abs();
        da.total_cmp(&db)
    });
    // While panels are dragged the grid may change every step: the cached
    // thumbnails stand in, and new ones are asked for once it settles.
    if !hold {
        thumbs.want(wanted);
    }

    let x_of = |t: f64| lane.left() + ((t - vs) / span) as f32 * lane.width();
    let (step_frames, slot, slots, exact) = grid((vs, span));
    for i in slots {
        let n = i * step_frames;
        // While a thumbnail loads, show one from a coarser grid.
        let texture = (0..8).find_map(|k| {
            let step = step_frames << k;
            let m = n / step * step;
            thumbs.get((m, exact)).or_else(|| thumbs.get((m, !exact)))
        });
        let x0 = x_of(i as f64 * slot);
        let x1 = x_of(((i + 1) as f64 * slot).min(duration));
        let Some(texture) = texture else { continue };
        let mut x = x0;
        while x < x1 {
            let w = (x1 - x).min(thumb_w);
            let r = Rect::from_x_y_ranges(x..=(x + w), lane.y_range());
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(w / thumb_w, 1.0));
            painter.image(texture, r, uv, Color32::WHITE);
            x += thumb_w;
        }
        theme::vline(painter, x0, lane.y_range(), theme::SEAM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look() -> Look {
        Look {
            compact: false,
            keyframes: true,
            fragments: true,
            height: None,
            hold_thumbs: false,
            wave: WaveMode::default(),
            volume_unit: Default::default(),
            smooth: false,
        }
    }

    #[test]
    fn rows_fill_the_height_they_are_given() {
        let (low, natural) = heights(look(), 2);
        assert!(low < natural);
        let d = Dims::new(look());
        assert_eq!(d.fit(None, 2).height(2), natural);
        // Higher: the picture row grows up to twice, the audio rows take the rest.
        let tall = d.fit(Some(natural + 200.0), 2);
        assert_eq!(tall.height(2), natural + 200.0);
        assert_eq!((tall.video_h, tall.audio_h), (96.0, 116.0));
        // Lower: only the picture row gives up room, down to its minimum.
        let short = d.fit(Some(natural - 10.0), 2);
        assert_eq!((short.video_h, short.audio_h), (38.0, 40.0));
        assert_eq!(d.fit(Some(0.0), 2).height(2), low);
        // Without audio the picture row stops at twice its height.
        assert_eq!(d.fit(Some(natural + 500.0), 0).video_h, 96.0);
    }

    #[test]
    fn handles_are_grabbed_only_about_their_ends() {
        let y = (40.0, 150.0);
        let lanes = egui::Rangef::new(100.0, 900.0);
        let frame = Rect::from_x_y_ranges(300.0..=600.0, 44.0..=146.0);
        // Far apart: ±9 about each end, a little higher and lower than the tracks.
        let [(_, start), (_, end)] = handle_zones((300.0, 600.0), y, lanes, false);
        let (start, end) = (start.unwrap(), end.unwrap());
        assert_eq!(start, Rect::from_x_y_ranges(291.0..=309.0, 40.0..=150.0));
        assert_eq!(end, Rect::from_x_y_ranges(591.0..=609.0, 40.0..=150.0));
        // The sticks, larger under the mouse, are inside their zones.
        assert!(start.contains_rect(stick_rect(Handle::Start, 300.0, frame, 0.0, true)));
        assert!(end.contains_rect(stick_rect(Handle::End, 600.0, frame, 0.0, true)));
        // Close together: they split the room in the middle and never overlap;
        // each still has its stick, and no less room than about a wide cut.
        for gap in [0.0, 1.0, 5.0, 17.9, 40.0] {
            let x = (500.0, 500.0 + gap);
            let zones = handle_zones(x, y, lanes, true);
            let [(_, near), (_, far)] = handle_zones(x, y, lanes, false);
            let [(_, s), (_, e)] = zones;
            let (s, e) = (s.unwrap(), e.unwrap());
            assert!(s.right() <= e.left(), "{gap}: {s:?} {e:?}");
            assert!(s.contains_rect(near.unwrap()) && e.contains_rect(far.unwrap()));
            assert!(s.contains_rect(stick_rect(Handle::Start, x.0, frame, 1.0, true)));
            assert!(e.contains_rect(stick_rect(Handle::End, x.1, frame, 1.0, true)));
        }
        // Scrolled out of sight: nothing to grab.
        let [(_, s), (_, e)] = handle_zones((-50.0, 2000.0), y, lanes, false);
        assert!(s.is_none() && e.is_none());
    }

    #[test]
    fn handles_step_out_of_a_narrow_cut_without_flicker() {
        // Out below 52, in again only from 60.
        assert!(!handles_out(false, 52.0) && handles_out(false, 51.9));
        assert!(handles_out(true, 52.0) && handles_out(true, 59.9));
        assert!(!handles_out(true, 60.0));
        // A width trembling about either border changes them once at most.
        for middle in [HANDLES_OUT, HANDLES_IN] {
            for mut out in [false, true] {
                let mut changes = 0;
                for k in 0..100 {
                    let now = handles_out(out, middle + if k % 2 == 0 { 3.0 } else { -3.0 });
                    changes += u32::from(now != out);
                    out = now;
                }
                assert!(changes <= 1, "{middle}: {changes}");
            }
        }
        // Inside they do not touch each other or the frame's line.
        let frame = Rect::from_x_y_ranges(100.0..=100.0 + HANDLES_OUT, 40.0..=150.0);
        let s = stick_rect(Handle::Start, frame.left(), frame, 0.0, true);
        let e = stick_rect(Handle::End, frame.right(), frame, 0.0, true);
        assert!(s.left() > frame.left() + FRAME && e.right() < frame.right() - FRAME);
        assert!(s.right() < e.left());
        // Outside they are clear of it.
        let s = stick_rect(Handle::Start, frame.left(), frame, 1.0, true);
        let e = stick_rect(Handle::End, frame.right(), frame, 1.0, true);
        assert!(s.right() < frame.left() && e.left() > frame.right());
    }

    #[test]
    fn the_frame_is_open_where_the_cut_leaves_the_view() {
        let lanes = egui::Rangef::new(100.0, 900.0);
        let cut = |hs: f32, he: f32| cut_frame((hs, he), 40.0..=150.0, lanes);
        // All of it in view, also from edge to edge: whole.
        for (hs, he) in [(300.0, 600.0), (100.0, 900.0)] {
            let (frame, clip) = cut(hs, he).unwrap();
            assert_eq!((frame.left(), frame.right()), (hs, he));
            assert!(clip.contains_rect(frame));
        }
        // An end out of view: its side of the frame and its corners are too.
        let r = f32::from(theme::R_CUT);
        let (frame, clip) = cut(-5000.0, 600.0).unwrap();
        assert_eq!((clip.left(), frame.right()), (100.0, 600.0));
        assert!(frame.left() + r < clip.left() && clip.right() >= 600.0);
        let (frame, clip) = cut(300.0, 1e7).unwrap();
        assert!(frame.right() - r > clip.right() && clip.right() == 900.0);
        // A cut shorter than a pixel still has both its lines.
        let (frame, _) = cut(500.0, 500.2).unwrap();
        assert!((frame.width() - 2.0 * FRAME).abs() < 1e-3);
        assert!(cut(0.0, 90.0).is_none() && cut(950.0, 990.0).is_none());
    }

    #[test]
    fn the_length_stays_within_the_timeline() {
        let lanes = egui::Rangef::new(100.0, 900.0);
        let size = vec2(80.0, 18.0);
        for compact in [false, true] {
            let look = Look { compact, ..look() };
            let d = Dims::new(look);
            let room = 0.0..=d.tracks_top() - FRAME;
            for x in [-50.0, 100.0, 120.0, 500.0, 890.0, 900.0, 5000.0] {
                let plate = plate_rect(x, size, lanes, room.clone());
                assert!(
                    plate.left() >= 100.0 && plate.right() <= 900.0,
                    "{x}: {plate:?}"
                );
                assert!(
                    plate.top() >= 0.0 && plate.bottom() < *room.end(),
                    "{plate:?}"
                );
            }
            let middle = plate_rect(500.0, size, lanes, room);
            assert_eq!(middle.center().x, 500.0);
        }
    }

    #[test]
    fn the_wheel_counts_as_egui_counts_it() {
        let options = egui::InputOptions::default();
        let turn = |unit, delta, modifiers| egui::Event::MouseWheel {
            unit,
            delta,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers,
        };
        use egui::{Modifiers, MouseWheelUnit::*};
        let events = [
            turn(Line, vec2(0.0, 1.0), Modifiers::NONE),
            turn(Point, vec2(3.0, 5.0), Modifiers::NONE),
            turn(Line, vec2(0.0, -2.0), Modifiers::SHIFT),
        ];
        let (scroll, zoom) = wheel_sum(&events, &options, 700.0);
        assert_eq!((scroll, zoom), (vec2(3.0 - 80.0, 45.0), 1.0));
        let events = [turn(Line, vec2(0.0, 1.0), Modifiers::COMMAND)];
        let (scroll, zoom) = wheel_sum(&events, &options, 700.0);
        assert_eq!(scroll, egui::Vec2::ZERO);
        assert!((zoom - (40.0f32 / 200.0).exp()).abs() < 1e-6);
    }

    #[test]
    fn the_ruler_always_scrubs() {
        // Above the handles' tops there is room left for scrubbing in every
        // look, the lowest window included.
        for compact in [false, true] {
            for fragments in [false, true] {
                let look = Look {
                    compact,
                    fragments,
                    ..look()
                };
                let d = Dims::new(look).fit(Some(0.0), 2);
                let scrub_top = d.strip_h;
                let handles_top = d.tracks_top() - OVERHANG;
                assert!(
                    handles_top - scrub_top >= d.ruler_h,
                    "{compact} {fragments}"
                );
            }
        }
    }

    #[test]
    fn a_handle_sits_in_the_middle_of_the_frame() {
        let frame = Rect::from_x_y_ranges(300.0..=600.0, 40.0..=150.0);
        let g = stick_rect(Handle::Start, 300.0, frame, 0.0, false);
        assert_eq!((g.center(), g.size()), (pos2(306.0, 95.0), vec2(3.0, 18.0)));
        let g = stick_rect(Handle::End, 600.0, frame, 1.0, true);
        assert_eq!((g.center(), g.size()), (pos2(606.0, 95.0), vec2(4.0, 24.0)));
        // A low frame: the stick stays between its lines.
        let low = Rect::from_x_y_ranges(300.0..=600.0, 40.0..=60.0);
        let g = stick_rect(Handle::Start, 300.0, low, 0.0, true);
        assert!(g.top() >= 40.0 + FRAME && g.bottom() <= 60.0 - FRAME);
    }

    #[test]
    fn the_wave_envelope_is_smooth_and_within_bounds() {
        let peaks = [
            Some((-0.2, 0.9)),
            Some((-1.0, 0.1)),
            None,
            Some((0.0, 0.0)),
            Some((-0.5, 0.5)),
            Some((-3.0, 2.0)),
        ];
        let env = wave_envelope(&peaks, 1.0);
        assert_eq!(env.len(), peaks.len());
        assert!(env.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
        // Unread stays unread; the rest is the mean of its read neighbours.
        assert_eq!(env[2], None);
        assert!((env[0].unwrap() - 0.95).abs() < 1e-6);
        assert!((env[1].unwrap() - 0.95).abs() < 1e-6);
        assert!((env[4].unwrap() - 0.5).abs() < 1e-6);
        // Louder than full scale is drawn at full scale.
        assert_eq!(env[5], Some(0.75));
        // The volume scales it, still within bounds.
        assert!(
            wave_envelope(&peaks, 4.0)
                .iter()
                .flatten()
                .all(|v| (0.0..=1.0).contains(v))
        );
        assert!(wave_envelope(&[], 1.0).is_empty());
    }

    #[test]
    fn the_wave_is_one_shape_with_fewer_points_than_bars() {
        let env: Vec<Option<f32>> = (0..400)
            .map(|k| {
                if k == 200 {
                    None
                } else {
                    Some((k % 7) as f32 / 7.0)
                }
            })
            .collect();
        let mesh = wave_mesh(&env, 0.0, WAVE_STEP, 50.0, 20.0, Color32::WHITE);
        assert!(mesh.is_valid());
        // Bars had 4 points for each pixel: 800 pixels, 3 200 points.
        let bars = 4 * (env.len() as f32 * WAVE_STEP) as usize;
        assert!(mesh.vertices.len() * 3 < bars, "{}", mesh.vertices.len());
        // Mirrored around the centre line and inside the row.
        for v in &mesh.vertices {
            assert!((30.0..=70.0).contains(&v.pos.y));
        }
        let lone = wave_mesh(
            &[None, Some(0.5), None],
            0.0,
            2.0,
            50.0,
            20.0,
            Color32::WHITE,
        );
        assert_eq!(lone.indices.len(), 6, "a lone column still shows");
    }

    #[test]
    fn a_cut_is_brought_into_view_at_the_same_zoom() {
        let at = |view: [f64; 2], cut, was| {
            let mut t = Timeline::new(100.0);
            t.view.jump(view);
            t.show_cut(cut, was);
            t.views()[1]
        };
        let old = (0.0, 100.0);
        // In view: it stays.
        assert_eq!(at([10.0, 20.0], (12.0, 30.0), old), [10.0, 20.0]);
        // Before the view and after it, with a little room.
        assert_eq!(at([50.0, 20.0], (10.0, 20.0), old), [9.0, 20.0]);
        assert_eq!(at([50.0, 20.0], (80.0, 90.0), old), [71.0, 20.0]);
        // As long as the view: all of it.
        assert_eq!(at([50.0, 20.0], (10.0, 30.0), old), [10.0, 20.0]);
        // Longer: the end that moved, with the cut beside it.
        assert_eq!(at([0.0, 20.0], (40.0, 90.0), (1.0, 90.0)), [39.0, 20.0]);
        assert_eq!(at([0.0, 20.0], (5.0, 90.0), (5.0, 15.0)), [71.0, 20.0]);
        assert_eq!(at([0.0, 20.0], (5.0, 90.0), (1.0, 90.0)), [0.0, 20.0]);
    }

    #[test]
    fn playing_elsewhere_leaves_the_cut_in_view() {
        let mut t = Timeline::new(100.0);
        t.view.jump([50.0, 20.0]);
        t.show_cut((10.0, 20.0), (0.0, 100.0));
        let shown = t.views()[1];
        t.follow_playing(60.0);
        assert_eq!(t.views()[1], shown);
        // The playhead came into it: followed again from there.
        t.follow_playing(28.0);
        t.follow_playing(29.5);
        assert!(t.views()[1][0] > 28.0);
        // Moved by hand or played anew: followed at once.
        t.show_cut((10.0, 20.0), (0.0, 100.0));
        t.follow(60.0);
        assert!(t.views()[1][0] > 50.0);
    }
}
