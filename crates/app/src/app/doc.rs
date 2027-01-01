//! The open file: its tracks, the cut, the playhead and the pictures shown, and
//! what is kept of it when another one is opened.

use super::history::{Cut, History};
use super::*;

/// A new preview size is taken once the panel stays that size this long.
pub(super) const PREVIEW_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

pub(super) fn ms(t: f64) -> i64 {
    (t * 1000.0).round() as i64
}

/// The open file and what the user did with it.
pub(super) struct Doc {
    pub(super) media: Media,
    pub(super) tracks: Vec<TrackSetting>,
    pub(super) cursor: f64,
    pub(super) sel: (f64, f64),
    /// The changes of the cut, to undo them.
    pub(super) history: History,
    pub(super) timeline: Timeline,
    /// Show this time instead of the cursor (a handle was moved).
    pub(super) override_time: Option<f64>,
    pub(super) scrubbing: bool,
    pub(super) texture: Option<TextureHandle>,
    pub(super) shown: Option<(i64, Seek)>,
    pub(super) requested: Option<(i64, Seek)>,
    pub(super) pictures: VecDeque<(i64, Seek, Picture)>,
    pub(super) still_size: (u32, u32),
    /// The size the preview asks for now, and since when; `still_size`
    /// follows once it settles (see [`PREVIEW_SETTLE`]).
    pub(super) size_wanted: Option<((u32, u32), Instant)>,
    /// Where Play would start (the cursor, or outside the cut its start) and
    /// since when; playback is prepared there once it has stayed a moment.
    pub(super) settled: player::Settle,
    /// Where the playback under way stops.
    pub(super) play_to: PlayTo,
    /// Playing backward (J) at this speed: stills, no sound.
    pub(super) reverse: Option<f64>,
    /// Playback was under way when the playhead was moved: it goes on from
    /// the new place once the playhead has rested since this moment (and the
    /// mouse is let go), see [`RESUME_AFTER`].
    pub(super) resume: Option<Instant>,
    /// Where the playhead last stopped while dragged, and since when: after
    /// [`SCRUB_REST`] there the exact frame is decoded.
    pub(super) rest: (i64, Instant),
    /// «Качество предпросмотра» the pictures kept were decoded with.
    pub(super) quality: config::PreviewQuality,
    /// Where «Авто» stands while playing.
    pub(super) auto: preview::AutoQuality,
}

/// What is kept of a file left for another one in this run.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub(super) cursor: f64,
    pub(super) sel: (f64, f64),
    pub(super) tracks: Vec<TrackSetting>,
    pub(super) history: History,
}

impl Kept {
    /// What `doc` has chosen.
    pub(super) fn of(doc: &Doc) -> Self {
        // Left in the middle of a drag: that is a step too.
        let mut history = doc.history.clone();
        history.note(doc.sel);
        Kept {
            cursor: doc.cursor,
            sel: doc.sel,
            tracks: doc.tracks.clone(),
            history,
        }
    }

    /// Put back in a file `duration` long with `tracks` audio tracks: the cut
    /// and the playhead within it, the tracks when they are still as many,
    /// the changes of the cut when each of them still fits.
    /// `None` when it no longer fits (the file was changed meanwhile).
    pub(super) fn fitted(&self, duration: f64, tracks: usize) -> Option<Kept> {
        let fits = |(a, b): Cut| a >= 0.0 && b <= duration + 1e-6 && b > a;
        if !fits(self.sel) {
            return None;
        }
        let sel = (self.sel.0, self.sel.1.min(duration));
        Some(Kept {
            cursor: self.cursor.clamp(0.0, duration),
            sel,
            tracks: if self.tracks.len() == tracks {
                self.tracks.clone()
            } else {
                vec![TrackSetting::default(); tracks]
            },
            history: if self.history.all(fits) {
                self.history.clone()
            } else {
                History::new(sel)
            },
        })
    }
}

impl Doc {
    /// The preview is `wanted` pixels now. The first size is taken at once;
    /// later ones once the panel has stayed that size for [`PREVIEW_SETTLE`],
    /// and then the picture at the cursor is decoded again at that size.
    pub(super) fn resize_preview(
        &mut self,
        ctx: &egui::Context,
        wanted: (u32, u32),
        playing: bool,
    ) {
        if wanted == self.still_size {
            self.size_wanted = None;
            return;
        }
        if self.still_size == (0, 0) {
            self.still_size = wanted;
            return;
        }
        match self.size_wanted {
            Some((size, since)) if size == wanted => {
                let left = PREVIEW_SETTLE.saturating_sub(since.elapsed());
                if !left.is_zero() {
                    ctx.request_repaint_after(left);
                    return;
                }
            }
            _ => {
                self.size_wanted = Some((wanted, Instant::now()));
                ctx.request_repaint_after(PREVIEW_SETTLE);
                return;
            }
        }
        self.still_size = wanted;
        self.size_wanted = None;
        // The pictures kept are of the old size: the one at the cursor is
        // made again (while playing, the next playback takes the new size).
        self.pictures.clear();
        if !playing {
            self.requested = None;
            self.shown = None;
        }
    }

    /// The preview area in the screen's pixels, as far as it is known.
    pub(super) fn area(&self) -> (u32, u32) {
        if self.still_size == (0, 0) {
            (1920, 1920)
        } else {
            self.still_size
        }
    }

    /// How pictures are decoded while playing: see [`preview::play_out`].
    pub(super) fn play_out(&self) -> decode::Out {
        preview::play_out(self.quality, self.auto.step, &self.media.info, self.area())
    }

    /// How the picture on pause is decoded: see [`preview::still_out`].
    pub(super) fn still_out(&self) -> decode::Out {
        preview::still_out(self.quality, &self.media.info, self.area())
    }

    /// Where the playback under way stops, and with «Цикл» where it goes on
    /// from: the cut's start, or the file's when the whole file plays.
    pub(super) fn bounds(&self, looping: bool, selection: bool) -> Bounds {
        Bounds {
            until: match self.play_to {
                PlayTo::CutEnd => self.sel.1,
                PlayTo::FileEnd => self.media.info.duration,
            },
            again: looping.then_some(if selection { self.sel.0 } else { 0.0 }),
        }
    }

    pub(super) fn gains(&self) -> Vec<f32> {
        self.tracks
            .iter()
            .map(|t| if t.enabled { t.volume } else { 0.0 })
            .collect()
    }

    pub(super) fn show_picture(&mut self, ctx: &egui::Context, picture: &Picture) {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [picture.width as usize, picture.height as usize],
            &picture.rgba,
        );
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
        }
    }
}
