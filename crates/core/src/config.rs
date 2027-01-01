//! Settings kept between runs, in a TOML file under the user's AppData.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;
use crate::keybinds::Keybinds;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExportMode {
    /// Stream copy, cut at keyframes.
    #[default]
    Fast,
    /// Re-encode, cut at any frame.
    Precise,
    /// Re-encode in two passes to come out just under a size limit.
    FitSize,
}

/// A colour, written `"#e9b44c"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub [u8; 3]);

/// The accent colour of the program unless another one is chosen: amber.
pub const DEFAULT_ACCENT: Rgb = Rgb([0xe9, 0xb4, 0x4c]);

impl Rgb {
    /// Six hexadecimal digits, `#` before them or not.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim();
        let digits = digits.strip_prefix('#').unwrap_or(digits);
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self([r, g, b]))
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The accent as the settings file has it; the default for anything that is
/// not a colour, so that the other settings are still read.
fn accent_or_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
    let value = toml::Value::deserialize(d)?;
    Ok(value
        .as_str()
        .and_then(Rgb::parse)
        .unwrap_or(DEFAULT_ACCENT))
}

/// A size limit offered in the limit switch, such as a chat's upload limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preset {
    /// Where the limit comes from, shown small under the number; may be empty.
    pub label: &'static str,
    /// Megabytes of 1 048 576 bytes. "Fit to size" aims a little under it
    /// ([`crate::sizefit::TARGET_SHARE`]), leaving room for the container.
    pub limit_mb: f64,
}

/// The limit switch: these, then «Свой» for any other value. A limit saved by
/// an older version that is not here (10, 25) shows as «Свой» with its value.
pub const PRESETS: [Preset; 3] = [
    Preset {
        label: "Discord",
        limit_mb: 20.0,
    },
    Preset {
        label: "",
        limit_mb: 50.0,
    },
    Preset {
        label: "",
        limit_mb: 100.0,
    },
];

/// The limit of a new installation: Discord's.
pub const DEFAULT_LIMIT_MB: f64 = PRESETS[0].limit_mb;

/// The preset with this limit.
pub fn preset_of(limit_mb: f64) -> Option<usize> {
    PRESETS
        .iter()
        .position(|p| (p.limit_mb - limit_mb).abs() < 1e-6)
}

/// One of the folders cuts are saved to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportDir {
    pub path: PathBuf,
    /// Ticked: the next cut is saved here too.
    #[serde(default)]
    pub selected: bool,
}

/// A file opened lately, for «Недавние» while no file is open. What is
/// known of it is kept, so its card shows even once the file is gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentFile {
    pub path: PathBuf,
    #[serde(default)]
    pub size: u64,
    /// When the file was last changed, nanoseconds since 1970: with the path
    /// and the size it names the file's thumbnail in the cache.
    #[serde(default)]
    pub modified_ns: Option<u64>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<f64>,
}

impl RecentFile {
    /// What is known of `path` now, with its length.
    pub fn of(path: &Path, duration: f64) -> Self {
        let meta = std::fs::metadata(path).ok();
        Self {
            path: path.to_path_buf(),
            size: meta.as_ref().map_or(0, std::fs::Metadata::len),
            modified_ns: meta
                .and_then(|m| m.modified().ok())
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| u64::try_from(d.as_nanos()).ok()),
            duration: duration.is_finite().then_some(duration),
        }
    }

    pub fn modified(&self) -> Option<std::time::SystemTime> {
        self.modified_ns
            .map(|ns| std::time::UNIX_EPOCH + std::time::Duration::from_nanos(ns))
    }
}

/// At most this many files are remembered; the newest come first.
pub const MAX_RECENT: usize = 12;

/// The same folder written differently: case, a trailing separator, `/` or `\`.
fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\");
        s.trim_end_matches('\\').to_lowercase()
    };
    a == b || norm(a) == norm(b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VideoCodec {
    #[default]
    H264,
    H265,
    /// Smaller files at the same quality; plays in fewer places.
    Av1,
}

/// Picture sizes offered in the precise mode, by the shorter side: 720 is 720p.
pub const RESOLUTIONS: [u32; 6] = [2160, 1440, 1080, 720, 480, 360];
/// Frame rates offered in the precise mode; any other is typed in.
pub const FRAME_RATES: [f64; 3] = [24.0, 30.0, 60.0];
/// AAC bitrates offered in the precise mode, kbit/s per track.
pub const AUDIO_BITRATES: [u32; 7] = [64, 96, 128, 160, 192, 256, 320];
/// The video bitrate a precise export may ask for, Mbit/s.
pub const VIDEO_MBPS_RANGE: (f64, f64) = (0.1, 200.0);
/// The frame rate a precise export may ask for.
pub const FPS_RANGE: (f64, f64) = (1.0, 240.0);

/// What the precise mode makes. `None` means "as the source": the source's
/// size, frame rate and bitrates, whatever file is open.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreciseSettings {
    /// The picture's shorter side, 720 for 720p. Never above the source's.
    pub short_side: Option<u32>,
    /// Never above the source's.
    pub fps: Option<f64>,
    /// Megabits per second.
    pub video_mbps: Option<f64>,
    /// With sound at all: off leaves every track out.
    pub audio: bool,
    /// Kilobits per second, for each audio track.
    pub audio_kbps: Option<u32>,
}

impl Default for PreciseSettings {
    /// Everything as the source.
    fn default() -> Self {
        Self {
            short_side: None,
            fps: None,
            video_mbps: None,
            audio: true,
            audio_kbps: None,
        }
    }
}

/// Precise settings saved under a name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrecisePreset {
    pub name: String,
    pub codec: VideoCodec,
    pub settings: PreciseSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioMode {
    /// Mix the enabled tracks into one.
    #[default]
    Mix,
    /// Keep every enabled track.
    Separate,
}

/// Where "compress" from the Explorer menu puts its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CompressTarget {
    /// In the original's folder.
    #[default]
    NextToSource,
    /// In the export folder chosen in the program.
    ExportDir,
}

/// What the compact window does once a cut is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AfterSave {
    /// Close at once.
    Close,
    /// Show "Done: Open / Copy" for a few seconds, then close.
    #[default]
    Notice,
}

/// Where Play starts. Playback always stops at the cut's end (or goes round
/// with «Цикл»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlayStart {
    /// From the cut's start when the playhead is outside the cut or on its
    /// end, otherwise from the playhead.
    #[default]
    Auto,
    /// Always from the cut's start.
    CutStart,
    /// From the playhead; past the cut's end it plays on to the file's end.
    Playhead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The folders cuts are saved to, ticked or not, in the order added. The
    /// first ticked one gets the file first, the others a copy.
    pub export_dirs: Vec<ExportDir>,
    /// The single export folder of older versions: read once into
    /// `export_dirs`, never written.
    #[serde(skip_serializing)]
    pub export_dir: Option<PathBuf>,
    pub open_dir: Option<PathBuf>,
    pub mode: ExportMode,
    pub codec: VideoCodec,
    /// What the precise mode makes.
    pub precise: PreciseSettings,
    /// Precise settings saved under a name, in the order saved.
    pub precise_presets: Vec<PrecisePreset>,
    pub audio_mode: AudioMode,
    /// Before 0.5: whether the video card encoded. Read once into [`Self::encoder`].
    pub use_hardware: bool,
    /// Folder shown in the file panel.
    pub browse_dir: Option<PathBuf>,
    pub show_browser: bool,
    /// Width of the left panel (files and fragments), points.
    pub panel_left_w: f32,
    /// Width of the export panel, points.
    pub panel_right_w: f32,
    /// Height of the bottom bar shown without the side panels, points.
    pub bottom_h: f32,
    /// Height of the transport and timeline under the picture, points;
    /// `None`: as high as the tracks need.
    pub timeline_h: Option<f32>,
    /// The limit chosen for "fit to size", megabytes. The expected size of an
    /// export is compared with it too.
    pub size_limit_mb: f64,
    /// The limit and its indicator are shown next to the expected size.
    pub show_size_limit: bool,
    /// Put the finished file on the clipboard, ready for Ctrl+V. One value for
    /// the export panel, the compact window and the settings. Called
    /// `copy_to_clipboard` before 0.5: older files still read.
    #[serde(alias = "copy_to_clipboard")]
    pub auto_copy_to_clipboard: bool,
    /// Limits offered as "Compress to N MB" in the Explorer menu, megabytes.
    pub menu_sizes: Vec<f64>,
    pub compress_target: CompressTarget,
    /// Size of the compact window, points.
    pub compact_size: [f32; 2],
    pub after_save: AfterSave,
    /// How long "Done" stays before the window closes, seconds.
    pub notice_seconds: f32,
    /// The side panels of the editor (files and fragments, export settings).
    pub show_panels: bool,
    /// Keyframe marks on the timeline.
    pub show_keyframes: bool,
    /// Playback starts over at the cut's start when it reaches its end.
    pub loop_playback: bool,
    /// Where Play starts; older settings have the default.
    pub play_start: PlayStart,
    /// Short transitions of the interface (hover, tabs, dialogs). Off: all
    /// at once. The first start takes it from Windows' own setting.
    pub animations: bool,
    /// The timeline glides when the wheel zooms or scrolls it (beta); only
    /// with `animations` on. Off by default, also in older settings.
    pub smooth_timeline: bool,
    /// The accent colour as it was chosen; older settings have the default.
    #[serde(deserialize_with = "accent_or_default")]
    pub accent: Rgb,
    /// The accent is on the timeline alone, the main buttons and the other
    /// main controls are white. On by default, also in older settings.
    pub accent_timeline_only: bool,
    /// Keyboard shortcuts.
    pub keybinds: Keybinds,
    /// Files opened lately, the newest first; older settings have none.
    pub recent: Vec<RecentFile>,
    /// The interface language. `None` only until the first start has looked
    /// at the system's language (then it is saved at once); never asked again.
    pub language: Option<Lang>,
    /// The section of the settings window shown when it opens again.
    pub settings_section: String,
    /// The file panel and «Open» start in the folder used last; off: in the
    /// system's Videos folder.
    pub open_last_folder: bool,
    /// How a cut is named, without its extension: `{name}`, `{date}`,
    /// `{time}`, `{start}` and `{end}` are filled in (see
    /// [`crate::export::render_name`]).
    pub name_template: String,
    /// A finished export is told about while the window is not in front: the
    /// taskbar button flashes and Windows shows a notification.
    pub notify_on_export: bool,
    /// With the notification, Windows' notification sound.
    pub sound_on_export: bool,
    /// The frame step buttons and their keys move this many frames.
    pub frame_step: u32,
    /// The jump keys move this many seconds.
    pub jump_seconds: f64,
    /// Interface scale, percent: one of [`UI_SCALES`].
    pub ui_scale: u32,
    pub list_density: ListDensity,
    /// Thumbnails in the file list.
    pub list_thumbs: bool,
    pub wave_mode: WaveMode,
    /// The encoder exports use unless the export panel says otherwise.
    pub encoder: EncoderChoice,
    pub gpu_quality: GpuQuality,
    /// A video card encoder that fails is replaced by the processor (with a
    /// warning); off, the export fails instead.
    pub hw_fallback: bool,
    /// The cache of thumbnails, waveforms and frame indexes is kept under
    /// this many megabytes; the least recently used go first.
    pub cache_limit_mb: u32,
    /// «Больше не показывать» was pressed on the first-start hint; until
    /// then it shows over the empty window at every start.
    pub onboarding_dismissed: bool,
    /// «Конвертировать в MP4»: a sound track MP4 players do not play (Opus,
    /// FLAC, PCM…) is encoded to AAC, the picture still copied.
    pub remux_audio_to_aac: bool,
    /// After an export that fully succeeded, the source goes to the Recycle
    /// Bin (see [`crate::trash`]). Off by default.
    pub trash_source_after_export: bool,
    /// The same after «Конвертировать в MP4»: the MKV goes. Off by default.
    pub trash_source_after_remux: bool,
    /// Ask before moving a source to the Recycle Bin; «Больше не спрашивать»
    /// turns it off, the settings turn it back on.
    pub trash_confirm: bool,
    /// How much longer than the measured speeds exports took on this
    /// computer (real time / the speeds' time), by encoder, codec, picture
    /// size and mode: a running average (see [`crate::timing`]).
    pub encode_speeds: std::collections::BTreeMap<String, f64>,
    /// Files this program made lately, the newest first: a source among them
    /// is never sent to the Recycle Bin right after it was made.
    pub recent_outputs: Vec<PathBuf>,
    /// Where the main window was last, in screen pixels: put back at the
    /// next start if it is still on a monitor.
    pub window_full: Option<WindowPlace>,
    /// The same for the compact window (its size is [`Self::compact_size`]).
    pub window_compact: Option<WindowPlace>,
    /// Whether the picture while playing is decoded on the video card
    /// (D3D11). Was a switch before: `true` reads as Auto, `false` as Off.
    pub hw_preview_decode: HwDecode,
    /// Timings of Play and other slow steps go to `%APPDATA%\FrameCut\perf.log`.
    pub perf_log: bool,
    /// How large and how finely the preview is decoded (see
    /// [`crate::preview`]). The export is not touched.
    pub preview_quality: PreviewQuality,
    /// «Экспорт» first asks for the file's name.
    pub ask_name_before_export: bool,
    /// A name typed into the export panel's «Имя файла»: used instead of
    /// [`Self::name_template`] (the same fields are filled in) until «Вернуть
    /// шаблон». `None`: the template.
    pub export_name: Option<String>,
    /// Exports run below normal priority, so a game in front keeps its frames.
    pub export_low_priority: bool,
    /// How many processor threads an export uses.
    pub export_threads: ExportThreads,
    /// What the export makes: MP4 (the modes above), WebM (VP9) or GIF. The
    /// last one chosen.
    pub output_format: OutputFormat,
    /// Frames a second of a GIF: one of [`GIF_FPS`].
    pub gif_fps: u32,
    /// Width of a GIF, pixels: one of [`GIF_WIDTHS`]; 0 is the source's.
    pub gif_width: u32,
    /// Once in [`UPDATE_EVERY_SECS`], at start, GitHub is asked for the
    /// latest release (in the background, nothing else sent).
    pub check_updates: bool,
    /// When that was last asked, seconds since 1970; 0: never.
    pub update_checked: u64,
    /// A newer release found then, shown in the status bar until this
    /// version or a later one runs.
    pub update_available: Option<UpdateNote>,
    /// A newer release is downloaded and unpacked in the background as soon
    /// as it is found; it replaces this one only after «Перезапустить и
    /// обновить» and the confirmation.
    pub auto_download_updates: bool,
    /// The version «Что нового» was last shown for (or the first one run):
    /// a later one shows it once. None before the first start.
    pub last_seen_version: Option<String>,
    /// Track volumes are shown and typed in decibels (or percent); the
    /// volume itself is kept as a factor either way.
    pub volume_unit: crate::gain::Unit,
    /// Playback under way goes on from where the playhead is moved (a click
    /// or drag on the timeline, the arrows, the jumps); off: it pauses there.
    pub resume_after_seek: bool,
    /// Play keeps to the cut: from its start (or the playhead inside it) to
    /// its end. Off: the whole file plays, from the playhead.
    pub play_selection: bool,
    /// Positions in frames (`мм:сс:кк`) or milliseconds (`мм:сс.ммм`).
    pub time_format: crate::timefmt::Style,
    /// «Предыдущий файл» / «Следующий файл» go through the folder by name or
    /// by date.
    pub file_order: crate::siblings::Order,
}

/// What the export makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum OutputFormat {
    /// H.264 or H.265 in MP4 (MKV where MP4 cannot hold the sound).
    #[default]
    Mp4,
    /// VP9 and Opus: smaller, plays in browsers and Discord.
    WebM,
    /// A looping picture without sound.
    Gif,
}

impl From<String> for OutputFormat {
    /// An unknown word (a later version's format) reads as MP4.
    fn from(s: String) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "webm" => Self::WebM,
            "gif" => Self::Gif,
            _ => Self::Mp4,
        }
    }
}

impl From<OutputFormat> for String {
    fn from(f: OutputFormat) -> Self {
        match f {
            OutputFormat::Mp4 => "mp4",
            OutputFormat::WebM => "webm",
            OutputFormat::Gif => "gif",
        }
        .into()
    }
}

pub const GIF_FPS: [u32; 4] = [10, 15, 20, 30];
pub const DEFAULT_GIF_FPS: u32 = 15;
/// 0: the source's width.
pub const GIF_WIDTHS: [u32; 4] = [320, 480, 640, 0];
pub const DEFAULT_GIF_WIDTH: u32 = 480;

/// How often the update check runs: three days.
pub const UPDATE_EVERY_SECS: u64 = 3 * 24 * 60 * 60;

/// A newer release on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNote {
    pub version: String,
    /// Its page, to open in the browser.
    pub page: String,
}

/// A window's place on the screens, in physical pixels: its outer frame's
/// top left corner and size (the size of the restored window when it is
/// maximized).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[serde(default)]
    pub maximized: bool,
}

/// A rectangle of the desktop in physical pixels: a monitor's work area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenArea {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl ScreenArea {
    fn overlap(&self, p: &WindowPlace) -> (i32, i32) {
        let w = (self.x + self.w).min(p.x + p.w) - self.x.max(p.x);
        let h = (self.y + self.h).min(p.y + p.h) - self.y.max(p.y);
        (w.max(0), h.max(0))
    }
}

/// How much of a window must show on some monitor to stay where it was: a
/// piece of its title bar to take it by.
pub const PLACE_VISIBLE: (i32, i32) = (48, 32);

/// Where a saved window goes now: where it was if enough of it shows on one
/// of `monitors`, otherwise centred on `primary`, no larger than it. Maximized
/// stays maximized.
pub fn restore_place(
    saved: WindowPlace,
    monitors: &[ScreenArea],
    primary: ScreenArea,
) -> WindowPlace {
    let saved = WindowPlace {
        w: saved.w.max(1),
        h: saved.h.max(1),
        ..saved
    };
    let shows = monitors.iter().any(|m| {
        let (w, h) = m.overlap(&saved);
        w >= PLACE_VISIBLE.0.min(saved.w) && h >= PLACE_VISIBLE.1.min(saved.h)
    });
    if shows {
        return saved;
    }
    let (w, h) = (saved.w.min(primary.w), saved.h.min(primary.h));
    WindowPlace {
        x: primary.x + (primary.w - w) / 2,
        y: primary.y + (primary.h - h) / 2,
        w,
        h,
        maximized: saved.maximized,
    }
}

/// Decoding the picture on the video card while playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum HwDecode {
    /// On the card only where it was measured to start no slower than the
    /// processor (once per codec and run of the program).
    #[default]
    Auto,
    /// Always tried, the processor taking over when the card gives nothing.
    On,
    /// Always the processor.
    Off,
}

impl<'de> Deserialize<'de> for HwDecode {
    /// `"Auto"`, `"On"`, `"Off"`, or the switch of before: `true`, `false`.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Switch(bool),
            Name(String),
        }
        Ok(match Any::deserialize(d)? {
            Any::Switch(true) => HwDecode::Auto,
            Any::Switch(false) => HwDecode::Off,
            Any::Name(n) => match n.as_str() {
                "On" => HwDecode::On,
                "Off" => HwDecode::Off,
                _ => HwDecode::Auto,
            },
        })
    }
}

/// How many processor threads an export uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExportThreads {
    /// What ffmpeg chooses: all of them, about.
    #[default]
    Auto,
    /// Half of the logical processors, at least one.
    Half,
    /// All logical processors.
    All,
}

impl ExportThreads {
    /// The `-threads` value for `cores` logical processors; `None`: ffmpeg's own choice.
    pub fn count(self, cores: usize) -> Option<usize> {
        match self {
            ExportThreads::Auto => None,
            ExportThreads::Half => Some((cores / 2).max(1)),
            ExportThreads::All => Some(cores.max(1)),
        }
    }
}

/// How many made files [`Config::recent_outputs`] keeps.
pub const RECENT_OUTPUTS: usize = 50;

/// The interface scales offered, percent.
pub const UI_SCALES: [u32; 4] = [90, 100, 125, 150];
/// Frame steps offered.
pub const FRAME_STEPS: [u32; 4] = [1, 2, 5, 10];
/// Jump steps offered, seconds.
pub const JUMP_STEPS: [f64; 5] = [1.0, 2.0, 5.0, 10.0, 30.0];
/// The cache limits offered, megabytes.
pub const CACHE_LIMITS: [u32; 4] = [250, 500, 1000, 2000];
pub const DEFAULT_CACHE_MB: u32 = 500;

/// The name of a cut before it could be chosen: `clip_cut.mp4`.
pub const DEFAULT_NAME_TEMPLATE: &str = "{name}_cut";

/// Which encoder the precise and fit-to-size modes use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum EncoderChoice {
    /// The best video card encoder that works, else the processor.
    #[default]
    Auto,
    Cpu,
    Nvidia,
    Intel,
    Amd,
}

impl EncoderChoice {
    pub const ALL: [EncoderChoice; 5] =
        [Self::Auto, Self::Cpu, Self::Nvidia, Self::Intel, Self::Amd];
}

impl From<String> for EncoderChoice {
    /// An unknown word (a newer version's) reads as the default.
    fn from(s: String) -> Self {
        match s.as_str() {
            "cpu" => Self::Cpu,
            "nvidia" => Self::Nvidia,
            "intel" => Self::Intel,
            "amd" => Self::Amd,
            _ => Self::Auto,
        }
    }
}

impl From<EncoderChoice> for String {
    fn from(c: EncoderChoice) -> Self {
        match c {
            EncoderChoice::Auto => "auto",
            EncoderChoice::Cpu => "cpu",
            EncoderChoice::Nvidia => "nvidia",
            EncoderChoice::Intel => "intel",
            EncoderChoice::Amd => "amd",
        }
        .into()
    }
}

/// Speed against quality of a video card encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum GpuQuality {
    Faster,
    #[default]
    Balanced,
    Better,
}

impl GpuQuality {
    pub const ALL: [GpuQuality; 3] = [Self::Faster, Self::Balanced, Self::Better];
}

impl From<String> for GpuQuality {
    fn from(s: String) -> Self {
        match s.as_str() {
            "faster" => Self::Faster,
            "better" => Self::Better,
            _ => Self::Balanced,
        }
    }
}

impl From<GpuQuality> for String {
    fn from(q: GpuQuality) -> Self {
        match q {
            GpuQuality::Faster => "faster",
            GpuQuality::Balanced => "balanced",
            GpuQuality::Better => "better",
        }
        .into()
    }
}

/// How tightly the file list is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ListDensity {
    #[default]
    Comfortable,
    Compact,
}

impl From<String> for ListDensity {
    /// An unknown word (a newer version's) reads as the default.
    fn from(s: String) -> Self {
        if s == "compact" {
            Self::Compact
        } else {
            Self::Comfortable
        }
    }
}

impl From<ListDensity> for String {
    fn from(d: ListDensity) -> Self {
        match d {
            ListDensity::Comfortable => "comfortable",
            ListDensity::Compact => "compact",
        }
        .into()
    }
}

/// «Качество предпросмотра».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum PreviewQuality {
    /// As large as shown, a step down while playing when frames come late.
    #[default]
    Auto,
    High,
    Medium,
    Low,
}

impl PreviewQuality {
    pub const ALL: [Self; 4] = [Self::Auto, Self::High, Self::Medium, Self::Low];
}

impl From<String> for PreviewQuality {
    /// An unknown word reads as the default.
    fn from(s: String) -> Self {
        match s.as_str() {
            "high" => Self::High,
            "medium" => Self::Medium,
            "low" => Self::Low,
            _ => Self::Auto,
        }
    }
}

impl From<PreviewQuality> for String {
    fn from(q: PreviewQuality) -> Self {
        match q {
            PreviewQuality::Auto => "auto",
            PreviewQuality::High => "high",
            PreviewQuality::Medium => "medium",
            PreviewQuality::Low => "low",
        }
        .into()
    }
}

/// How the waveform is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum WaveMode {
    /// Each track raised so its loudest peak reaches 90 % of its height.
    #[default]
    Normalized,
    /// As loud as it is: quiet tracks look flat.
    Normal,
}

impl From<String> for WaveMode {
    /// An unknown word reads as the default.
    fn from(s: String) -> Self {
        if s == "normal" {
            Self::Normal
        } else {
            Self::Normalized
        }
    }
}

impl From<WaveMode> for String {
    fn from(m: WaveMode) -> Self {
        match m {
            WaveMode::Normalized => "normalized",
            WaveMode::Normal => "normal",
        }
        .into()
    }
}

/// The Explorer menu's "compress" items: a few distinct, sensible sizes,
/// smallest first.
pub fn menu_sizes(config: &Config) -> Vec<f64> {
    let mut sizes = config.menu_sizes.clone();
    tidy_menu_sizes(&mut sizes);
    sizes
}

/// More items would make the menu tiring.
pub const MAX_MENU_SIZES: usize = 6;
/// The settings keep at least this many: the last one cannot be removed.
pub const MIN_MENU_SIZES: usize = 1;

/// Why a size cannot join the «Сжать до» list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSizeRefusal {
    /// [`MAX_MENU_SIZES`] are there already.
    Full,
    /// The list has it already.
    Duplicate,
    /// Zero, below zero or not a number.
    NotPositive,
}

fn same_size(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// Whether `value` may join `list`, or with `replacing` take the place of
/// that item.
pub fn check_menu_size(
    list: &[f64],
    value: f64,
    replacing: Option<usize>,
) -> Result<(), MenuSizeRefusal> {
    if !(value.is_finite() && value > 0.0) {
        return Err(MenuSizeRefusal::NotPositive);
    }
    if list
        .iter()
        .enumerate()
        .any(|(k, &s)| Some(k) != replacing && same_size(s, value))
    {
        return Err(MenuSizeRefusal::Duplicate);
    }
    if replacing.is_none() && list.len() >= MAX_MENU_SIZES {
        return Err(MenuSizeRefusal::Full);
    }
    Ok(())
}

/// Whether an item may be taken out of `list`: never the last one.
pub fn can_remove_menu_size(list: &[f64]) -> bool {
    list.len() > MIN_MENU_SIZES
}

/// The list as it is kept: sizes above zero, each once (the first kept), at
/// most [`MAX_MENU_SIZES`], smallest first.
pub fn tidy_menu_sizes(list: &mut Vec<f64>) {
    let mut kept: Vec<f64> = Vec::new();
    for &mb in list.iter() {
        if mb.is_finite() && mb > 0.0 && !kept.iter().any(|&s| same_size(s, mb)) {
            kept.push(mb);
        }
    }
    kept.truncate(MAX_MENU_SIZES);
    kept.sort_by(f64::total_cmp);
    *list = kept;
}

/// A size the user drags: its range and where a double click returns it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

impl Span {
    /// Inside the range; a broken value gives the default.
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(self.min, self.max)
        } else {
            self.default
        }
    }
}

/// Width of the left panel. `min` only keeps a broken file sane: the
/// program raises it to what the panel's content needs in its fonts.
pub const PANEL_LEFT_W: Span = Span {
    min: 160.0,
    max: 480.0,
    default: 280.0,
};
/// Width of the export panel; `min` as for [`PANEL_LEFT_W`].
pub const PANEL_RIGHT_W: Span = Span {
    min: 160.0,
    max: 520.0,
    default: 320.0,
};
/// Height of the bottom bar.
pub const BOTTOM_H: Span = Span {
    min: 60.0,
    max: 160.0,
    default: 60.0,
};
/// The timeline area is at least this high...
pub const TIMELINE_H_MIN: f32 = 180.0;
/// ...and takes at most this share of the window.
pub const TIMELINE_H_MAX_SHARE: f32 = 0.6;

impl Default for Config {
    fn default() -> Self {
        Self {
            export_dirs: Vec::new(),
            export_dir: None,
            open_dir: None,
            mode: ExportMode::default(),
            codec: VideoCodec::default(),
            precise: PreciseSettings::default(),
            precise_presets: Vec::new(),
            audio_mode: AudioMode::default(),
            use_hardware: true,
            browse_dir: None,
            show_browser: true,
            panel_left_w: PANEL_LEFT_W.default,
            panel_right_w: PANEL_RIGHT_W.default,
            bottom_h: BOTTOM_H.default,
            timeline_h: None,
            size_limit_mb: DEFAULT_LIMIT_MB,
            show_size_limit: true,
            auto_copy_to_clipboard: true,
            menu_sizes: vec![10.0, 25.0],
            compress_target: CompressTarget::default(),
            compact_size: [760.0, 520.0],
            after_save: AfterSave::default(),
            notice_seconds: 4.0,
            show_panels: true,
            show_keyframes: true,
            loop_playback: false,
            play_start: PlayStart::default(),
            animations: true,
            smooth_timeline: false,
            accent: DEFAULT_ACCENT,
            accent_timeline_only: true,
            keybinds: Keybinds::default(),
            recent: Vec::new(),
            language: None,
            settings_section: String::new(),
            open_last_folder: true,
            name_template: DEFAULT_NAME_TEMPLATE.into(),
            notify_on_export: true,
            sound_on_export: false,
            frame_step: 1,
            jump_seconds: 5.0,
            ui_scale: 100,
            list_density: ListDensity::default(),
            list_thumbs: true,
            wave_mode: WaveMode::default(),
            encoder: EncoderChoice::default(),
            gpu_quality: GpuQuality::default(),
            hw_fallback: true,
            cache_limit_mb: DEFAULT_CACHE_MB,
            onboarding_dismissed: false,
            remux_audio_to_aac: true,
            trash_source_after_export: false,
            trash_source_after_remux: false,
            trash_confirm: true,
            encode_speeds: Default::default(),
            recent_outputs: Vec::new(),
            window_full: None,
            window_compact: None,
            hw_preview_decode: HwDecode::Auto,
            perf_log: false,
            preview_quality: PreviewQuality::Auto,
            ask_name_before_export: false,
            export_name: None,
            export_low_priority: true,
            export_threads: ExportThreads::Auto,
            output_format: OutputFormat::Mp4,
            gif_fps: DEFAULT_GIF_FPS,
            gif_width: DEFAULT_GIF_WIDTH,
            check_updates: true,
            update_checked: 0,
            update_available: None,
            auto_download_updates: false,
            last_seen_version: None,
            volume_unit: crate::gain::Unit::Db,
            resume_after_seek: true,
            play_selection: true,
            time_format: crate::timefmt::Style::Frames,
            file_order: crate::siblings::Order::Name,
        }
    }
}

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("", "", "FrameCut")
}

/// `%APPDATA%\FrameCut` on Windows: the settings folder's parent.
pub fn app_dir() -> Option<PathBuf> {
    Some(project_dirs()?.config_dir().parent()?.to_path_buf())
}

/// `%APPDATA%\FrameCut\config\config.toml` on Windows.
pub fn default_path() -> Option<PathBuf> {
    Some(project_dirs()?.config_dir().join("config.toml"))
}

/// `%LOCALAPPDATA%\FrameCut\cache` on Windows.
pub fn cache_root() -> Option<PathBuf> {
    Some(project_dirs()?.cache_dir().to_path_buf())
}

/// The program was called QuickCut before: its settings live under this name.
const OLD_NAME: &str = "QuickCut";
/// Written into the new settings folder once the old settings were looked at.
const MIGRATION_MARK: &str = "migrated-from-quickcut.txt";

#[derive(Debug, PartialEq, Eq)]
pub enum Migration {
    /// The old settings were copied.
    Copied(PathBuf),
    /// Done on an earlier start, or there was nothing to take over.
    NotNeeded,
}

/// On the first start after the rename, takes over the settings of QuickCut:
/// `%APPDATA%\QuickCut\config\config.toml` is copied (not moved, so the old
/// version keeps working) unless FrameCut has settings of its own. Thumbnail
/// caches are not copied: they are rebuilt on demand.
pub fn migrate_old_settings() -> std::io::Result<Migration> {
    let (Some(new), Some(old)) = (
        project_dirs(),
        directories::ProjectDirs::from("", "", OLD_NAME),
    ) else {
        return Ok(Migration::NotNeeded);
    };
    migrate_settings(old.config_dir(), new.config_dir())
}

/// [`migrate_old_settings`] between two given folders.
pub fn migrate_settings(old_dir: &Path, new_dir: &Path) -> std::io::Result<Migration> {
    let mark = new_dir.join(MIGRATION_MARK);
    if mark.exists() {
        return Ok(Migration::NotNeeded);
    }
    let (old, new) = (old_dir.join("config.toml"), new_dir.join("config.toml"));
    let copied = if old.is_file() && !new.exists() {
        std::fs::create_dir_all(new_dir)?;
        // Through a temporary name: a half-written file is never taken for settings.
        let tmp = new_dir.join("config.toml.migrating");
        std::fs::copy(&old, &tmp)?;
        std::fs::rename(&tmp, &new)?;
        true
    } else {
        false
    };
    if copied || new.exists() {
        let note = if copied {
            format!("Settings copied from {}\n", old.display())
        } else {
            "FrameCut already had its own settings; the old ones were not taken over.\n".to_string()
        };
        std::fs::write(&mark, note)?;
    }
    Ok(if copied {
        Migration::Copied(old)
    } else {
        Migration::NotNeeded
    })
}

/// Folder for export logs.
pub fn log_dir() -> PathBuf {
    project_dirs()
        .map(|d| d.data_local_dir().join("logs"))
        .unwrap_or_else(|| std::env::temp_dir().join("FrameCut").join("logs"))
}

impl Config {
    /// A missing or broken file gives the defaults.
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut config: Self = toml::from_str(&text).unwrap_or_default();
        config.take_old_use_hardware(&text);
        config.take_old_export_dir();
        config.clamp_panels();
        config.clamp_choices();
        config
    }

    /// Before 0.5 the video card was a tick, `use_hardware`: a file that has
    /// it off and no `encoder` yet keeps to the processor.
    fn take_old_use_hardware(&mut self, text: &str) {
        let has_encoder = text
            .parse::<toml::Table>()
            .is_ok_and(|t| t.contains_key("encoder"));
        if !has_encoder && !self.use_hardware {
            self.encoder = EncoderChoice::Cpu;
        }
    }

    /// Values offered as a choice inside what is offered (a hand-edited file).
    pub fn clamp_choices(&mut self) {
        let d = Self::default();
        if !UI_SCALES.contains(&self.ui_scale) {
            self.ui_scale = d.ui_scale;
        }
        if !FRAME_STEPS.contains(&self.frame_step) {
            self.frame_step = d.frame_step;
        }
        if !JUMP_STEPS.contains(&self.jump_seconds) {
            self.jump_seconds = d.jump_seconds;
        }
        if self.name_template.trim().is_empty() {
            self.name_template = d.name_template;
        }
        if !CACHE_LIMITS.contains(&self.cache_limit_mb) {
            self.cache_limit_mb = d.cache_limit_mb;
        }
        if !GIF_FPS.contains(&self.gif_fps) {
            self.gif_fps = d.gif_fps;
        }
        if !GIF_WIDTHS.contains(&self.gif_width) {
            self.gif_width = d.gif_width;
        }
    }

    /// Panel sizes inside their ranges (a hand-edited or broken file).
    /// How they fit the window is decided when drawing.
    pub fn clamp_panels(&mut self) {
        self.panel_left_w = PANEL_LEFT_W.clamp(self.panel_left_w);
        self.panel_right_w = PANEL_RIGHT_W.clamp(self.panel_right_w);
        self.bottom_h = BOTTOM_H.clamp(self.bottom_h);
        self.timeline_h = self
            .timeline_h
            .filter(|h| h.is_finite())
            .map(|h| h.max(TIMELINE_H_MIN));
    }

    /// The one export folder of older versions becomes the first of the list.
    pub fn take_old_export_dir(&mut self) {
        if let Some(old) = self.export_dir.take()
            && !self.export_dirs.iter().any(|d| same_dir(&d.path, &old))
        {
            let selected = !self.export_dirs.iter().any(|d| d.selected);
            self.export_dirs.insert(
                0,
                ExportDir {
                    path: old,
                    selected,
                },
            );
        }
    }

    /// Adds a folder to the list, unless it is there already (then false).
    /// It is ticked when nothing else is: the first folder added is.
    pub fn add_export_dir(&mut self, path: PathBuf) -> bool {
        if self.export_dirs.iter().any(|d| same_dir(&d.path, &path)) {
            return false;
        }
        let selected = !self
            .export_dirs
            .iter()
            .any(|d| d.selected && d.path.is_dir());
        self.export_dirs.push(ExportDir { path, selected });
        true
    }

    /// Exports go to `to` instead of `from`, which could not be written to:
    /// `to` is added when it is not in the list and ticked, `from` unticked.
    pub fn replace_export_dir(&mut self, from: Option<&Path>, to: PathBuf) {
        if let Some(from) = from
            && !same_dir(from, &to)
        {
            for d in &mut self.export_dirs {
                if same_dir(&d.path, from) {
                    d.selected = false;
                }
            }
        }
        match self.export_dirs.iter_mut().find(|d| same_dir(&d.path, &to)) {
            Some(d) => d.selected = true,
            None => self.export_dirs.push(ExportDir {
                path: to,
                selected: true,
            }),
        }
    }

    /// Removes a folder; if it was the only ticked one, the first other
    /// folder that exists is ticked instead.
    pub fn remove_export_dir(&mut self, index: usize) {
        if index >= self.export_dirs.len() {
            return;
        }
        let removed = self.export_dirs.remove(index);
        if removed.selected
            && !self.export_dirs.iter().any(|d| d.selected)
            && let Some(other) = self.export_dirs.iter_mut().find(|d| d.path.is_dir())
        {
            other.selected = true;
        }
    }

    /// Unticks folders that are gone (deleted, a drive unplugged). Returns
    /// which folders are missing, in list order.
    pub fn untick_missing_dirs(&mut self) -> Vec<bool> {
        self.export_dirs
            .iter_mut()
            .map(|d| {
                let missing = !d.path.is_dir();
                if missing {
                    d.selected = false;
                }
                missing
            })
            .collect()
    }

    /// The ticked folders that exist, in list order.
    pub fn selected_export_dirs(&self) -> Vec<PathBuf> {
        self.export_dirs
            .iter()
            .filter(|d| d.selected && d.path.is_dir())
            .map(|d| d.path.clone())
            .collect()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// The saved language; when there is none (the first start, or the file
    /// was deleted) `detect` decides, and the choice is kept in the settings.
    /// Returns whether it was just decided, so that it can be saved at once.
    pub fn settle_language(&mut self, detect: impl FnOnce() -> Lang) -> (Lang, bool) {
        match self.language {
            Some(lang) => (lang, false),
            None => {
                let lang = detect();
                self.language = Some(lang);
                (lang, true)
            }
        }
    }

    /// Puts a file first in «Недавние», once, and forgets the oldest past
    /// [`MAX_RECENT`].
    /// Keeps `path` as a file this program made (see [`Self::recent_outputs`]).
    pub fn remember_output(&mut self, path: &Path) {
        self.recent_outputs.retain(|p| p != path);
        self.recent_outputs.insert(0, path.to_path_buf());
        self.recent_outputs.truncate(RECENT_OUTPUTS);
    }

    pub fn remember_recent(&mut self, file: RecentFile) {
        self.recent.retain(|r| !same_dir(&r.path, &file.path));
        self.recent.insert(0, file);
        self.recent.truncate(MAX_RECENT);
    }

    /// Takes a file out of «Недавние».
    pub fn forget_recent(&mut self, path: &Path) {
        self.recent.retain(|r| !same_dir(&r.path, path));
    }

    /// The first ticked export folder that exists: the one that gets the file.
    pub fn usable_export_dir(&self) -> Option<&Path> {
        self.export_dirs
            .iter()
            .find(|d| d.selected && d.path.is_dir())
            .map(|d| d.path.as_path())
    }

    /// Saves the current codec and precise settings under a name; a preset of
    /// that name (case aside) is overwritten. Returns its place in the list.
    pub fn save_precise_preset(&mut self, name: &str) -> Option<usize> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let preset = PrecisePreset {
            name: name.to_string(),
            codec: self.codec,
            settings: self.precise,
        };
        match self.precise_preset_named(name) {
            Some(k) => {
                self.precise_presets[k] = preset;
                Some(k)
            }
            None => {
                self.precise_presets.push(preset);
                Some(self.precise_presets.len() - 1)
            }
        }
    }

    /// The preset with this name, case aside.
    pub fn precise_preset_named(&self, name: &str) -> Option<usize> {
        let name = name.trim().to_lowercase();
        self.precise_presets
            .iter()
            .position(|p| p.name.to_lowercase() == name)
    }

    /// Takes a preset's codec and settings.
    pub fn apply_precise_preset(&mut self, index: usize) {
        if let Some(p) = self.precise_presets.get(index) {
            self.codec = p.codec;
            self.precise = p.settings;
        }
    }

    pub fn remove_precise_preset(&mut self, index: usize) {
        if index < self.precise_presets.len() {
            self.precise_presets.remove(index);
        }
    }

    /// The first preset that holds exactly the current codec and settings.
    pub fn current_precise_preset(&self) -> Option<usize> {
        self.precise_presets
            .iter()
            .position(|p| p.codec == self.codec && p.settings == self.precise)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recent(path: &str) -> RecentFile {
        RecentFile {
            path: PathBuf::from(path),
            size: 1,
            modified_ns: Some(1_700_000_000_000_000_000),
            duration: Some(4.0),
        }
    }

    #[test]
    fn recent_files_newest_first_once_and_at_most_twelve() {
        let mut c = Config::default();
        for k in 0..15 {
            c.remember_recent(recent(&format!(r"D:\Видео\{k}.mp4")));
        }
        assert_eq!(c.recent.len(), MAX_RECENT);
        assert_eq!(c.recent[0].path, PathBuf::from(r"D:\Видео\14.mp4"));
        // Opened again (written differently): moves to the top, not twice.
        c.remember_recent(recent(r"d:/видео/10.MP4"));
        assert_eq!(c.recent.len(), MAX_RECENT);
        assert_eq!(c.recent[0].path, PathBuf::from(r"d:/видео/10.MP4"));
        assert_eq!(
            c.recent
                .iter()
                .filter(|r| r.path.to_string_lossy().contains("10."))
                .count(),
            1
        );
        c.forget_recent(Path::new(r"D:\Видео\14.mp4"));
        assert!(c.recent.iter().all(|r| !r.path.ends_with("14.mp4")));
    }

    #[test]
    fn recent_files_survive_a_round_trip_and_old_settings_have_none() {
        let mut c = Config::default();
        c.remember_recent(recent(r"D:\клипы\матч 1.mp4"));
        c.remember_recent(RecentFile {
            path: PathBuf::from(r"D:\x.mkv"),
            size: 0,
            modified_ns: None,
            duration: None,
        });
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.recent, c.recent);
        assert_eq!(
            back.recent[1].modified().unwrap(),
            std::time::UNIX_EPOCH + std::time::Duration::from_nanos(1_700_000_000_000_000_000)
        );
        // Settings written before the list existed.
        let old: Config = toml::from_str("size_limit_mb = 25.0\n").unwrap();
        assert!(old.recent.is_empty());
        assert_eq!(old.size_limit_mb, 25.0);
        // ...and before the transitions could be turned off: they are on.
        assert!(old.animations);
        // ...and before Play had a choice: from the cut when outside it.
        assert_eq!(old.play_start, PlayStart::Auto);
    }

    #[test]
    fn the_language_is_detected_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // The first start: nothing saved, the system decides.
        let mut c = Config::load(&path);
        assert_eq!(c.language, None);
        let mut asked = 0;
        assert_eq!(
            c.settle_language(|| {
                asked += 1;
                Lang::Ru
            }),
            (Lang::Ru, true)
        );
        c.save(&path).unwrap();
        // Every later start: what was saved, the system is not asked.
        let mut again = Config::load(&path);
        assert_eq!(
            again.settle_language(|| {
                asked += 1;
                Lang::En
            }),
            (Lang::Ru, false)
        );
        assert_eq!(asked, 1);
        // Chosen in the settings: kept.
        again.language = Some(Lang::En);
        again.save(&path).unwrap();
        assert_eq!(Config::load(&path).language, Some(Lang::En));
        // Settings from before the choice existed read fine and have none.
        let old: Config =
            toml::from_str("size_limit_mb = 25.0\ncopy_to_clipboard = true\n").unwrap();
        assert_eq!(old.language, None);
        // The settings file deleted: asked again.
        std::fs::remove_file(&path).unwrap();
        let mut fresh = Config::load(&path);
        assert_eq!(fresh.settle_language(|| Lang::En), (Lang::En, true));
    }

    #[test]
    fn the_accent_is_kept_and_a_broken_one_costs_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let load = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Config::load(&path)
        };
        // A file from before the accent could be chosen.
        let old = load("size_limit_mb = 25.0\nanimations = false\n");
        assert_eq!(old.accent, DEFAULT_ACCENT);
        assert_eq!(old.accent.to_string(), "#e9b44c");
        assert!(!old.animations && old.size_limit_mb == 25.0);
        // Chosen: written as text and read back.
        let mine = Config {
            accent: Rgb([0x0a, 0x0b, 0xfc]),
            ..old
        };
        let text = toml::to_string_pretty(&mine).unwrap();
        assert!(text.contains("accent = \"#0a0bfc\"\n"), "{text}");
        assert_eq!(load(&text), mine);
        // Not a colour: the default, and the rest of the file is still read.
        for odd in [
            "\"blue\"",
            "\"#12345\"",
            "\"#+12345\"",
            "\"\"",
            "7",
            "[1, 2, 3]",
        ] {
            let c = load(&format!("accent = {odd}\nsize_limit_mb = 25.0\n"));
            assert_eq!((c.accent, c.size_limit_mb), (DEFAULT_ACCENT, 25.0), "{odd}");
        }
        assert_eq!(Rgb::parse(" E9B44C "), Some(DEFAULT_ACCENT));
    }

    #[test]
    fn the_new_settings_read_from_old_files_with_their_defaults() {
        let old: Config = toml::from_str("size_limit_mb = 25.0\nanimations = false\n").unwrap();
        assert!(old.remux_audio_to_aac, "on by default");
        assert!(!old.smooth_timeline, "off by default: a beta");
        assert!(!Config::default().smooth_timeline);
        let on: Config = toml::from_str("smooth_timeline = true\n").unwrap();
        let back: Config = toml::from_str(&toml::to_string_pretty(&on).unwrap()).unwrap();
        assert!(
            on.smooth_timeline && back.smooth_timeline,
            "kept when turned on"
        );
        assert_eq!(old.accent, DEFAULT_ACCENT, "no accent in older files");
        // 0.6.8 knew the accent, but not that it can stay on the timeline.
        let old_blue: Config = toml::from_str("accent = \"#5a95ee\"\n").unwrap();
        for c in [&old, &old_blue, &Config::default()] {
            assert!(c.accent_timeline_only, "on by default");
        }
        let off: Config = toml::from_str("accent_timeline_only = false\n").unwrap();
        let back: Config = toml::from_str(&toml::to_string_pretty(&off).unwrap()).unwrap();
        assert!(!off.accent_timeline_only && back == off, "kept when off");
        assert!(!old.trash_source_after_export, "off by default");
        assert!(!old.trash_source_after_remux, "off by default");
        assert!(old.trash_confirm, "asks by default");
        assert!(old.encode_speeds.is_empty() && old.recent_outputs.is_empty());
        assert!(old.export_low_priority, "on by default");
        assert_eq!(old.hw_preview_decode, HwDecode::Auto);
        assert!(!old.perf_log, "off by default");
        assert_eq!(old.preview_quality, PreviewQuality::Auto);
        assert!(!old.ask_name_before_export, "off by default");
        assert_eq!(old.export_name, None);
        let odd: Config = toml::from_str("preview_quality = \"ultra\"\n").unwrap();
        assert_eq!(odd.preview_quality, PreviewQuality::Auto);
        // 0.5.0 knew no WebM, GIF or update check.
        assert_eq!(old.output_format, OutputFormat::Mp4);
        assert_eq!((old.gif_fps, old.gif_width), (15, 480));
        assert!(old.check_updates, "on by default");
        assert_eq!(
            (old.update_checked, old.update_available.clone()),
            (0, None)
        );
        let chosen: Config = toml::from_str(
            "output_format = \"gif\"\ngif_fps = 20\ngif_width = 0\ncheck_updates = false\nupdate_checked = 1700000000\n\
             [update_available]\nversion = \"0.6.0\"\npage = \"https://github.com/o/r/releases/tag/v0.6.0\"\n",
        )
        .unwrap();
        assert_eq!(
            (chosen.output_format, chosen.gif_fps, chosen.gif_width),
            (OutputFormat::Gif, 20, 0)
        );
        assert!(!chosen.check_updates);
        assert_eq!(
            chosen.update_available.map(|u| u.version),
            Some("0.6.0".into())
        );
        // A later version's format, odd numbers: defaults, the rest kept.
        let dir = tempfile::tempdir().unwrap();
        let odd_path = dir.path().join("odd.toml");
        std::fs::write(&odd_path, "output_format = \"av1-in-the-future\"\ngif_fps = 7\ngif_width = 333\nsize_limit_mb = 25.0\n").unwrap();
        let odd = Config::load(&odd_path);
        assert_eq!(
            (
                odd.output_format,
                odd.gif_fps,
                odd.gif_width,
                odd.size_limit_mb
            ),
            (OutputFormat::Mp4, 15, 480, 25.0)
        );
        let mut saved = Config {
            output_format: OutputFormat::WebM,
            ..Config::default()
        };
        saved.save(&odd_path).unwrap();
        saved = Config::load(&odd_path);
        assert_eq!(saved.output_format, OutputFormat::WebM);
        // The switch of before reads as Auto or Off.
        let on: Config = toml::from_str("hw_preview_decode = true\n").unwrap();
        let off: Config = toml::from_str("hw_preview_decode = false\n").unwrap();
        let named: Config = toml::from_str("hw_preview_decode = \"On\"\n").unwrap();
        assert_eq!(
            (
                on.hw_preview_decode,
                off.hw_preview_decode,
                named.hw_preview_decode
            ),
            (HwDecode::Auto, HwDecode::Off, HwDecode::On)
        );
        assert_eq!(
            (old.export_threads, old.window_full, old.window_compact),
            (ExportThreads::Auto, None, None)
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut c = Config {
            trash_source_after_export: true,
            trash_confirm: false,
            ..Config::default()
        };
        c.encode_speeds
            .insert("nvenc/h264/1080/precise".into(), 6.5);
        c.remember_output(Path::new(r"D:\cuts\a_cut.mp4"));
        c.remember_output(Path::new(r"D:\cuts\b_cut.mp4"));
        c.remember_output(Path::new(r"D:\cuts\a_cut.mp4"));
        assert_eq!(
            c.recent_outputs,
            [
                PathBuf::from(r"D:\cuts\a_cut.mp4"),
                PathBuf::from(r"D:\cuts\b_cut.mp4")
            ]
        );
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path), c);
        for k in 0..RECENT_OUTPUTS + 5 {
            c.remember_output(&PathBuf::from(format!("{k}.mp4")));
        }
        assert_eq!(c.recent_outputs.len(), RECENT_OUTPUTS);
    }

    #[test]
    fn the_first_start_hint_flag_reads_from_old_settings() {
        // A 0.4 file knows nothing of the hint: it shows.
        let old: Config =
            toml::from_str("size_limit_mb = 25.0\ncopy_to_clipboard = true\nanimations = false\n")
                .unwrap();
        assert!(!old.onboarding_dismissed);
        assert!(!Config::default().onboarding_dismissed);
        // «Больше не показывать» is kept across a save.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        Config {
            onboarding_dismissed: true,
            ..Config::default()
        }
        .save(&path)
        .unwrap();
        assert!(Config::load(&path).onboarding_dismissed);
    }

    #[test]
    fn where_play_starts_is_kept() {
        for how in [PlayStart::Auto, PlayStart::CutStart, PlayStart::Playhead] {
            let c = Config {
                play_start: how,
                ..Config::default()
            };
            let back: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
            assert_eq!(back.play_start, how);
        }
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(text.contains("play_start = \"Auto\""), "{text}");
    }

    #[test]
    fn a_recent_file_is_described_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("клип.mp4");
        std::fs::write(&file, b"12345").unwrap();
        let r = RecentFile::of(&file, 7.5);
        assert_eq!(r.size, 5);
        assert_eq!(r.duration, Some(7.5));
        assert_eq!(
            crate::cache::key_of(&file, r.size, r.modified()),
            crate::cache::media_key(&file).unwrap(),
            "the stored time names the same thumbnail"
        );
        assert_eq!(
            RecentFile::of(&dir.path().join("нет.mp4"), f64::NAN).modified_ns,
            None
        );
    }

    #[test]
    fn old_settings_are_copied_once() {
        let root = std::env::temp_dir().join(format!("framecut-migration-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join(r"QuickCut\config"), root.join(r"FrameCut\config"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.toml"), "size_limit_mb = 7.5\n").unwrap();

        assert_eq!(
            migrate_settings(&old, &new).unwrap(),
            Migration::Copied(old.join("config.toml"))
        );
        assert_eq!(Config::load(&new.join("config.toml")).size_limit_mb, 7.5);
        assert!(new.join(MIGRATION_MARK).exists());
        assert!(
            old.join("config.toml").exists(),
            "the old version keeps its settings"
        );

        // Marked: a deleted file is not brought back, and new settings are not overwritten.
        std::fs::remove_file(new.join("config.toml")).unwrap();
        assert_eq!(migrate_settings(&old, &new).unwrap(), Migration::NotNeeded);
        assert!(!new.join("config.toml").exists());

        // FrameCut already has settings: they win.
        std::fs::remove_dir_all(&new).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("config.toml"), "size_limit_mb = 25.0\n").unwrap();
        assert_eq!(migrate_settings(&old, &new).unwrap(), Migration::NotNeeded);
        assert_eq!(Config::load(&new.join("config.toml")).size_limit_mb, 25.0);

        // Nothing old: nothing is created.
        let empty = root.join("nobody");
        assert_eq!(
            migrate_settings(&root.join("absent"), &empty).unwrap(),
            Migration::NotNeeded
        );
        assert!(!empty.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn round_trip_with_cyrillic_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("вложенная папка").join("config.toml");
        let config = Config {
            export_dirs: vec![
                ExportDir {
                    path: PathBuf::from(r"D:\Видео\Нарезки с пробелом"),
                    selected: true,
                },
                ExportDir {
                    path: PathBuf::from(r"E:\Clips"),
                    selected: false,
                },
            ],
            mode: ExportMode::Precise,
            codec: VideoCodec::H265,
            precise: PreciseSettings {
                short_side: Some(720),
                fps: Some(29.97),
                video_mbps: Some(2.5),
                audio: false,
                audio_kbps: Some(96),
            },
            precise_presets: vec![PrecisePreset {
                name: "Телефон «720p»".into(),
                codec: VideoCodec::H265,
                settings: PreciseSettings {
                    short_side: Some(720),
                    ..PreciseSettings::default()
                },
            }],
            audio_mode: AudioMode::Separate,
            use_hardware: false,
            browse_dir: Some(PathBuf::from(r"E:\Videos\nvidia\Valorant")),
            show_browser: false,
            size_limit_mb: 8.0,
            show_size_limit: false,
            auto_copy_to_clipboard: false,
            menu_sizes: vec![8.0, 50.0, 7.5],
            compress_target: CompressTarget::ExportDir,
            compact_size: [700.0, 480.5],
            after_save: AfterSave::Close,
            notice_seconds: 2.5,
            panel_left_w: 320.5,
            panel_right_w: 410.0,
            bottom_h: 96.0,
            timeline_h: Some(260.0),
            ..Config::default()
        };
        let mut config = config;
        config.keybinds.set(crate::keybinds::Action::Loop, None);
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
    }

    /// The blocks of the export panel could once be folded: such a file is
    /// read like any other, and the list is gone from it once it is saved.
    #[test]
    fn a_file_with_folded_blocks_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let old = "size_limit_mb = 8.0\n\
                   folded_cards = [\"format\", \"mode\", \"video\", \"size\", \"audio\", \"result\"]\n\
                   panel_right_w = 410.0\n";
        std::fs::write(&path, old).unwrap();
        let config = Config::load(&path);
        assert_eq!((config.size_limit_mb, config.panel_right_w), (8.0, 410.0));
        config.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("folded_cards"), "{saved}");
        assert_eq!(Config::load(&path), config);
    }

    #[test]
    fn precise_presets_are_saved_applied_and_removed() {
        let mut c = Config::default();
        assert_eq!(c.current_precise_preset(), None);
        assert_eq!(c.save_precise_preset("   "), None, "a name is needed");
        c.precise.short_side = Some(720);
        c.precise.video_mbps = Some(3.0);
        assert_eq!(c.save_precise_preset(" Телефон "), Some(0));
        assert_eq!(c.precise_presets[0].name, "Телефон");
        assert_eq!(c.current_precise_preset(), Some(0));

        c.codec = VideoCodec::H265;
        c.precise = PreciseSettings {
            audio: false,
            ..PreciseSettings::default()
        };
        assert_eq!(c.current_precise_preset(), None, "settings changed since");
        assert_eq!(c.save_precise_preset("Без звука"), Some(1));
        // The same name, other letter case: overwritten, not added.
        c.precise.fps = Some(30.0);
        assert_eq!(c.save_precise_preset("без ЗВУКА"), Some(1));
        assert_eq!(c.precise_presets.len(), 2);
        assert_eq!(c.precise_presets[1].settings.fps, Some(30.0));

        c.apply_precise_preset(0);
        assert_eq!(
            (c.codec, c.precise.short_side, c.precise.audio),
            (VideoCodec::H264, Some(720), true)
        );
        assert_eq!(c.current_precise_preset(), Some(0));
        c.remove_precise_preset(0);
        c.remove_precise_preset(5);
        assert_eq!(c.precise_presets.len(), 1);
        assert_eq!(c.current_precise_preset(), None);
    }

    #[test]
    fn the_old_quality_setting_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "mode = \"Precise\"\nquality = \"High\"\nsize_limit_mb = 25.0\n",
        )
        .unwrap();
        let config = Config::load(&path);
        assert_eq!(
            (config.mode, config.size_limit_mb),
            (ExportMode::Precise, 25.0)
        );
        assert_eq!(config.precise, PreciseSettings::default(), "as the source");
    }

    #[test]
    fn the_old_export_folder_becomes_the_first_of_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "export_dir = 'D:\\Clips'\nsize_limit_mb = 25.0\n").unwrap();
        let config = Config::load(&path);
        assert_eq!(
            config.export_dirs,
            [ExportDir {
                path: PathBuf::from(r"D:\Clips"),
                selected: true
            }]
        );
        assert_eq!(config.export_dir, None);
        // An old preset is kept as a value of its own.
        assert_eq!(config.size_limit_mb, 25.0);
        assert_eq!(preset_of(config.size_limit_mb), None);
        // Saved: the old key is gone, the list stays.
        config.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("export_dir ="), "{text}");
        assert_eq!(Config::load(&path), config);
    }

    #[test]
    fn export_folders_add_remove_and_tick() {
        let root = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            root.path().join("a"),
            root.path().join("b"),
            root.path().join("c"),
        );
        for d in [&a, &b] {
            std::fs::create_dir(d).unwrap();
        }
        let mut config = Config::default();
        assert!(config.usable_export_dir().is_none());
        assert!(config.add_export_dir(a.clone()));
        assert!(config.add_export_dir(b.clone()));
        assert!(config.add_export_dir(c.clone()));
        // The same folder written another way is not added again.
        let shouted = PathBuf::from(format!("{}\\", a.display().to_string().to_uppercase()));
        assert!(!config.add_export_dir(shouted));
        assert_eq!(
            config
                .export_dirs
                .iter()
                .map(|d| d.selected)
                .collect::<Vec<_>>(),
            [true, false, false]
        );
        assert_eq!(config.usable_export_dir(), Some(a.as_path()));

        config.export_dirs[1].selected = true;
        config.export_dirs[2].selected = true;
        // "c" does not exist: never a target, and unticked when looked at.
        assert_eq!(config.selected_export_dirs(), [a.clone(), b.clone()]);
        assert_eq!(config.untick_missing_dirs(), [false, false, true]);
        assert!(!config.export_dirs[2].selected);

        // Removing the only ticked folder ticks another that exists.
        config.export_dirs[1].selected = false;
        config.remove_export_dir(0);
        assert_eq!(config.selected_export_dirs(), std::slice::from_ref(&b));
        config.remove_export_dir(7);
        assert_eq!(config.export_dirs.len(), 2);
    }

    #[test]
    fn another_folder_takes_the_place_of_a_failed_one() {
        let ticked = |c: &Config| -> Vec<(PathBuf, bool)> {
            let dirs = c.export_dirs.iter();
            dirs.map(|d| (d.path.clone(), d.selected)).collect()
        };
        let (a, b, c) = (Path::new("D:/a"), Path::new("D:/b"), Path::new("D:/c"));
        let mut config = Config {
            export_dirs: vec![
                ExportDir {
                    path: a.into(),
                    selected: true,
                },
                ExportDir {
                    path: b.into(),
                    selected: false,
                },
            ],
            ..Config::default()
        };
        // One from the list, a new one, and the failed one itself.
        config.replace_export_dir(Some(a), b.into());
        assert_eq!(ticked(&config), [(a.into(), false), (b.into(), true)]);
        config.replace_export_dir(Some(b), c.into());
        assert_eq!(
            ticked(&config),
            [(a.into(), false), (b.into(), false), (c.into(), true)]
        );
        config.replace_export_dir(Some(c), c.into());
        assert!(config.export_dirs[2].selected);
        config.replace_export_dir(None, a.into());
        assert!(config.export_dirs[0].selected && config.export_dirs[2].selected);
    }

    #[test]
    fn panel_sizes_are_kept_in_their_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let c = Config::load(&path);
        assert_eq!(
            (c.panel_left_w, c.panel_right_w, c.bottom_h, c.timeline_h),
            (280.0, 320.0, 60.0, None)
        );
        std::fs::write(
            &path,
            "panel_left_w = 5000.0\npanel_right_w = 10.0\nbottom_h = 400.0\ntimeline_h = 20.0\n",
        )
        .unwrap();
        let c = Config::load(&path);
        assert_eq!(
            (c.panel_left_w, c.panel_right_w, c.bottom_h, c.timeline_h),
            (480.0, 160.0, 160.0, Some(180.0))
        );
        assert_eq!(PANEL_LEFT_W.clamp(f32::NAN), 280.0);
        // The old file panel width is not read.
        std::fs::write(&path, "browser_width = 300.0\n").unwrap();
        assert_eq!(Config::load(&path).panel_left_w, 280.0);
    }

    #[test]
    fn limit_presets() {
        assert_eq!(DEFAULT_LIMIT_MB, 20.0);
        assert_eq!(PRESETS.map(|p| p.limit_mb), [20.0, 50.0, 100.0]);
        assert_eq!(PRESETS[0].label, "Discord");
        assert_eq!(preset_of(50.0), Some(1));
        assert_eq!(preset_of(10.0), None);
        assert_eq!(Config::default().size_limit_mb, 20.0);
    }

    #[test]
    fn broken_or_partial_files_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "mode = \"Precise\"\n").unwrap();
        let config = Config::load(&path);
        assert_eq!(config.mode, ExportMode::Precise);
        assert!(config.use_hardware);
        assert!(config.show_browser, "older files get the file panel");
        assert!(config.auto_copy_to_clipboard);
        assert!(config.show_size_limit, "older files show the limit");
        // The setting's name before 0.5.
        std::fs::write(&path, "copy_to_clipboard = false\n").unwrap();
        assert!(!Config::load(&path).auto_copy_to_clipboard);
        std::fs::write(&path, "mode = \"Precise\"\n").unwrap();
        assert_eq!(config.size_limit_mb, DEFAULT_LIMIT_MB);
        assert_eq!(
            config.keybinds,
            Keybinds::default(),
            "older files get the default shortcuts"
        );
        assert_eq!(
            config.menu_sizes,
            [10.0, 25.0],
            "older files get the menu sizes"
        );
        assert_eq!(config.compress_target, CompressTarget::NextToSource);
        std::fs::write(&path, "not toml at all [").unwrap();
        assert_eq!(Config::load(&path), Config::default());
    }

    #[test]
    fn settings_added_in_0_5_have_defaults_and_odd_values_settle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // A file of 0.4: every new setting at its default.
        std::fs::write(&path, "mode = \"Fast\"\nanimations = false\n").unwrap();
        let old = Config::load(&path);
        assert!(!old.animations);
        assert_eq!(old.name_template, DEFAULT_NAME_TEMPLATE);
        assert!(
            old.open_last_folder && old.notify_on_export && !old.sound_on_export && old.list_thumbs
        );
        assert_eq!(
            (old.frame_step, old.jump_seconds, old.ui_scale),
            (1, 5.0, 100)
        );
        assert_eq!(
            (old.list_density, old.wave_mode),
            (ListDensity::Comfortable, WaveMode::Normalized)
        );
        // Words a newer version may write, and numbers nobody offers: the
        // defaults, while the rest of the file is kept.
        std::fs::write(
            &path,
            "animations = false\nwave_mode = \"sparkly\"\nlist_density = \"compact\"\nui_scale = 333\nframe_step = 7\njump_seconds = 2.0\nname_template = \"  \"\n",
        )
        .unwrap();
        let odd = Config::load(&path);
        assert!(!odd.animations);
        assert_eq!(odd.wave_mode, WaveMode::Normalized);
        assert_eq!(odd.list_density, ListDensity::Compact);
        assert_eq!(
            (odd.ui_scale, odd.frame_step, odd.jump_seconds),
            (100, 1, 2.0)
        );
        assert_eq!(odd.name_template, DEFAULT_NAME_TEMPLATE);
        // Written and read back the same.
        odd.save(&path).unwrap();
        assert_eq!(Config::load(&path), odd);
    }

    #[test]
    fn the_old_video_card_tick_becomes_the_encoder_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let load = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Config::load(&path)
        };
        assert_eq!(load("use_hardware = false\n").encoder, EncoderChoice::Cpu);
        assert_eq!(load("use_hardware = true\n").encoder, EncoderChoice::Auto);
        assert_eq!(load("").encoder, EncoderChoice::Auto);
        // Chosen since: the choice stands.
        assert_eq!(
            load("use_hardware = false\nencoder = \"nvidia\"\n").encoder,
            EncoderChoice::Nvidia
        );
        let c = load(
            "encoder = \"quantum\"\ngpu_quality = \"better\"\nhw_fallback = false\ncache_limit_mb = 3\n",
        );
        assert_eq!(
            (c.encoder, c.gpu_quality, c.hw_fallback, c.cache_limit_mb),
            (EncoderChoice::Auto, GpuQuality::Better, false, 500)
        );
        for choice in EncoderChoice::ALL {
            assert_eq!(EncoderChoice::from(String::from(choice)), choice);
        }
        for q in GpuQuality::ALL {
            assert_eq!(GpuQuality::from(String::from(q)), q);
        }
    }

    #[test]
    fn missing_export_dir_is_not_usable() {
        let config = Config {
            export_dirs: vec![ExportDir {
                path: PathBuf::from(r"Z:\нет такой папки\x"),
                selected: true,
            }],
            ..Config::default()
        };
        assert!(config.usable_export_dir().is_none());
        assert!(config.selected_export_dirs().is_empty());
    }

    #[test]
    fn menu_sizes_are_distinct_and_few() {
        let config = Config {
            menu_sizes: vec![10.0, 25.0, 10.0, -1.0, f64::NAN, 50.0, 8.0, 100.0],
            ..Config::default()
        };
        assert_eq!(menu_sizes(&config), [8.0, 10.0, 25.0, 50.0, 100.0]);
    }

    #[test]
    fn the_compress_list_keeps_one_to_six_distinct_sizes_in_order() {
        let mut list = vec![25.0, 10.0];
        assert_eq!(
            check_menu_size(&list, 10.0, None),
            Err(MenuSizeRefusal::Duplicate)
        );
        assert_eq!(
            check_menu_size(&list, 0.0, None),
            Err(MenuSizeRefusal::NotPositive)
        );
        assert_eq!(
            check_menu_size(&list, -5.0, None),
            Err(MenuSizeRefusal::NotPositive)
        );
        assert_eq!(
            check_menu_size(&list, f64::NAN, None),
            Err(MenuSizeRefusal::NotPositive)
        );
        // An item may keep its own value, not take another's.
        assert_eq!(check_menu_size(&list, 25.0, Some(0)), Ok(()));
        assert_eq!(
            check_menu_size(&list, 10.0, Some(0)),
            Err(MenuSizeRefusal::Duplicate)
        );
        for mb in [8.0, 50.0, 100.0, 500.0] {
            assert_eq!(check_menu_size(&list, mb, None), Ok(()));
            list.push(mb);
        }
        assert_eq!(list.len(), MAX_MENU_SIZES);
        assert_eq!(
            check_menu_size(&list, 7.0, None),
            Err(MenuSizeRefusal::Full)
        );
        // A full list still lets an item change.
        assert_eq!(check_menu_size(&list, 7.0, Some(2)), Ok(()));
        tidy_menu_sizes(&mut list);
        assert_eq!(list, [8.0, 10.0, 25.0, 50.0, 100.0, 500.0]);
        assert!(can_remove_menu_size(&list));
        assert!(!can_remove_menu_size(&[10.0]));
        let mut seven = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        tidy_menu_sizes(&mut seven);
        assert_eq!(seven.len(), MAX_MENU_SIZES);
    }

    #[test]
    fn a_window_off_every_monitor_comes_back_on_the_primary() {
        let primary = ScreenArea {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        let left = ScreenArea {
            x: -2560,
            y: -200,
            w: 2560,
            h: 1400,
        };
        let both = [primary, left];
        let place = |x, y, w, h| WindowPlace {
            x,
            y,
            w,
            h,
            maximized: false,
        };
        // Fully on a monitor, or on the second one: stays.
        assert_eq!(
            restore_place(place(100, 80, 1280, 760), &both, primary),
            place(100, 80, 1280, 760)
        );
        assert_eq!(
            restore_place(place(-2000, 0, 1280, 760), &both, primary),
            place(-2000, 0, 1280, 760)
        );
        // Partly off, with enough of its top showing: stays.
        assert_eq!(
            restore_place(place(1800, 900, 1280, 760), &both, primary),
            place(1800, 900, 1280, 760)
        );
        // The second monitor is gone: centred on the primary.
        assert_eq!(
            restore_place(place(-2000, 0, 1280, 760), &[primary], primary),
            place(320, 140, 1280, 760)
        );
        // Only a sliver shows: not enough to take it by.
        assert_eq!(
            restore_place(place(1900, 0, 1280, 760), &[primary], primary),
            place(320, 140, 1280, 760)
        );
        // Far away and larger than the screen: centred and made to fit.
        let big = WindowPlace {
            x: 9000,
            y: 9000,
            w: 4000,
            h: 3000,
            maximized: true,
        };
        let got = restore_place(big, &[primary], primary);
        assert_eq!(
            got,
            WindowPlace {
                x: 0,
                y: 0,
                w: 1920,
                h: 1040,
                maximized: true
            }
        );
        // No monitors known at all: the primary still takes it.
        assert_eq!(
            restore_place(place(-5000, -5000, 800, 600), &[], primary),
            place(560, 220, 800, 600)
        );
        // A primary that does not start at 0 (taskbar on the left).
        let shifted = ScreenArea {
            x: 64,
            y: 0,
            w: 1856,
            h: 1080,
        };
        assert_eq!(
            restore_place(place(-5000, 0, 800, 600), &[shifted], shifted),
            place(592, 240, 800, 600)
        );
    }

    #[test]
    fn the_window_place_and_the_speed_settings_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let c = Config {
            window_full: Some(WindowPlace {
                x: -1200,
                y: 30,
                w: 1280,
                h: 760,
                maximized: true,
            }),
            window_compact: Some(WindowPlace {
                x: 10,
                y: 20,
                w: 760,
                h: 520,
                maximized: false,
            }),
            hw_preview_decode: HwDecode::Off,
            perf_log: true,
            preview_quality: PreviewQuality::Low,
            ask_name_before_export: true,
            export_name: Some("{name} final".into()),
            export_low_priority: false,
            export_threads: ExportThreads::Half,
            ..Config::default()
        };
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path), c);
        // An older place without `maximized` still reads.
        let old: Config = toml::from_str("[window_full]\nx = 1\ny = 2\nw = 3\nh = 4\n").unwrap();
        assert_eq!(
            old.window_full,
            Some(WindowPlace {
                x: 1,
                y: 2,
                w: 3,
                h: 4,
                maximized: false
            })
        );
    }

    #[test]
    fn half_the_threads_is_at_least_one() {
        assert_eq!(ExportThreads::Auto.count(16), None);
        assert_eq!(ExportThreads::Half.count(16), Some(8));
        assert_eq!(ExportThreads::Half.count(3), Some(1));
        assert_eq!(ExportThreads::Half.count(1), Some(1));
        assert_eq!(ExportThreads::All.count(12), Some(12));
        assert_eq!(ExportThreads::All.count(0), Some(1));
    }
}
