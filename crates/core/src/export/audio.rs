//! The sound of the result: which tracks are copied, mixed or encoded.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum AudioOut {
    /// Stream copy of the stream with this absolute index.
    Copy(usize),
    /// Encoded from a filter graph output.
    Encode { label: String, title: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct AudioPlan {
    pub(super) graph: Vec<String>,
    pub(super) outputs: Vec<AudioOut>,
}

pub(super) fn track_chain(
    stream: &AudioStream,
    setting: &TrackSetting,
    limit: bool,
    label: &str,
) -> String {
    // The same conversion as the preview uses, so the export sounds the same.
    let mut chain = decode::stereo_chain(stream, 48000, "fltp");
    if !setting.unchanged() {
        chain += &format!(",volume={:.3}", setting.volume);
    }
    if limit {
        chain += LIMITER;
    }
    chain + &format!("[{label}]")
}

/// Catches peaks above -0.4 dBFS without changing the overall level.
pub(super) const LIMITER: &str = ",alimiter=limit=0.95:level=0:latency=1";

pub(super) fn plan_audio(info: &MediaInfo, settings: &Settings) -> AudioPlan {
    // Re-encoding modes encode every track; only the fast mode may copy.
    let precise = settings.mode != ExportMode::Fast;
    // The precise mode's "sound" switched off: no track at all.
    let muted = settings.mode == ExportMode::Precise && !settings.precise.audio;
    let enabled: Vec<(usize, &TrackSetting)> = info
        .audio
        .iter()
        .enumerate()
        .zip(&settings.tracks)
        .filter(|(_, s)| s.enabled && !muted)
        .map(|((ordinal, _), s)| (ordinal, s))
        .collect();
    let mut plan = AudioPlan {
        graph: Vec::new(),
        outputs: Vec::new(),
    };
    match settings.audio_mode {
        AudioMode::Mix => match enabled.as_slice() {
            [] => {}
            [(k, s)] if !precise && s.unchanged() => {
                plan.outputs.push(AudioOut::Copy(info.audio[*k].index));
            }
            [(k, s)] => {
                plan.graph
                    .push(track_chain(&info.audio[*k], s, s.volume > 1.0, "mix"));
                plan.outputs.push(AudioOut::Encode {
                    label: "mix".into(),
                    title: info.audio[*k].label(*k),
                });
            }
            many => {
                for (n, (k, s)) in many.iter().enumerate() {
                    plan.graph
                        .push(track_chain(&info.audio[*k], s, false, &format!("m{n}")));
                }
                let inputs: String = (0..many.len()).map(|n| format!("[m{n}]")).collect();
                plan.graph.push(format!(
                    "{inputs}amix=inputs={}:duration=longest:normalize=0{LIMITER}[mix]",
                    many.len()
                ));
                plan.outputs.push(AudioOut::Encode {
                    label: "mix".into(),
                    title: crate::i18n::t("export.mix_title").into(),
                });
            }
        },
        AudioMode::Separate => {
            for (k, s) in enabled {
                let stream = &info.audio[k];
                if !precise && s.unchanged() {
                    plan.outputs.push(AudioOut::Copy(stream.index));
                } else {
                    let label = format!("s{k}");
                    plan.graph
                        .push(track_chain(stream, s, s.volume > 1.0, &label));
                    plan.outputs.push(AudioOut::Encode {
                        label,
                        title: stream.label(k),
                    });
                }
            }
        }
    }
    plan
}

/// Audio tracks the result will have.
pub fn audio_outputs(info: &MediaInfo, settings: &Settings) -> usize {
    plan_audio(info, settings).outputs.len()
}

/// What one audio track of the result is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOutput {
    /// Copied unchanged from this entry of [`MediaInfo::audio`].
    Copy(usize),
    /// Encoded to AAC: a mix, a track with its volume changed, or any track of
    /// a re-encoding mode.
    Encode,
}

/// The result's audio tracks, in order.
pub fn audio_layout(info: &MediaInfo, settings: &Settings) -> Vec<AudioOutput> {
    plan_audio(info, settings)
        .outputs
        .iter()
        .map(|out| match out {
            AudioOut::Copy(index) => info
                .audio
                .iter()
                .position(|a| a.index == *index)
                .map_or(AudioOutput::Encode, AudioOutput::Copy),
            AudioOut::Encode { .. } => AudioOutput::Encode,
        })
        .collect()
}
