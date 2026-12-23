//! The timeline: ruler, thumbnails, waveforms, playhead and the two cut
//! brackets, all on one time axis, with a column of track names on the left.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Mesh, Pos2, Rect, RichText, Sense, Shape,
    Stroke, Ui, UiBuilder, pos2, vec2,
};
use framecut_core::config::WaveMode;
use framecut_core::export::TrackSetting;
use framecut_core::i18n::{self, t};
use framecut_core::process::lock;
use framecut_core::timefmt::{ruler_step, tick_label, timecode};
use framecut_core::tr;
use framecut_core::waveform;

use crate::media::{Media, ThumbKey, ThumbStore};
use crate::theme::{self, ACC, BG, DIM, MUTED, SHADE, TEXT};
use crate::widgets;

/// How far left and right of its bar (pixels) a bracket can be grabbed: as
/// wide as its grip under the mouse.
const HANDLE_HIT: f32 = 9.0;
/// Brackets stand out this far above and below the tracks.
const OVERHANG: f32 = 6.0;
const SHELF: f32 = 12.0;
const BAR: f32 = 3.0;
/// The grip on a bracket' s bar: width, height, and both under the mouse.
const GRIP: (f32, f32) = (14.0, 26.0);
const GRIP_ACTIVE: (f32, f32) = (18.0, 32.0);
const GRIP_RADIUS: u8 = 4;
/// Ruler labels are at least this far apart.
const LABEL_GAP: f64 = 80.0;
/// Ticks on the ruler: long ones with a label, short ones between them.
const MAJOR_TICK: f32 = 8.0;
const MINOR_TICK: f32 = 4.0;
/// The waveform is sampled every this many pixels.
const WAVE_STEP: f32 = 2.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
}

#[derive(Default)]
pub struct Output {
    /// The user clicked or dragged the playhead here.
    pub seek: Option<f64>,
    pub scrubbing: bool,
    /// A bracket is being dragged and sits here.
    pub handle_moved: Option<f64>,
    /// A drag (playhead or bracket) has just ended.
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

pub struct Timeline {
    pub view_start: f64,
    pub view_span: f64,
    pub drag: Drag,
    /// Each track's waveform as last drawn: made again only when the view,
    /// the track or what is read of the sound changes.
    waves: Vec<(WaveKey, std::sync::Arc<Mesh>)>,
    /// How wide ruler labels are at each step, for the current scale.
    label_rooms: Vec<(u64, bool, f64)>,
    rooms_ppp: f32,
    /// The clock the widths were measured for (frames or milliseconds).
    rooms_clock: framecut_core::timefmt::Clock,
    /// The times under the brackets as text, for the cut they were made of.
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
                header_w: 72.0,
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
                header_w: 132.0,
                strip_h: if look.fragments { 8.0 + 12.0 } else { 0.0 },
                ruler_h: 22.0,
                video_h: 48.0,
                audio_h: 40.0,
                gap: theme::TRACK_GAP,
                audio_radius: theme::R,
                times_h: 28.0,
            }
        }
    }

    /// From the top of the ruler to the first track: room for the brackets' tops.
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

/// A cut bracket `[` or `]` at `x`, from `top` to `bottom`, with a grip on
/// the middle of its bar: a rounded insert with 2 × 3 dots. Under the mouse
/// and while dragged the bar and the grip are larger.
fn bracket(painter: &egui::Painter, handle: Handle, x: f32, top: f32, bottom: f32, active: bool) {
    let color = if active { theme::hover(ACC) } else { ACC };
    let bar_w = if active { BAR + 1.0 } else { BAR };
    let bar = Rect::from_x_y_ranges((x - bar_w / 2.0)..=(x + bar_w / 2.0), top..=bottom);
    let rounding = CornerRadius::same(theme::R_BRACKET.round() as u8);
    painter.rect_filled(bar, rounding, color);
    let (from, to) = match handle {
        Handle::Start => (bar.left(), bar.left() + SHELF),
        Handle::End => (bar.right() - SHELF, bar.right()),
    };
    for y in [top, bottom - BAR] {
        painter.rect_filled(
            Rect::from_x_y_ranges(from..=to, y..=(y + BAR)),
            rounding,
            color,
        );
    }
    let grip = grip_rect(x, top, bottom, active);
    painter.rect_filled(grip, CornerRadius::same(GRIP_RADIUS), color);
    let (dx, dy, r) = if active {
        (3.0, 6.0, 1.25)
    } else {
        (2.5, 5.0, 1.0)
    };
    for col in [-dx, dx] {
        for row in [-dy, 0.0, dy] {
            painter.circle_filled(grip.center() + vec2(col, row), r, BG);
        }
    }
}

/// Where a bracket's grip is: centred on its bar, never taller than the bar
/// between its two shelves.
fn grip_rect(x: f32, top: f32, bottom: f32, active: bool) -> Rect {
    let (w, h) = if active { GRIP_ACTIVE } else { GRIP };
    let h = h.min((bottom - top - 2.0 * BAR).max(0.0));
    Rect::from_center_size(pos2(x, (top + bottom) / 2.0), vec2(w, h))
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
impl Timeline {
    pub fn new(duration: f64) -> Self {
        Self {
            view_start: 0.0,
            view_span: duration,
            drag: Drag::None,
            waves: Vec::new(),
            label_rooms: Vec::new(),
            rooms_ppp: 0.0,
            rooms_clock: Default::default(),
            times: None,
        }
    }

    pub fn fit(&mut self, duration: f64) {
        self.view_start = 0.0;
        self.view_span = duration;
    }

    fn clamp(&mut self, duration: f64, width: f32, frame: f64) {
        // Zoomed in fully, a frame is about 60 pixels wide.
        let min_span = (frame * width as f64 / 60.0).max(frame * 4.0).min(duration);
        self.view_span = self.view_span.clamp(min_span, duration);
        self.view_start = self
            .view_start
            .clamp(0.0, (duration - self.view_span).max(0.0));
    }

    /// Scrolls so that `t` is visible, used to follow playback.
    pub fn follow(&mut self, t: f64) {
        if t < self.view_start || t > self.view_start + self.view_span {
            self.view_start = t - self.view_span * 0.05;
        }
    }

    /// The timeline: ruler, the picture row and a row per audio track, the cut
    /// brackets with their times under them, and the track names on the left.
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
        let dims = Dims::new(look).fit(look.height, audio_rows);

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
        // Where the mouse scrubs: ruler and tracks. The brackets' zones lie on
        // top of it, only as high as the brackets themselves.
        let lanes = Rect::from_x_y_ranges(
            lanes_x.clone(),
            (rect.top() + dims.strip_h)..=(tracks_bottom + OVERHANG),
        );
        self.clamp(duration, width, frame);

        // Wheel: zoom around the mouse; Shift+wheel or a horizontal swipe: scroll.
        if ui.rect_contains_pointer(lanes) {
            let (scroll, zoom, shift, hover) = ui.input(|i| {
                (
                    i.smooth_scroll_delta,
                    i.zoom_delta(),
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
            if (factor - 1.0).abs() > 1e-6 {
                let x = hover.map_or(lanes.center().x, |p| p.x.clamp(lanes.left(), lanes.right()));
                let frac = ((x - left) / width) as f64;
                let anchor = self.view_start + frac * self.view_span;
                self.view_span /= factor;
                self.clamp(duration, width, frame);
                self.view_start = anchor - frac * self.view_span;
            }
            if pan_px != 0.0 {
                self.view_start -= pan_px as f64 / width as f64 * self.view_span;
            }
            self.clamp(duration, width, frame);
        }

        // Pointer: two kinds of places. The brackets can be grabbed only on
        // themselves (their bar ±8 points, from the top of their overhang to
        // its bottom); everywhere else over the ruler and the tracks a press
        // moves the playhead. Each is a widget of its own; the brackets come
        // after the scrub area, so egui gives a press on them to them.
        let t2x = |s: &Self, t: f64| left + ((t - s.view_start) / s.view_span) as f32 * width;
        let x2t = |s: &Self, x: f32| s.view_start + ((x - left) / width) as f64 * s.view_span;
        let (pressed, down, pointer) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        let scrub = ui.interact(
            lanes,
            ui.scope_id().with("timeline-scrub"),
            Sense::click_and_drag(),
        );
        let (b_top, b_bottom) = (tracks_top - OVERHANG, tracks_bottom + OVERHANG);
        let grips = handle_zones(
            (t2x(self, sel.0), t2x(self, sel.1)),
            (b_top, b_bottom),
            (left - HANDLE_HIT)..=(rect.right()),
        );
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
        // A press (or a click quicker than a frame) picks what it moves.
        if self.drag == Drag::None {
            // The left button only, as before.
            let grabbed = |r: &egui::Response| {
                (r.is_pointer_button_down_on() && (pressed || down)) || r.clicked()
            };
            if let Some((handle, _)) = grips.iter().find(|(_, r)| grabbed(r)) {
                self.drag = Drag::Handle(*handle);
            } else if grabbed(&scrub) {
                self.drag = Drag::Scrub;
            }
        }
        let hovered_handle = grips
            .iter()
            .find(|(_, r)| r.hovered())
            .map(|(handle, _)| *handle)
            .filter(|_| self.drag == Drag::None);
        if hovered_handle.is_some() || matches!(self.drag, Drag::Handle(_)) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if self.drag != Drag::None {
            // A quick click can press and release within one frame: it still counts.
            match pointer.filter(|_| down || pressed) {
                Some(p) => {
                    // Dragging past an edge scrolls the view.
                    let edge = if p.x < lanes.left() {
                        p.x - lanes.left()
                    } else if p.x > lanes.right() {
                        p.x - lanes.right()
                    } else {
                        0.0
                    };
                    if edge != 0.0 {
                        self.view_start += edge as f64 / width as f64 * self.view_span * 0.15;
                        self.clamp(duration, width, frame);
                        ui.ctx().request_repaint();
                    }
                    let t = x2t(self, p.x.clamp(lanes.left(), lanes.right())).clamp(0.0, duration);
                    match self.drag {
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

        let (vs, span) = (self.view_start, self.view_span);
        let ve = vs + span;
        let x_of = |t: f64| left + ((t - vs) / span) as f32 * width;
        let strip = Rect::from_x_y_ranges(lanes_x.clone(), rect.top()..=(rect.top() + 8.0));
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

        // Fragments: the whole file, the selected one in the accent.
        if look.fragments {
            let file = Rect::from_x_y_ranges(
                x_of(0.0).max(strip.left())..=x_of(duration).min(strip.right()),
                strip.y_range(),
            );
            painter.rect_filled(file, CornerRadius::same(4), theme::FRAGMENT);
            let active = Rect::from_x_y_ranges(
                hs.max(strip.left())..=he.min(strip.right()),
                strip.y_range(),
            );
            if active.width() > 0.0 {
                painter.rect_filled(active, CornerRadius::same(4), ACC);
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
            // The times under the brackets are written anew too.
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
            (vs, span),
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
            media.need_index(vs, ve);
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

        // Brackets.
        for (handle, x) in [(Handle::Start, hs), (Handle::End, he)] {
            if x < lanes.left() - SHELF || x > lanes.right() + SHELF {
                continue;
            }
            let active = self.drag == Drag::Handle(handle) || hovered_handle == Some(handle);
            bracket(&painter, handle, x, b_top, b_bottom, active);
        }

        // Start and end under the brackets, the length between them.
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
        // Normally the start's text begins at its bracket and the end's text ends at its own.
        // Not `clamp`: lanes narrower than the texts would make it panic.
        let within = |x: f32, low: f32, high: f32| x.min(high).max(low);
        let mut start_x = within(hs - BAR / 2.0, min_x, max_x - sw);
        let mut end_x = within(he + BAR / 2.0 - ew, min_x, max_x - ew);
        if start_x + sw + 12.0 > end_x {
            // Too close: the times move outwards.
            start_x = within(hs + BAR / 2.0 - sw, min_x, max_x - sw - ew - 12.0);
            end_x = within(he - BAR / 2.0, start_x + sw + 12.0, max_x - ew);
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

        // Track names: a click mutes; under each audio name its volume.
        let column = |top: f32, h: f32| {
            Rect::from_min_size(pos2(rect.left(), top), vec2(dims.header_w - 12.0, h))
        };
        if !look.compact {
            let mut child =
                ui.new_child(UiBuilder::new().max_rect(column(ruler.top(), ruler.height())));
            if widgets::link_sized(&mut child, t("timeline.whole"), false, theme::SIZE_CAPTION)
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
            child.spacing_mut().item_spacing.y = 2.0;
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
                    vec2(dims.header_w - 12.0, 18.0),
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

/// Where each bracket can be grabbed: its bar `x` ±[`HANDLE_HIT`] across, `y`
/// (top of the overhang to its bottom) down, cut to `clip` across. Brackets
/// closer than two zones split the room between them in the middle, so the
/// two never overlap. `None`: the bracket is out of sight.
fn handle_zones(
    x: (f32, f32),
    y: (f32, f32),
    clip: std::ops::RangeInclusive<f32>,
) -> [(Handle, Option<Rect>); 2] {
    let (hs, he) = x;
    let mid = (hs + he) / 2.0;
    let zone = |from: f32, to: f32| {
        let (from, to) = (from.max(*clip.start()), to.min(*clip.end()));
        (to > from).then(|| Rect::from_x_y_ranges(from..=to, y.0..=y.1))
    };
    [
        (
            Handle::Start,
            zone(hs - HANDLE_HIT, (hs + HANDLE_HIT).min(mid)),
        ),
        (
            Handle::End,
            zone((he - HANDLE_HIT).max(mid), he + HANDLE_HIT),
        ),
    ]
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

fn draw_thumbnails(
    painter: &egui::Painter,
    thumbs: &mut ThumbStore,
    info: &framecut_core::MediaInfo,
    lane: Rect,
    (vs, span): (f64, f64),
    duration: f64,
    hold: bool,
) {
    let (tw, th) = thumbs.size;
    let thumb_w = tw as f32 * lane.height() / th as f32;
    let pps = lane.width() as f64 / span;
    let fps = info.video.fps();
    let mut step_frames: u64 = 1;
    while (step_frames as f64 / fps) * pps < thumb_w as f64 {
        step_frames *= 2;
    }
    let slot = step_frames as f64 / fps;
    // Coarse grids show the nearest earlier keyframe: much faster to decode.
    let exact = slot < 4.0;
    let first = (vs / slot).floor().max(0.0) as u64;
    let last = ((vs + span).min(duration - 1e-6) / slot).floor().max(0.0) as u64;
    let center = vs + span / 2.0;
    let mut wanted: Vec<ThumbKey> = (first..=last).map(|i| (i * step_frames, exact)).collect();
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
    for i in first..=last {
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
    fn brackets_are_grabbed_only_on_themselves() {
        let y = (40.0, 150.0);
        let lanes = 100.0..=900.0;
        // Far apart: ±9 around each bar, from the overhang's top to its bottom.
        let [(_, start), (_, end)] = handle_zones((300.0, 600.0), y, lanes.clone());
        assert_eq!(
            start,
            Some(Rect::from_x_y_ranges(291.0..=309.0, 40.0..=150.0))
        );
        assert_eq!(
            end,
            Some(Rect::from_x_y_ranges(591.0..=609.0, 40.0..=150.0))
        );
        // At least 12 wide, and the grip under the mouse is inside the zone.
        let s = start.unwrap();
        assert!(s.width() >= 12.0);
        assert!(s.contains_rect(grip_rect(300.0, 40.0, 150.0, true)));
        // Close together: they split the room in the middle and never overlap.
        for gap in [0.0, 1.0, 5.0, 17.9] {
            let [(_, s), (_, e)] = handle_zones((500.0, 500.0 + gap), y, lanes.clone());
            let (s, e) = (s.unwrap(), e.unwrap());
            assert!(s.right() <= e.left(), "{gap}: {s:?} {e:?}");
            assert!(s.contains(pos2(499.0, 60.0)) && e.contains(pos2(501.0 + gap, 60.0)));
        }
        // Scrolled out of sight: nothing to grab.
        let [(_, s), (_, e)] = handle_zones((-50.0, 2000.0), y, lanes);
        assert!(s.is_none() && e.is_none());
    }

    #[test]
    fn the_ruler_always_scrubs() {
        // Above the brackets' tops there is room left for scrubbing in every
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
                let brackets_top = d.tracks_top() - OVERHANG;
                assert!(
                    brackets_top - scrub_top >= d.ruler_h,
                    "{compact} {fragments}"
                );
            }
        }
    }

    #[test]
    fn the_grip_sits_in_the_middle_of_the_bar() {
        let g = grip_rect(300.0, 40.0, 150.0, false);
        assert_eq!(
            (g.center(), g.size()),
            (pos2(300.0, 95.0), vec2(14.0, 26.0))
        );
        let g = grip_rect(300.0, 40.0, 150.0, true);
        assert_eq!(
            (g.center(), g.size()),
            (pos2(300.0, 95.0), vec2(18.0, 32.0))
        );
        // A short bar: the grip stays between the shelves.
        let g = grip_rect(300.0, 40.0, 60.0, true);
        assert!(g.top() >= 40.0 + BAR && g.bottom() <= 60.0 - BAR);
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
}
