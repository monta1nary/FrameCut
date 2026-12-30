//! What the export is encoded with: the encoder chosen or found, and the settings
//! an export starts with.

use super::*;

/// Where the encoders of this ffmpeg are remembered.
pub(super) fn known_path() -> Option<PathBuf> {
    Some(crate::cache_root()?.join(encoders::KNOWN_FILE))
}

/// Fills `slot` in the background: what is remembered about the encoders of
/// this ffmpeg build, or (new build, or `again`) a fresh check.
pub(super) fn look_up_encoders(
    ctx: &egui::Context,
    tools: &FfTools,
    slot: &Arc<Mutex<Option<Known>>>,
    again: bool,
) {
    let (tools, slot, ctx) = (tools.clone(), slot.clone(), ctx.clone());
    // Every test's window would try all encoders of this computer: a dozen
    // ffmpeg each, gigabytes together.
    if cfg!(test) {
        *lock(&slot) = Some(Known::default());
        return;
    }
    std::thread::spawn(move || {
        let started = Instant::now();
        let known = encoders::known(&tools, known_path().as_deref(), again, &CancelToken::new());
        crate::perf::log(format_args!(
            "encoders known in {:.0} ms ({})",
            started.elapsed().as_secs_f64() * 1000.0,
            known.version
        ));
        *lock(&slot) = Some(known);
        ctx.request_repaint();
    });
}

impl App {
    /// Whether the export copies the packets (cut on keyframes): only MP4 does.
    pub(super) fn fast(&self) -> bool {
        self.encoding_mode() == ExportMode::Fast
    }

    /// The mode as the export works: WebM and GIF always encode, so their
    /// first mode («Как исходник», «Обычный») is an encoding like «Точный».
    pub(super) fn encoding_mode(&self) -> ExportMode {
        match (self.config.output_format, self.config.mode) {
            (config::OutputFormat::Mp4, mode) | (_, mode @ ExportMode::FitSize) => mode,
            _ => ExportMode::Precise,
        }
    }

    /// The encoder for the next export: the panel's choice, else the default.
    pub(super) fn encoder_choice(&self) -> EncoderChoice {
        self.encoder_override.unwrap_or(self.config.encoder)
    }

    /// What the next export will encode with, and whether a chosen video card is missing.
    pub(super) fn resolved_encoder(&self) -> encoders::Resolved {
        // Copying encodes nothing; WebM and GIF are encoded by the processor.
        if self.config.mode == ExportMode::Fast
            || self.config.output_format != config::OutputFormat::Mp4
        {
            return encoders::Resolved {
                encoder: Encoder::Cpu,
                missing: None,
            };
        }
        encoders::resolve(
            self.encoder_choice(),
            self.config.codec,
            lock(&self.encoders).as_ref(),
        )
    }

    /// Whether the next export encodes video with the codec of the settings:
    /// not «Быстрый» (it copies), not WebM or GIF (their own codecs).
    pub(super) fn uses_codec(&self) -> bool {
        self.config.mode != ExportMode::Fast
            && self.config.output_format == config::OutputFormat::Mp4
    }

    /// AV1 asked for, and neither the video card nor this ffmpeg encodes it.
    pub(super) fn codec_missing(&self) -> bool {
        self.uses_codec()
            && !encoders::codec_available(self.config.codec, lock(&self.encoders).as_ref())
    }

    /// AV1 on the processor: slower (SVT-AV1) or very slow (libaom). `Some`
    /// with whether it is libaom.
    pub(super) fn av1_on_cpu(&self) -> Option<bool> {
        if !self.uses_codec()
            || self.config.codec != VideoCodec::Av1
            || self.resolved_encoder().encoder != Encoder::Cpu
            || self.codec_missing()
        {
            return None;
        }
        let known = lock(&self.encoders);
        Some(known.as_ref().and_then(|k| k.cpu_av1()) == Some(encoders::CPU_AV1_FALLBACK))
    }

    /// The NVIDIA driver too old for NVENC, when that is why NVENC is not
    /// used here: its version, to say so.
    pub(super) fn nvidia_too_old(&self) -> Option<String> {
        if !self.uses_codec() {
            return None;
        }
        let known = lock(&self.encoders);
        encoders::nvidia_driver_problem(known.as_ref()).map(framecut_core::nvidia::shown_version)
    }

    /// Checks the encoders again (Settings → Export → «Определить заново»).
    pub(super) fn detect_encoders_again(&mut self, ctx: &egui::Context) {
        if let Ok(tools) = &self.tools {
            *lock(&self.encoders) = None;
            look_up_encoders(ctx, tools, &self.encoders, true);
        }
    }

    /// A video card encoder failed an export: «Авто» leaves it from now on
    /// (until the next check), and the file says so.
    pub(super) fn remember_failed_encoder(&mut self, codec: VideoCodec, encoder: Encoder) {
        let mut known = lock(&self.encoders);
        let Some(known) = known.as_mut() else { return };
        if !known.failed.contains(&(codec, encoder)) {
            known.failed.push((codec, encoder));
            if let Some(path) = known_path() {
                let _ = encoders::save_known(&path, known);
            }
        }
    }

    pub(super) fn export_settings(&self, doc: &Doc) -> Settings {
        Settings {
            format: self.config.output_format,
            gif: export::GifOptions {
                fps: self.config.gif_fps,
                width: self.config.gif_width,
            },
            mode: self.config.mode,
            codec: self.config.codec,
            precise: self.config.precise,
            encoder: self.resolved_encoder().encoder,
            tuning: {
                let encoder = self.resolved_encoder().encoder;
                Tuning::for_encoder(
                    self.config.gpu_quality,
                    lock(&self.encoders).as_ref(),
                    self.config.codec,
                    encoder,
                )
            },
            fallback: self.config.hw_fallback,
            audio_mode: self.config.audio_mode,
            tracks: doc.tracks.clone(),
            size_limit_mb: self.config.size_limit_mb,
        }
    }

    pub(super) fn set_export_mode(&mut self, mode: ExportMode) {
        if mode == self.config.mode {
            return;
        }
        self.config.mode = mode;
        if self.fast()
            && let Some(doc) = &mut self.doc
            && let Some(k) = lock(&doc.media.index).keyframe_at_or_before(doc.sel.0)
        {
            doc.sel.0 = k;
        }
    }
}
