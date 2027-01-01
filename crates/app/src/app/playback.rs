//! Playing and stepping: where Play starts and stops, J, K and L, and the picture
//! at the playhead.

use super::*;

/// How long the playhead must rest while the mouse still holds it before
/// the exact frame is decoded instead of the nearest keyframe.
pub(super) const SCRUB_REST: std::time::Duration = std::time::Duration::from_millis(200);

/// Decoded pictures kept for going back and forth, at most this much memory.
pub(super) const PREVIEW_CACHE_BYTES: usize = 256 * 1024 * 1024;

pub(super) const PREVIEW_CACHE: usize = 12;

/// How long the playhead rests after a move before playback goes on there:
/// holding ← or dragging only shows pictures, without sound.
pub(super) const RESUME_AFTER: std::time::Duration = std::time::Duration::from_millis(120);

/// Backward at 1× the stills are this far apart (beyond that, keyframes).
pub(super) const REVERSE_GRID: f64 = 0.25;

/// J or L pressed: which way, how fast, and when the cursor last moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shuttle {
    pub(super) forward: bool,
    pub(super) speed: f64,
    pub(super) last: Instant,
}

/// The next speed of L or J: the next step of the speed scale
/// (1×, 1,5×, 2×, 4×, 10×), and 10× stays.
pub(super) fn faster(speed: f64) -> f64 {
    framecut_core::speed::step_up(speed)
}

/// Where playback stops (or goes round with «Цикл»).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PlayTo {
    /// At the end of the cut.
    CutEnd,
    /// At the end of the file: started past the cut with «С текущей позиции».
    FileEnd,
}

/// Where Play starts, and where it stops. «Цикл» always goes round to the
/// cut's start. On the cut's end (where playback stops) or on its last frame
/// counts as outside it, as the file's end always did. With «Воспроизводить
/// выделенную область» off (`selection` false) the whole file plays: from the
/// playhead to the file's end, at the end from the start.
pub(super) fn play_start(
    cursor: f64,
    sel: (f64, f64),
    duration: f64,
    frame: f64,
    how: PlayStart,
    selection: bool,
) -> (f64, PlayTo) {
    if !selection {
        let from = if cursor < duration - frame - 1e-6 {
            cursor
        } else {
            0.0
        };
        return (from, PlayTo::FileEnd);
    }
    let before_end = cursor < sel.1 - frame - 1e-6;
    let inside = cursor >= sel.0 - 1e-6 && before_end;
    match how {
        PlayStart::Auto if inside => (cursor, PlayTo::CutEnd),
        PlayStart::Auto | PlayStart::CutStart => (sel.0, PlayTo::CutEnd),
        // Before the cut or in it: on through it, to its end.
        PlayStart::Playhead if before_end => (cursor, PlayTo::CutEnd),
        // Past it: on to the file's end; at the file's end, the cut again.
        PlayStart::Playhead if cursor < duration - frame - 1e-6 => (cursor, PlayTo::FileEnd),
        PlayStart::Playhead => (sel.0, PlayTo::CutEnd),
    }
}

/// Where playback stops when it goes on from `t` after the playhead was
/// moved while playing: before the cut's end it plays into the cut and stops
/// at its end; past it (or with the whole file played) on to the file's end,
/// with nothing in the way.
pub(super) fn resume_to(t: f64, sel: (f64, f64), frame: f64, selection: bool) -> PlayTo {
    if selection && t < sel.1 - frame - 1e-6 {
        PlayTo::CutEnd
    } else {
        PlayTo::FileEnd
    }
}

impl App {
    /// How positions are written for the open file: in its frames (a
    /// constant frame rate and «Формат времени» → «Кадры»), else milliseconds.
    pub(super) fn clock(&self) -> framecut_core::timefmt::Clock {
        framecut_core::timefmt::Clock {
            rate: self
                .doc
                .as_ref()
                .and_then(|d| d.media.info.video.frame_grid()),
            style: self.config.time_format,
            hours: self
                .doc
                .as_ref()
                .is_some_and(|d| d.media.info.duration >= 3600.0),
        }
    }

    /// Moves the cursor. Playback under way stops; with «Продолжать
    /// воспроизведение после перемотки» it goes on from the new place once
    /// the playhead rests (see [`Self::update_resume`]).
    pub(super) fn seek(&mut self, t: f64) {
        let resume = self.config.resume_after_seek;
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            self.player.stop();
            if resume {
                doc.resume = Some(Instant::now());
            }
        } else if doc.resume.is_some() {
            // Still moving: the rest starts again.
            doc.resume = Some(Instant::now());
        }
        doc.cursor = t.clamp(0.0, doc.media.info.duration);
        doc.override_time = None;
        doc.media.need_index(doc.cursor - 5.0, doc.cursor + 5.0);
        doc.timeline.follow(doc.cursor);
    }

    pub(super) fn step(&mut self, frames: isize) {
        let Some(doc) = &self.doc else { return };
        let fd = doc.media.info.video.frame_duration();
        let base = doc.override_time.unwrap_or(doc.cursor);
        let t = lock(&doc.media.index)
            .step(base, frames)
            .unwrap_or(base + frames as f64 * fd);
        self.seek(t);
    }

    /// How many frames «Кадр назад» and «Кадр вперёд» move (Settings → Playback).
    pub(super) fn frame_step(&self) -> isize {
        self.config.frame_step.clamp(1, 100) as isize
    }

    /// Space or the play button: at the switch's speed, whatever L did.
    pub(super) fn toggle_play(&mut self) {
        self.stop_shuttle();
        // Playback waiting to go on after a move counts as playing: paused.
        if let Some(doc) = &mut self.doc
            && doc.resume.take().is_some()
        {
            return;
        }
        if !self.player.is_playing() {
            self.player.set_speed(self.speed);
        }
        self.play_pause();
    }

    /// The speed playback goes at: L's, else the switch's.
    pub(super) fn play_speed(&self) -> f64 {
        match self.shuttle {
            Some(s) if s.forward => s.speed,
            _ => self.speed,
        }
    }

    /// Backward (J) at this speed, if so.
    pub(super) fn reverse_speed(&self) -> Option<f64> {
        self.shuttle.filter(|s| !s.forward).map(|s| s.speed)
    }

    /// The slider or the field: 0.1×–10×. Playing goes on at once at the new speed.
    pub(super) fn set_speed(&mut self, speed: f64) {
        self.speed = framecut_core::speed::fit(speed);
        self.stop_shuttle();
        self.apply_speed();
    }

    /// Ends J or L; playback in progress keeps going at the switch's speed.
    pub(super) fn stop_shuttle(&mut self) {
        self.shuttle = None;
        if let Some(doc) = &mut self.doc {
            doc.reverse = None;
        }
    }

    /// Playback goes on at [`Self::play_speed`]: a playing session at another
    /// speed is replaced where it stands.
    pub(super) fn apply_speed(&mut self) {
        let speed = self.play_speed();
        if self.player.speed() == speed {
            return;
        }
        self.player.set_speed(speed);
        self.replay();
    }

    /// Playback under way goes on where it stands with a new decoder: at
    /// the player's speed and the preview's size and quality as they are now.
    pub(super) fn replay(&mut self) {
        if !self.player.is_playing() || self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        if let Some(t) = self.player.pause() {
            doc.cursor = t.min(doc.media.info.duration);
        }
        let info = doc.media.info.clone();
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player
            .play(tools, &info, doc.cursor, out, &doc.gains(), Some(bounds));
    }

    /// «Качество предпросмотра» changed, or «Авто» stepped: the pictures
    /// kept are of the old size and go; the one at the cursor is decoded
    /// again, and playback under way goes on there at the new size.
    pub(super) fn follow_preview_quality(&mut self) {
        let quality = self.config.preview_quality;
        let playing = self.player.is_playing();
        let Some(doc) = &mut self.doc else { return };
        if doc.quality == quality {
            return;
        }
        trace!("ui: preview quality {:?} -> {quality:?}", doc.quality);
        doc.quality = quality;
        doc.auto = preview::AutoQuality::default();
        doc.pictures.clear();
        if !playing {
            doc.requested = None;
            doc.shown = None;
        }
        self.replay();
    }

    /// L: forward, one step of the speed scale faster with each press while
    /// it plays (1×, 1,5×, 2×, 4×, 10×); playing at the slider's speed, the
    /// step above it.
    pub(super) fn shuttle_forward(&mut self) {
        if let Some(doc) = &mut self.doc
            && doc.resume.take().is_some()
        {
            // Waiting to go on after a move: L goes on at once.
            let t = doc.cursor;
            self.play_from(t);
        }
        let speed = match self.shuttle {
            Some(s) if s.forward && self.player.is_playing() => faster(s.speed),
            None if self.player.is_playing() => faster(self.speed),
            _ => 1.0,
        };
        if let Some(doc) = &mut self.doc {
            doc.reverse = None;
        }
        self.shuttle = Some(Shuttle {
            forward: true,
            speed,
            last: Instant::now(),
        });
        if self.player.is_playing() {
            self.apply_speed();
        } else {
            self.player.set_speed(speed);
            self.play_pause();
        }
    }

    /// J: backward, faster with each press, as stills without sound.
    pub(super) fn shuttle_backward(&mut self) {
        if let Some(doc) = &mut self.doc {
            doc.resume = None;
        }
        let speed = match self.shuttle {
            Some(s) if !s.forward => faster(s.speed),
            _ => 1.0,
        };
        if self.player.is_playing() {
            self.play_pause();
        }
        let Some(doc) = &mut self.doc else { return };
        if doc.cursor <= 0.0 {
            return;
        }
        doc.reverse = Some(speed);
        self.shuttle = Some(Shuttle {
            forward: false,
            speed,
            last: Instant::now(),
        });
    }

    /// K: pause, and J or L are over.
    pub(super) fn pause_shuttle(&mut self) {
        self.stop_shuttle();
        if let Some(doc) = &mut self.doc {
            doc.resume = None;
        }
        if self.player.is_playing() {
            self.play_pause();
        }
        self.player.set_speed(self.speed);
    }

    /// Backward playback: the cursor moves back with the clock and stops at
    /// the file's start.
    pub(super) fn update_reverse(&mut self, ctx: &egui::Context) {
        let Some(sh) = self.shuttle.filter(|s| !s.forward) else {
            return;
        };
        let Some(doc) = &mut self.doc else {
            self.shuttle = None;
            return;
        };
        if self.player.is_playing() || doc.scrubbing || doc.timeline.drag != timeline::Drag::None {
            self.stop_shuttle();
            return;
        }
        let now = Instant::now();
        let back = now.duration_since(sh.last).as_secs_f64() * sh.speed;
        doc.cursor = (doc.cursor - back).max(0.0);
        doc.override_time = None;
        doc.media.need_index(doc.cursor - 10.0, doc.cursor + 1.0);
        doc.timeline.follow_playing(doc.cursor);
        if doc.cursor <= 0.0 {
            self.stop_shuttle();
        } else {
            self.shuttle = Some(Shuttle { last: now, ..sh });
            ctx.request_repaint_after(anim::frame_interval(ctx));
        }
    }

    /// Plays or pauses at the player's speed as it is.
    pub(super) fn play_pause(&mut self) {
        trace!("ui: play/pause pressed");
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            if let Some(t) = self.player.pause() {
                doc.cursor = t.min(doc.media.info.duration);
            }
            // The picture stays: it is the frame at the cursor already. When
            // it was decoded smaller for playback, the same frame is decoded
            // again at the preview's full size; the small one shows meanwhile.
            let key = lock(&doc.media.index)
                .frame_at(doc.cursor)
                .map_or(ms(doc.cursor), ms);
            let still = doc.still_out().size;
            let full = doc.texture.as_ref().is_some_and(|t| {
                let [w, h] = t.resolution();
                (w as u32, h as u32) == still
            });
            doc.shown = full.then_some((key, Seek::Exact));
            doc.requested = doc.shown;
            return;
        }
        let Ok(tools) = &self.tools else { return };
        let info = doc.media.info.clone();
        // Outside the cut (or on its end) from its start; the cut's end stops it.
        let (from, to) = play_start(
            doc.cursor,
            doc.sel,
            info.duration,
            info.video.frame_duration(),
            self.config.play_start,
            self.config.play_selection,
        );
        doc.cursor = from;
        doc.play_to = to;
        doc.override_time = None;
        doc.timeline.follow(from);
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player
            .play(tools, &info, from, out, &doc.gains(), Some(bounds));
    }

    /// Playback from `t`, where the playhead was moved to while playing: it
    /// does not jump to the cut's start, and stops where [`resume_to`] says.
    pub(super) fn play_from(&mut self, t: f64) {
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        let info = doc.media.info.clone();
        let t = t.clamp(0.0, info.duration);
        doc.cursor = t;
        doc.play_to = resume_to(
            t,
            doc.sel,
            info.video.frame_duration(),
            self.config.play_selection,
        );
        doc.override_time = None;
        doc.timeline.follow(t);
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player.stop();
        self.player
            .play(tools, &info, t, out, &doc.gains(), Some(bounds));
    }

    /// Playback that was under way when the playhead moved goes on from
    /// there once the playhead has rested [`RESUME_AFTER`] and the mouse is
    /// let go (while dragging, pictures without sound).
    pub(super) fn update_resume(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        let Some(since) = doc.resume else { return };
        if !self.config.resume_after_seek {
            doc.resume = None;
            return;
        }
        if doc.scrubbing || doc.timeline.drag == timeline::Drag::Scrub {
            doc.resume = Some(Instant::now());
            ctx.request_repaint_after(RESUME_AFTER);
            return;
        }
        let left = RESUME_AFTER.saturating_sub(since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        doc.resume = None;
        let t = doc.cursor;
        self.play_from(t);
        ctx.request_repaint();
    }

    /// Starts decoding where the cursor rests, so that Play needs no wait.
    pub(super) fn prepare_playback(&mut self, ctx: &egui::Context) {
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        // While the cursor moves nothing is prepared: it would be replaced at once.
        let busy = doc.scrubbing || doc.timeline.drag != timeline::Drag::None;
        // Also without focus or behind another window: the first click on
        // Play often is the one that brings the window forward. Only after a
        // long time minimized is nothing held (see `unload_when_idle`).
        if self.player.is_playing() || busy || self.unloaded {
            doc.settled.reset();
            return;
        }
        // Where Play will start: outside the cut that is the cut's start (it
        // moves with «[»), not the cursor.
        let info = &doc.media.info;
        let (from, _) = play_start(
            doc.cursor,
            doc.sel,
            info.duration,
            info.video.frame_duration(),
            self.config.play_start,
            self.config.play_selection,
        );
        let left = doc.settled.left(from, Instant::now());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        // The decoder kept warm for Play starts after the first picture, so
        // as not to hold it up (at most [`media::AFTER_FIRST_FRAME`] later).
        let waited = doc.media.opened.elapsed();
        if !doc.media.first_frame.is_open() && waited < media::AFTER_FIRST_FRAME {
            ctx.request_repaint_after(media::AFTER_FIRST_FRAME - waited);
            return;
        }
        let out = doc.play_out();
        let _kept = self.player.prepare(tools, info, from, out, &doc.gains());
    }

    pub(super) fn set_in(&mut self) {
        let fast = self.fast();
        let Some(doc) = &mut self.doc else { return };
        let (duration, fd) = (
            doc.media.info.duration,
            doc.media.info.video.frame_duration(),
        );
        let mut s = doc.cursor;
        if fast {
            doc.media.need_index(s - 10.0, s + 1.0);
            if let Some(k) = lock(&doc.media.index).keyframe_at_or_before(s) {
                s = k;
            }
        }
        doc.sel.0 = s;
        if doc.sel.1 < s + fd {
            doc.sel.1 = duration;
        }
        // Snapped to an earlier keyframe: show where the cut really begins.
        doc.override_time = (s < doc.cursor).then_some(s);
    }

    pub(super) fn set_out(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let fd = doc.media.info.video.frame_duration();
        let e = doc.cursor;
        if e < doc.sel.0 + fd {
            doc.sel.0 = 0.0;
        }
        doc.sel.1 = e.max(doc.sel.0 + fd).min(doc.media.info.duration);
        doc.override_time = None;
    }

    /// The cut as it is now goes into its file's history: another one than
    /// before is a step. One being dragged is taken once it is let go.
    pub(super) fn note_cut(&mut self) {
        if let Some(doc) = &mut self.doc
            && !doc.timeline.drag.moves_cut()
        {
            doc.history.note(doc.sel);
        }
    }

    /// Whether the cut's changes can be undone now: nothing is being dragged
    /// and nothing is open over the window.
    pub(super) fn can_undo(&self, ctx: &egui::Context) -> bool {
        let dragging = ctx.input(|i| i.pointer.any_down())
            || self
                .doc
                .as_ref()
                .is_some_and(|d| d.timeline.drag != timeline::Drag::None);
        !dragging && !self.settings_open && !self.wants_card() && !egui::Popup::is_any_open(ctx)
    }

    /// Ctrl+Z: the cut as it was before its last change, in view on the
    /// timeline; `back`: the change undone comes back. The playhead stays.
    pub(super) fn undo_cut(&mut self, back: bool) {
        self.note_cut();
        let Some(doc) = &mut self.doc else { return };
        let cut = if back {
            doc.history.redo()
        } else {
            doc.history.undo()
        };
        let Some(cut) = cut else { return };
        let was = std::mem::replace(&mut doc.sel, cut);
        // The preview showed the end moved last: back to the playhead.
        doc.override_time = None;
        doc.timeline.show_cut(cut, was);
    }

    /// Keeps the still preview showing the right frame.
    pub(super) fn update_still(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        let playing = self.player.is_playing();
        while let Some(result) = doc.media.frames.try_recv() {
            let r = result.request;
            let current = doc.requested == Some((r.key, r.seek));
            let moving =
                doc.scrubbing || doc.timeline.drag != timeline::Drag::None || doc.reverse.is_some();
            if !playing && (current || moving) {
                trace!("ui: still frame shown ({:?})", r.seek);
                doc.show_picture(ctx, &result.picture);
                doc.shown = Some((r.key, r.seek));
                doc.media.first_frame_shown();
            }
            doc.pictures.retain(|(k, s, _)| (*k, *s) != (r.key, r.seek));
            doc.pictures.push_back((r.key, r.seek, result.picture));
            while doc.pictures.len() > PREVIEW_CACHE
                || doc
                    .pictures
                    .iter()
                    .map(|(_, _, p)| p.rgba.len())
                    .sum::<usize>()
                    > PREVIEW_CACHE_BYTES
            {
                doc.pictures.pop_front();
            }
        }
        // Not before the preview has measured itself: its size is unknown.
        if playing || doc.still_size == (0, 0) {
            return;
        }

        let t = doc.override_time.unwrap_or(doc.cursor);
        let held = doc.scrubbing || doc.timeline.drag.moves_cut();
        // Keyframes while the mouse moves; the exact frame once it has rested
        // 200 ms in one place, still held.
        if doc.rest.0 != ms(t) {
            doc.rest = (ms(t), Instant::now());
        }
        let rested = doc.rest.1.elapsed();
        let dragging = held && rested < SCRUB_REST;
        if dragging {
            ctx.request_repaint_after(SCRUB_REST - rested);
        }
        let (key, seek, at) = {
            let index = lock(&doc.media.index);
            if let Some(speed) = doc.reverse
                && speed < 2.0
            {
                // Backward at 1×: exact frames on a coarse grid.
                let g = (t / REVERSE_GRID).floor() * REVERSE_GRID;
                match index.frame_at(g) {
                    Some(f) => (ms(f), Seek::Exact, (f - 0.0005).max(0.0)),
                    None => (ms(g), Seek::Exact, g),
                }
            } else if dragging || doc.reverse.is_some() {
                // While the mouse moves, keyframes: they decode many times faster.
                match index.keyframe_at_or_before(t) {
                    // Just before the keyframe: Keyframe seeks give the first one at or after.
                    Some(k) => (ms(k), Seek::Keyframe, (k - 0.0005).max(0.0)),
                    None => (ms(t), Seek::Keyframe, t),
                }
            } else {
                match index.frame_at(t) {
                    // Just before the frame's timestamp, so rounding cannot skip it.
                    Some(f) => (ms(f), Seek::Exact, (f - 0.0005).max(0.0)),
                    None => (ms(t), Seek::Exact, t),
                }
            }
        };
        if doc.shown == Some((key, seek))
            || (seek == Seek::Keyframe && doc.shown == Some((key, Seek::Exact)))
        {
            return;
        }
        let cached = doc
            .pictures
            .iter()
            .position(|(k, s, _)| *k == key && (*s == seek || *s == Seek::Exact));
        if let Some(i) = cached {
            let (k, s, picture) = doc.pictures.remove(i).expect("index is valid");
            doc.show_picture(ctx, &picture);
            doc.shown = Some((k, s));
            doc.pictures.push_back((k, s, picture));
            return;
        }
        if doc.requested != Some((key, seek)) {
            doc.requested = Some((key, seek));
            let out = doc.still_out();
            if !doc.media.first_frame.is_open() && doc.requested.is_none() {
                crate::perf::log(format_args!(
                    "open: first_frame_requested at {:.0} ms, {}x{} ({:?})",
                    doc.media.opened.elapsed().as_secs_f64() * 1000.0,
                    out.size.0,
                    out.size.1,
                    seek
                ));
            }
            doc.media.frames.request(FrameRequest {
                key,
                t: at,
                seek,
                out,
            });
        }
    }

    pub(super) fn update_playback(&mut self, ctx: &egui::Context) {
        let hidden = self.hidden;
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            // The cut or «Цикл» may change while it plays.
            self.player.set_bounds(Some(
                doc.bounds(self.config.loop_playback, self.config.play_selection),
            ));
        }
        let duration = doc.media.info.duration;
        let tick = if hidden {
            self.player.tick_unseen(duration)
        } else {
            self.player.tick(duration)
        };
        let Some(tick) = tick else {
            doc.auto.pause();
            return;
        };
        if hidden {
            // Whether pictures would have come in time is not known.
            doc.auto.pause();
        } else if doc.quality == config::PreviewQuality::Auto
            && !tick.ended
            && doc.auto.update(tick.late, Instant::now())
        {
            let out = doc.play_out();
            framecut_core::applog::info(format_args!(
                "preview: frames {}, playback now at {}x{} ({:?})",
                if tick.late { "late" } else { "keep up" },
                out.size.0,
                out.size.1,
                doc.auto.step
            ));
            crate::perf::log(format_args!(
                "preview quality auto: {:?}, {}x{}",
                doc.auto.step, out.size.0, out.size.1
            ));
            doc.pictures.clear();
            self.replay();
            ctx.request_repaint();
            return;
        }
        if tick.wrapped {
            // «Цикл» went round to the cut's start: from now on the cut's end
            // stops it (the file's, when the whole file plays).
            doc.play_to = if self.config.play_selection {
                PlayTo::CutEnd
            } else {
                PlayTo::FileEnd
            };
        }
        doc.cursor = tick.position;
        doc.timeline.follow_playing(doc.cursor);
        if let Some(picture) = tick.picture {
            doc.show_picture(ctx, &picture);
            doc.media.first_frame_shown();
        }
        let (start, end) = doc.sel;
        if !tick.ended {
            ctx.request_repaint_after(if hidden {
                anim::PROGRESS_EVERY
            } else {
                anim::frame_interval(ctx)
            });
        } else if self.config.loop_playback && end > start {
            // «Цикл», but the next round was not ready (it is decoded ahead,
            // so only when decoding failed): start the cut anew.
            self.player.stop();
            doc.cursor = if self.config.play_selection {
                start
            } else {
                0.0
            };
            doc.shown = None;
            self.play_pause();
            ctx.request_repaint();
        } else {
            // Stopped at the end of the cut: the playhead stays on it, and
            // the next Play starts the cut again (at the switch's speed).
            self.player.stop();
            self.shuttle = None;
            self.player.set_speed(self.speed);
            if doc.play_to == PlayTo::CutEnd {
                doc.cursor = end;
            }
            doc.shown = None;
        }
    }
}
