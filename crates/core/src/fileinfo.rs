//! «Инфо о файле»: what ffprobe told about the open file, as rows of the
//! window and as text for the clipboard, and what to do for the file to play
//! everywhere. Codec names stay as they are in every language.

use crate::i18n::{self, t};
use crate::probe::{Container, DynamicRange, MediaInfo, Pacing};
use crate::{remux, tr};

/// A row's dot: fine, or may cause trouble somewhere. No red: nothing here
/// stops the program from working with the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Fine,
    Caution,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub health: Option<Health>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

/// What the «Совместимость» block offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advice {
    /// Plays in Discord and browsers as it is.
    Compatible,
    /// Fine inside, only the container is not: «Конвертировать в MP4».
    Remux,
    /// HEVC, 10-bit, HDR, a variable frame rate or another codec: «Точный».
    Precise,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub sections: Vec<Section>,
    pub advice: Advice,
    /// The block's text.
    pub advice_text: String,
}

/// How the frames are spaced: known, not known, or still being found out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacingState {
    Finding,
    Known(Option<Pacing>),
}

fn row(label: &str, value: impl Into<String>, health: Option<Health>) -> Row {
    Row {
        label: label.to_string(),
        value: value.into(),
        health,
    }
}

fn fine_if(ok: bool) -> Option<Health> {
    Some(if ok { Health::Fine } else { Health::Caution })
}

/// "59,94", "30", "23,976".
fn rate_text(fps: f64) -> String {
    i18n::decimal_trimmed(fps, 3)
}

/// "12,4 Мбит/с", "320 кбит/с".
pub fn bitrate_text(bits_per_second: f64) -> String {
    if bits_per_second >= 1_000_000.0 {
        tr!(
            "info.mbps",
            value = i18n::decimal_trimmed(bits_per_second / 1_000_000.0, 1)
        )
    } else {
        tr!(
            "info.kbps",
            value = (bits_per_second / 1000.0).round() as u64
        )
    }
}

/// "моно", "стерео", "5.1", "4 кан.".
fn channels_text(channels: u32) -> String {
    match channels {
        1 => t("info.mono").to_string(),
        2 => t("info.stereo").to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => tr!("info.channels", n = n),
    }
}

/// "1:02:03" or "2:05,4".
fn duration_text(seconds: f64) -> String {
    let s = seconds.max(0.0);
    let (h, m) = ((s / 3600.0) as u64, ((s % 3600.0) / 60.0) as u64);
    let rest = s % 60.0;
    if h > 0 {
        format!("{h}:{m:02}:{:02}", rest as u64)
    } else {
        format!("{m}:{}", i18n::decimal(rest, 1).pad_left(4))
    }
}

trait PadLeft {
    fn pad_left(self, width: usize) -> String;
}

impl PadLeft for String {
    /// "5,4" → "05,4": seconds under ten get their zero.
    fn pad_left(self, width: usize) -> String {
        if self.chars().count() < width {
            format!("{}{self}", "0".repeat(width - self.chars().count()))
        } else {
            self
        }
    }
}

/// What the file is like and what to do with it. `size`: the file's bytes,
/// when ffprobe did not give them.
pub fn report(info: &MediaInfo, pacing: PacingState, size: Option<u64>) -> Report {
    let v = &info.video;
    let container = info.container();
    let hevc = v.codec == "hevc";
    let deep = v.is_high_bit_depth();
    let range = v.dynamic_range();
    let hdr = range != DynamicRange::Sdr;
    let variable = pacing == PacingState::Known(Some(Pacing::Variable));

    let mut file = vec![row(
        t("info.container"),
        container.label(),
        fine_if(container == Container::Mp4),
    )];
    file.push(row(t("info.duration"), duration_text(info.duration), None));
    if let Some(bytes) = info.size.or(size) {
        file.push(row(t("info.size"), i18n::size(bytes), None));
    }
    if let Some(rate) = info.bit_rate.filter(|b| *b > 0.0) {
        file.push(row(t("info.total_bitrate"), bitrate_text(rate), None));
    }

    let codec = match v.profile.trim() {
        "" => remux::codec_label(&v.codec),
        profile => format!("{} ({profile})", remux::codec_label(&v.codec)),
    };
    let (w, h) = v.display_size();
    let pace = match pacing {
        PacingState::Finding => t("info.finding").to_string(),
        PacingState::Known(Some(Pacing::Constant)) => t("info.constant").to_string(),
        PacingState::Known(Some(Pacing::Variable)) => t("info.variable").to_string(),
        PacingState::Known(None) => t("info.pacing_unknown").to_string(),
    };
    let rate_health = match pacing {
        PacingState::Known(Some(Pacing::Variable)) => Some(Health::Caution),
        PacingState::Known(Some(Pacing::Constant)) => Some(Health::Fine),
        _ => None,
    };
    let mut video = vec![
        row(t("info.codec"), codec, fine_if(!hevc && v.codec == "h264")),
        row(t("info.resolution"), format!("{w} × {h}"), None),
        row(
            t("info.frame_rate"),
            tr!(
                "info.fps",
                fps = rate_text(v.average_fps.max(v.fps())),
                pacing = pace
            ),
            rate_health,
        ),
    ];
    if let Some(rate) = v.bit_rate.filter(|b| *b > 0.0) {
        video.push(row(t("info.bitrate"), bitrate_text(rate), None));
    }
    let depth = match v.pix_fmt.as_str() {
        "" => tr!("info.bits", bits = v.bit_depth()),
        pix => format!("{} · {pix}", tr!("info.bits", bits = v.bit_depth())),
    };
    video.push(row(t("info.color_depth"), depth, fine_if(!deep)));
    let range_text = match range {
        DynamicRange::Sdr => "SDR",
        DynamicRange::HdrPq => "HDR (PQ)",
        DynamicRange::HdrHlg => "HDR (HLG)",
    };
    video.push(row(t("info.dynamic_range"), range_text, fine_if(!hdr)));

    let audio = if info.audio.is_empty() {
        vec![row(t("info.no_sound"), "", None)]
    } else {
        info.audio
            .iter()
            .enumerate()
            .map(|(k, a)| {
                let mut parts = vec![remux::codec_label(&a.codec)];
                if a.sample_rate > 0 {
                    parts.push(tr!(
                        "info.khz",
                        value = i18n::decimal_trimmed(a.sample_rate as f64 / 1000.0, 1)
                    ));
                }
                if a.channels > 0 {
                    parts.push(channels_text(a.channels));
                }
                let mut name: Vec<String> = a
                    .title
                    .iter()
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
                    .collect();
                if let Some(lang) = a.language.as_ref().filter(|l| !l.is_empty() && *l != "und") {
                    name.push(format!("({lang})"));
                }
                if !name.is_empty() {
                    parts.push(name.join(" "));
                }
                row(&tr!("info.track", n = k + 1), parts.join(" · "), None)
            })
            .collect()
    };

    let sections = vec![
        Section {
            title: t("info.file").into(),
            rows: file,
        },
        Section {
            title: t("info.video").into(),
            rows: video,
        },
        Section {
            title: t("info.audio").into(),
            rows: audio,
        },
    ];

    let playable_sound = info
        .audio
        .iter()
        .all(|a| ["aac", "mp3"].contains(&a.codec.as_str()));
    let plain_video = v.codec == "h264" && !deep && !hdr && !variable;
    let (advice, advice_text) = if !plain_video {
        let mut why = Vec::new();
        if hevc {
            why.push("HEVC".to_string());
        } else if v.codec != "h264" {
            why.push(remux::codec_label(&v.codec));
        }
        if deep {
            why.push(tr!("info.bits", bits = v.bit_depth()));
        }
        if hdr {
            why.push("HDR".to_string());
        }
        if variable {
            why.push(t("info.variable_short").to_string());
        }
        let mut text = tr!("info.advice_precise", what = why.join(", "));
        if hdr {
            text = format!("{text} {}", t("info.advice_hdr"));
        }
        (Advice::Precise, text)
    } else if container == Container::Mp4 && playable_sound {
        (Advice::Compatible, t("info.advice_ok").to_string())
    } else if remux::plan(info, true).is_ok() {
        (
            Advice::Remux,
            tr!("info.advice_remux", container = container.label()),
        )
    } else {
        (
            Advice::Precise,
            tr!("info.advice_precise", what = container.label()),
        )
    };
    Report {
        sections,
        advice,
        advice_text,
    }
}

/// The report as text: «Копировать».
pub fn summary(info: &MediaInfo, report: &Report) -> String {
    let mut out = vec![
        info.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    ];
    for section in &report.sections {
        out.push(String::new());
        out.push(section.title.clone());
        for r in &section.rows {
            out.push(if r.value.is_empty() {
                r.label.clone()
            } else {
                format!("{}: {}", r.label, r.value)
            });
        }
    }
    out.push(String::new());
    out.push(format!(
        "{}: {}",
        t("info.compatibility"),
        report.advice_text
    ));
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;
    use crate::probe::{AudioStream, VideoStream};
    use std::path::PathBuf;

    fn info(container: &str, codec: &str, pix: &str, transfer: &str, audio: &[&str]) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from(format!(
                "клип.{}",
                if container.starts_with("mov") {
                    "mp4"
                } else {
                    "mkv"
                }
            )),
            duration: 125.4,
            start_time: 0.0,
            video: VideoStream {
                index: 0,
                codec: codec.into(),
                pix_fmt: pix.into(),
                width: 1920,
                height: 1080,
                rotation: 0,
                sar: 1.0,
                average_fps: 60.0,
                nominal_fps: 60.0,
                reorder_delay: 0,
                bit_rate: Some(12_400_000.0),
                profile: "High".into(),
                color_transfer: transfer.into(),
                bits_per_raw_sample: 8,
                frame_rate: Some((60, 1)),
            },
            audio: audio
                .iter()
                .enumerate()
                .map(|(k, c)| AudioStream {
                    index: k + 1,
                    codec: c.to_string(),
                    channels: 2,
                    sample_rate: 48000,
                    title: (k == 0).then(|| "Игра".to_string()),
                    language: Some("rus".into()),
                    bit_rate: None,
                })
                .collect(),
            size: Some(1_932_735_283),
            bit_rate: None,
            format_name: container.into(),
            duration_from_packets: false,
        }
    }

    const MP4: &str = "mov,mp4,m4a,3gp,3g2,mj2";
    const MKV: &str = "matroska,webm";
    const CFR: PacingState = PacingState::Known(Some(Pacing::Constant));

    fn ru<R>(f: impl FnOnce() -> R) -> R {
        i18n::scoped(Lang::Ru, f)
    }

    fn value<'a>(r: &'a Report, label: &str) -> &'a Row {
        r.sections
            .iter()
            .flat_map(|s| &s.rows)
            .find(|row| row.label == label)
            .unwrap_or_else(|| panic!("no {label}"))
    }

    #[test]
    fn a_plain_mp4_plays_everywhere() {
        ru(|| {
            let r = report(&info(MP4, "h264", "yuv420p", "bt709", &["aac"]), CFR, None);
            assert_eq!(r.advice, Advice::Compatible);
            assert_eq!(r.advice_text, "Совместимо с Discord и браузерами");
            assert_eq!(value(&r, "Кодек").value, "H.264 (High)");
            assert_eq!(value(&r, "Кодек").health, Some(Health::Fine));
            assert_eq!(value(&r, "Частота кадров").value, "60 к/с · постоянная");
            assert_eq!(value(&r, "Битрейт видео").value, "12,4 Мбит/с");
            assert_eq!(value(&r, "Глубина цвета").value, "8 бит · yuv420p");
            assert_eq!(value(&r, "Динамический диапазон").value, "SDR");
            assert_eq!(value(&r, "Длительность").value, "2:05,4");
            assert_eq!(value(&r, "Размер").value, "1,8 ГБ");
            assert_eq!(
                value(&r, "Дорожка 1").value,
                "AAC · 48 кГц · стерео · Игра (rus)"
            );
        });
    }

    #[test]
    fn an_mkv_of_h264_is_offered_the_mp4() {
        ru(|| {
            let r = report(&info(MKV, "h264", "yuv420p", "", &["opus"]), CFR, None);
            assert_eq!(r.advice, Advice::Remux);
            assert!(r.advice_text.contains("MKV"), "{}", r.advice_text);
            assert_eq!(value(&r, "Контейнер").health, Some(Health::Caution));
        });
    }

    #[test]
    fn hevc_ten_bit_hdr_and_variable_rate_ask_for_precise() {
        ru(|| {
            let mut i = info(MKV, "hevc", "yuv420p10le", "smpte2084", &["aac"]);
            i.video.profile = "Main 10".into();
            let r = report(&i, PacingState::Known(Some(Pacing::Variable)), None);
            assert_eq!(r.advice, Advice::Precise);
            for what in ["HEVC", "10 бит", "HDR", "переменная частота"] {
                assert!(r.advice_text.contains(what), "{what}: {}", r.advice_text);
            }
            assert_eq!(value(&r, "Кодек").value, "HEVC (Main 10)");
            assert_eq!(value(&r, "Кодек").health, Some(Health::Caution));
            assert_eq!(value(&r, "Глубина цвета").health, Some(Health::Caution));
            assert_eq!(value(&r, "Динамический диапазон").value, "HDR (PQ)");
            assert_eq!(
                value(&r, "Динамический диапазон").health,
                Some(Health::Caution)
            );
            assert_eq!(value(&r, "Частота кадров").health, Some(Health::Caution));
            assert!(value(&r, "Частота кадров").value.ends_with("переменная"));
            // HLG is HDR too.
            let hlg = report(
                &info(MP4, "h264", "yuv420p", "arib-std-b67", &["aac"]),
                CFR,
                None,
            );
            assert_eq!(value(&hlg, "Динамический диапазон").value, "HDR (HLG)");
            assert_eq!(hlg.advice, Advice::Precise);
        });
    }

    #[test]
    fn the_rate_is_being_found_out_meanwhile() {
        ru(|| {
            let r = report(
                &info(MP4, "h264", "yuv420p", "", &["aac"]),
                PacingState::Finding,
                None,
            );
            assert_eq!(value(&r, "Частота кадров").value, "60 к/с · определяется…");
            assert_eq!(value(&r, "Частота кадров").health, None);
        });
    }

    #[test]
    fn no_sound_and_the_copied_text() {
        ru(|| {
            let i = info(MP4, "h264", "yuv420p", "", &[]);
            let r = report(&i, CFR, None);
            assert_eq!(r.sections[2].rows[0].label, "Нет звука");
            let text = summary(&i, &r);
            assert!(
                text.starts_with("клип.mp4\n\nФайл\nКонтейнер: MP4"),
                "{text}"
            );
            assert!(text.contains("\nЗвук\nНет звука\n"), "{text}");
            assert!(
                text.ends_with("Совместимость: Совместимо с Discord и браузерами"),
                "{text}"
            );
        });
    }

    #[test]
    fn english_keeps_codec_names() {
        i18n::scoped(Lang::En, || {
            let r = report(&info(MKV, "hevc", "yuv420p10le", "", &["flac"]), CFR, None);
            assert_eq!(value(&r, "Codec").value, "HEVC (High)");
            assert_eq!(
                value(&r, "Track 1").value,
                "FLAC · 48 kHz · stereo · Игра (rus)"
            );
            assert_eq!(value(&r, "Color depth").value, "10 bit · yuv420p10le");
        });
    }

    #[test]
    fn bitrates_and_lengths_read_well() {
        ru(|| {
            assert_eq!(bitrate_text(320_000.0), "320 кбит/с");
            assert_eq!(bitrate_text(8_000_000.0), "8 Мбит/с");
            assert_eq!(duration_text(3723.0), "1:02:03");
            assert_eq!(duration_text(5.4), "0:05,4");
        });
    }
}
