//! End-to-end checks against real ffmpeg. Skipped when ffmpeg is not installed.
//!
//! The fixture is a 60 fps recording with a keyframe every 2 s and two audio
//! tracks: "Игра" with a 440 Hz tone and "Микрофон" with 1000 Hz.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use framecut_core::config::{AudioMode, ExportMode, OutputFormat, PreciseSettings, VideoCodec};
use framecut_core::decode::{self, AudioPipe, Seek, VideoPipe};
use framecut_core::encoders::{self, Encoder};
use framecut_core::export::{self, Job, Pass, Settings, Stage, TrackSetting};
use framecut_core::sizefit;
use framecut_core::{
    CancelToken, FfTools, MediaInfo, frames, listthumbs, probe, remux, thumbs, waveform,
};

fn tools() -> Option<&'static FfTools> {
    static TOOLS: OnceLock<Option<FfTools>> = OnceLock::new();
    TOOLS.get_or_init(|| FfTools::locate().ok()).as_ref()
}

macro_rules! require_ffmpeg {
    () => {
        match tools() {
            Some(t) => t,
            None => {
                eprintln!("ffmpeg/ffprobe not found, skipping");
                return;
            }
        }
    };
}

fn ffmpeg(tools: &FfTools, args: &[&str]) {
    let status = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "error", "-y"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg {args:?}");
}

fn fixtures() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("фикстуры с пробелом");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Creates a fixture once per test run.
fn fixture(name: &str, make: impl FnOnce(&FfTools, &str)) -> PathBuf {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = fixtures().join(name);
    if !path.exists() {
        let tmp = fixtures().join(format!("tmp-{name}"));
        make(tools().unwrap(), tmp.to_str().unwrap());
        std::fs::rename(&tmp, &path).unwrap();
    }
    path
}

/// 60 fps, 20 s; every frame is one solid colour that encodes its number.
const NUMBERED: &str = "nullsrc=s=320x180:r=60:d=20,format=rgb24,\
    geq=r='mod(N,16)*16+8':g='mod(floor(N/16),16)*16+8':b='floor(N/256)*16+8'";

/// The frame number of a picture of a [`NUMBERED`] video.
fn frame_number(p: &decode::Picture) -> u32 {
    let (w, h) = (p.width as usize, p.height as usize);
    let mut sum = [0u64; 3];
    let mut count = 0u64;
    for y in h / 3..2 * h / 3 {
        for x in w / 3..2 * w / 3 {
            let i = (y * w + x) * 4;
            for c in 0..3 {
                sum[c] += p.rgba[i + c] as u64;
            }
            count += 1;
        }
    }
    let digit = |c: usize| ((sum[c] as f64 / count as f64 - 8.0) / 16.0).round() as u32;
    digit(0) + 16 * digit(1) + 256 * digit(2)
}

fn frame_at(tools: &FfTools, path: &Path, t: f64, seek: Seek) -> u32 {
    let i = info(tools, path);
    let p = decode::frame(tools, &i, t, seek, (160, 90), false, &CancelToken::new())
        .unwrap()
        .unwrap();
    frame_number(&p)
}

fn game_recording() -> PathBuf {
    fixture("игра 2 дорожки.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                NUMBERED,
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=20",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000:duration=20",
                // lavfi's sine has an amplitude of 1/8; bring both tones to 0.5.
                "-filter_complex",
                "[1:a]volume=4,pan=stereo|c0=c0|c1=c0[g];[2:a]volume=4[m]",
                "-map",
                "0:v",
                "-map",
                "[g]",
                "-map",
                "[m]",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "10",
                "-g",
                "120",
                "-keyint_min",
                "120",
                "-sc_threshold",
                "0",
                "-bf",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-metadata:s:a:0",
                "handler_name=Игра",
                "-metadata:s:a:1",
                "handler_name=Микрофон",
                "-f",
                "mp4",
                out,
            ],
        )
    })
}

/// Like OBS: MKV, B-frames, open GOP. Keyframes every 2 s.
fn mkv_with_b_frames() -> PathBuf {
    fixture("obs b-кадры.mkv", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                NUMBERED,
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=20",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "10",
                "-g",
                "120",
                "-keyint_min",
                "120",
                "-sc_threshold",
                "0",
                "-bf",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-f",
                "matroska",
                out,
            ],
        )
    })
}

/// HEVC in MKV with B-frames and open GOP: its reordering delay is larger than
/// ffprobe's has_b_frames suggests.
fn hevc_mkv_with_b_frames() -> PathBuf {
    fixture("hevc b-кадры.mkv", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                NUMBERED,
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=20",
                "-c:v",
                "libx265",
                "-preset",
                "veryfast",
                "-crf",
                "12",
                "-g",
                "120",
                "-keyint_min",
                "120",
                "-x265-params",
                "log-level=error:scenecut=0:bframes=4:open-gop=1",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-f",
                "matroska",
                out,
            ],
        )
    })
}

fn rotated_phone_video() -> PathBuf {
    let plain = fixture("plain.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=4",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "mp4",
                out,
            ],
        )
    });
    fixture("телефон.mp4", |t, out| {
        let plain = plain.to_str().unwrap();
        // `-display_rotation` is ffmpeg 7.0's; the bundled 6.0 writes the
        // same rotation from the old `rotate` tag.
        let rotated = Command::new(&t.ffmpeg)
            .args(["-hide_banner", "-v", "error", "-y"])
            .args(["-display_rotation:v:0", "90", "-i", plain])
            .args(["-c", "copy", "-f", "mp4", out])
            .status()
            .unwrap()
            .success();
        if !rotated {
            ffmpeg(
                t,
                &[
                    "-i",
                    plain,
                    "-c",
                    "copy",
                    "-metadata:s:v:0",
                    "rotate=90",
                    "-f",
                    "mp4",
                    out,
                ],
            )
        }
    })
}

/// 720p60, 30 s of moving noise: it takes every bit it is given. Two tracks.
fn noisy_recording() -> PathBuf {
    fixture("шумная запись 720p60.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=1280x720:r=60:d=30,noise=alls=24:allf=t+u",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000:duration=30",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "16",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-f",
                "mp4",
                out,
            ],
        )
    })
}

fn pcm_mkv() -> PathBuf {
    let src = game_recording();
    fixture("pcm звук.mkv", |t, out| {
        let src = src.to_str().unwrap();
        ffmpeg(
            t,
            &[
                "-i",
                src,
                "-map",
                "0",
                "-c:v",
                "copy",
                "-c:a",
                "pcm_s16le",
                "-f",
                "matroska",
                out,
            ],
        )
    })
}

fn silent_video() -> PathBuf {
    fixture("без звука.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=5",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "mp4",
                out,
            ],
        )
    })
}

fn info(tools: &FfTools, path: &Path) -> MediaInfo {
    probe::probe(tools, path, &CancelToken::new()).unwrap()
}

fn out_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("экспорт {name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(mode: ExportMode, audio_mode: AudioMode, tracks: &[(bool, f32)]) -> Settings {
    Settings {
        format: OutputFormat::Mp4,
        gif: Default::default(),
        mode,
        codec: VideoCodec::H264,
        precise: PreciseSettings::default(),
        encoder: Encoder::Cpu,
        tuning: Default::default(),
        fallback: true,
        audio_mode,
        tracks: tracks
            .iter()
            .map(|&(enabled, volume)| TrackSetting { enabled, volume })
            .collect(),
        size_limit_mb: 10.0,
    }
}

fn export(
    tools: &FfTools,
    info: &MediaInfo,
    start: f64,
    end: f64,
    s: Settings,
    dir: &Path,
) -> export::Done {
    let job = Job {
        info: info.clone(),
        start,
        end,
        settings: s,
        dir: dir.to_path_buf(),
        log_dir: dir.join("logs"),
        work_dir: dir.join("work"),
        suffix: export::CUT_SUFFIX.into(),
        name: None,
        copy_to: Vec::new(),
        replace: Vec::new(),
    };
    let done = export::run(tools, &job, &CancelToken::new(), |_| {})
        .unwrap_or_else(|f| panic!("{}", f.message));
    // Every export here comes out as long as asked: no warning.
    assert_eq!(
        done.warning,
        None,
        "{} {:?} {start}..{end}",
        info.path.display(),
        job.settings.mode
    );
    // Nothing unfinished is left next to it.
    let leftovers: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(export::TEMP_PREFIX)
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    done
}

/// The first channel of one audio stream. (`-ac 1` would sum both channels at
/// -3 dB each and distort the measured levels.)
fn audio_samples(tools: &FfTools, path: &Path, stream: usize) -> Vec<f32> {
    let out = Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            &format!("0:a:{stream}"),
            "-af",
            "pan=mono|c0=c0",
            "-ar",
            "48000",
        ])
        .args(["-f", "f32le", "-"])
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

/// Amplitude of a sine at `freq` (Goertzel).
fn tone(samples: &[f32], freq: f64, rate: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / rate;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s = x as f64 + coeff * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    2.0 * power.max(0.0).sqrt() / samples.len() as f64
}

struct Streams {
    duration: f64,
    video_frames: usize,
    width: u32,
    height: u32,
    rotation: Option<f64>,
    video_codec: String,
    audio: Vec<String>,
}

fn streams(tools: &FfTools, path: &Path) -> Streams {
    let i = info(tools, path);
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-count_frames"])
        .args(["-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    let video_frames = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    Streams {
        duration: i.duration,
        video_frames,
        width: i.video.width,
        height: i.video.height,
        rotation: (i.video.rotation != 0).then_some(i.video.rotation as f64),
        video_codec: i.video.codec,
        audio: i.audio.iter().map(|a| a.codec.clone()).collect(),
    }
}

#[test]
fn probes_tracks_and_titles() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    assert!((i.duration - 20.0).abs() < 0.1);
    assert_eq!(i.video.fps().round(), 60.0);
    let labels: Vec<String> = i
        .audio
        .iter()
        .enumerate()
        .map(|(k, a)| a.label(k))
        .collect();
    assert_eq!(labels, ["Игра", "Микрофон"]);

    let phone = info(tools, &rotated_phone_video());
    assert_eq!(phone.video.display_size(), (180, 320));
    assert!(info(tools, &silent_video()).audio.is_empty());
}

#[test]
fn reads_keyframes_in_windows() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let cancel = CancelToken::new();
    let w = frames::read_window(tools, &i, 9.0, 11.0, &cancel).unwrap();
    let mut index = frames::FrameIndex::default();
    index.insert(&w.packets, w.range);
    assert_eq!(index.keyframe_at_or_before(9.5), Some(8.0));
    assert_eq!(index.nearest_keyframe(9.5), Some(10.0));
    let next = index.step(9.5, 1).unwrap();
    assert!((next - (9.5 + 1.0 / 60.0)).abs() < 0.01, "{next}");
    assert!((frames::keyframe_before(tools, &i, 15.3, &cancel).unwrap() - 14.0).abs() < 1e-6);

    let mut full = frames::FrameIndex::default();
    let mut sizes = framecut_core::sizes::Builder::new(&i);
    frames::read_all(tools, &i, &cancel, &mut sizes, |p, r| full.insert(p, r)).unwrap();
    assert_eq!(full.frame_count(), 1200);
    assert!(full.is_complete(i.duration));
    assert_eq!(full.keyframes_between(0.0, 20.0).len(), 10);
}

#[test]
fn fast_export_mixes_both_tracks_and_starts_at_keyframe() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("быстрый микс");
    let s = settings(
        ExportMode::Fast,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    let done = export(tools, &i, 5.0, 9.0, s, &dir);

    assert_eq!(
        done.start, 4.0,
        "the copy begins at the keyframe before 5 s"
    );
    assert_eq!(done.path, dir.join("игра 2 дорожки_cut.mp4"));
    let st = streams(tools, &done.path);
    assert_eq!(st.audio, ["aac"], "one mixed track");
    assert_eq!(st.video_codec, "h264");
    assert!(
        (st.video_frames as i64 - 300).abs() <= 1,
        "{} frames",
        st.video_frames
    );
    assert!((st.duration - 5.0).abs() < 0.1, "{}", st.duration);

    assert_eq!(
        frame_at(tools, &done.path, 0.0, Seek::Exact),
        240,
        "first frame is the one at 4.0 s"
    );

    let audio = audio_samples(tools, &done.path, 0);
    let (game, mic, other) = (
        tone(&audio, 440.0, 48e3),
        tone(&audio, 1000.0, 48e3),
        tone(&audio, 700.0, 48e3),
    );
    assert!(game > 0.2 && mic > 0.2, "both tracks audible: {game} {mic}");
    assert!(other < 0.01);
    let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak <= 1.0, "no clipping: {peak}");
    assert!(
        !std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "part"))
    );
}

/// ffmpeg seeks 3/23 s before the requested point in such files; a naive
/// `-ss <keyframe>` would start the copy one whole GOP early.
#[test]
fn fast_export_from_mkv_with_b_frames_starts_at_the_right_keyframe() {
    let tools = require_ffmpeg!();
    for (fixture, name) in [
        (mkv_with_b_frames(), "mkv b-кадры"),
        (hevc_mkv_with_b_frames(), "hevc b-кадры"),
    ] {
        let i = info(tools, &fixture);
        assert!(
            i.video.reorder_delay > 0,
            "{name}: the fixture has B-frames"
        );
        b_frame_exports(tools, &i, &out_dir(name));
    }
}

fn b_frame_exports(tools: &FfTools, i: &MediaInfo, dir: &Path) {
    let cancel = CancelToken::new();
    let margin = export::copy_margin(tools, i, 10.0, Some(8.0), &cancel);
    assert!(
        margin <= 8.0 / 60.0 + 0.002,
        "the dry runs find a small margin: {margin}"
    );
    for (start, keyframe) in [(10.0, 10.0), (11.5, 10.0), (12.05, 12.0)] {
        let s = settings(ExportMode::Fast, AudioMode::Mix, &[(true, 1.0)]);
        let done = export(tools, i, start, 16.0, s, dir);
        assert_eq!(done.start, keyframe);
        let st = streams(tools, &done.path);
        // A stream copy ends by decoding time, so the reordering delay can add a
        // few frames at the end.
        let expected = ((16.0 - keyframe) * 60.0) as i64;
        let extra = st.video_frames as i64 - expected;
        assert!(
            (-2..=6).contains(&extra),
            "start {start}: {} frames, expected {expected}",
            st.video_frames
        );
        assert_eq!(
            frame_at(tools, &done.path, 0.0, Seek::Exact),
            (keyframe * 60.0) as u32,
            "start {start}: first frame"
        );
        let audio = audio_samples(tools, &done.path, 0);
        // The single unchanged track is copied, so it may begin by the margin
        // earlier than the picture.
        let lead = audio.len() as f64 / 48e3 - (16.0 - keyframe);
        assert!(
            (-0.1..margin + 0.1).contains(&lead),
            "start {start}: audio {lead} s longer than the picture, margin {margin}"
        );
    }
}

/// The picture shown while dragging a handle snapped to a keyframe must be
/// that keyframe, not the previous one.
#[test]
fn keyframe_preview_shows_the_requested_keyframe() {
    let tools = require_ffmpeg!();
    let path = mkv_with_b_frames();
    assert_eq!(frame_at(tools, &path, 12.0 - 0.0005, Seek::Keyframe), 720);
    assert_eq!(frame_at(tools, &path, 0.0, Seek::Keyframe), 0);
    // Between keyframes: the next one.
    assert_eq!(frame_at(tools, &path, 13.0, Seek::Keyframe), 840);
}

/// After an export the file's length is checked: a file that is not as
/// long as asked for is said to be so (and kept).
#[test]
fn a_file_of_the_wrong_length_is_noticed() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = tempfile::tempdir().unwrap();
    let done = export(
        tools,
        &i,
        2.0,
        4.0,
        settings(
            ExportMode::Precise,
            AudioMode::Separate,
            &[(true, 1.0), (true, 1.0)],
        ),
        dir.path(),
    );
    let frame = i.video.frame_duration();
    assert_eq!(export::check_duration(tools, &done.path, 2.0, frame), None);
    assert_eq!(
        export::check_duration(tools, &done.path, 2.25, frame),
        None,
        "inside 0.3 s"
    );
    let warning = export::check_duration(tools, &done.path, 3.0, frame).expect("a second short");
    assert!(warning.contains("3") && warning.contains("2"), "{warning}");
    assert!(done.path.exists());
}

/// Exact preview frames, in both an MP4 without and an MKV with B-frames,
/// including just after a keyframe where ffmpeg's seek backs off.
#[test]
fn exact_preview_frames() {
    let tools = require_ffmpeg!();
    for path in [game_recording(), mkv_with_b_frames()] {
        for n in [0u32, 1, 119, 120, 121, 125, 601, 1199] {
            let t = n as f64 / 60.0 - 0.0005;
            assert_eq!(
                frame_at(tools, &path, t.max(0.0), Seek::Exact),
                n,
                "{}",
                path.display()
            );
        }
    }
}

/// Stepping forward through one ffmpeg: every frame in turn, B-frames and
/// keyframe boundaries included, as single exact decodes give them.
#[test]
fn a_frame_pipe_steps_through_every_frame() {
    let tools = require_ffmpeg!();
    for path in [game_recording(), mkv_with_b_frames()] {
        let i = info(tools, &path);
        for start in [0u32, 117, 601] {
            let t = (start as f64 / 60.0 - 0.0005).max(0.0);
            let mut pipe =
                decode::FramePipe::spawn(tools, &i, t, (160, 90), &CancelToken::new()).unwrap();
            for n in start..start + 6 {
                let p = pipe.next_picture().expect("a picture");
                assert_eq!(frame_number(&p), n, "{} from {start}", path.display());
            }
            assert!(pipe.skip(4));
            assert_eq!(frame_number(&pipe.next_picture().unwrap()), start + 10);
        }
        // At the end: the last frames, then nothing.
        let mut pipe = decode::FramePipe::spawn(
            tools,
            &i,
            1198.0 / 60.0 - 0.0005,
            (160, 90),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(frame_number(&pipe.next_picture().unwrap()), 1198);
        assert_eq!(frame_number(&pipe.next_picture().unwrap()), 1199);
        assert!(pipe.next_picture().is_none());
    }
}

#[test]
fn muted_and_louder_tracks() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("без микрофона");
    let s = settings(
        ExportMode::Fast,
        AudioMode::Mix,
        &[(true, 1.0), (false, 1.0)],
    );
    let done = export(tools, &i, 2.0, 6.0, s, &dir);
    let audio = audio_samples(tools, &done.path, 0);
    assert!(tone(&audio, 440.0, 48e3) > 0.2);
    assert!(
        tone(&audio, 1000.0, 48e3) < 0.01,
        "muted mic must be silent"
    );

    // Two tracks at 200 % would reach 2.0 without the limiter.
    let s = settings(
        ExportMode::Fast,
        AudioMode::Mix,
        &[(true, 2.0), (true, 2.0)],
    );
    let done = export(tools, &i, 2.0, 6.0, s, &dir);
    assert_eq!(
        done.path.file_name().unwrap(),
        "игра 2 дорожки_cut_2.mp4",
        "never overwrites"
    );
    let audio = audio_samples(tools, &done.path, 0);
    let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak <= 1.0, "limited peak {peak}");
}

#[test]
fn separate_tracks_stay_separate() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("раздельно");
    let s = settings(
        ExportMode::Fast,
        AudioMode::Separate,
        &[(true, 1.0), (true, 0.5)],
    );
    let done = export(tools, &i, 0.0, 4.0, s, &dir);
    let out = info(tools, &done.path);
    assert_eq!(out.audio.len(), 2);
    let a = audio_samples(tools, &done.path, 0);
    let b = audio_samples(tools, &done.path, 1);
    assert!(tone(&a, 440.0, 48e3) > 0.2 && tone(&a, 1000.0, 48e3) < 0.01);
    let mic = tone(&b, 1000.0, 48e3);
    assert!((mic - 0.25).abs() < 0.05, "half volume: {mic}");
    assert!(tone(&b, 440.0, 48e3) < 0.01);
    assert_eq!(out.audio[1].label(1), "Микрофон");
}

#[test]
fn precise_export_is_frame_accurate() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("точный");
    let s = settings(
        ExportMode::Precise,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    let done = export(tools, &i, 5.5, 7.0, s, &dir);
    assert_eq!(done.start, 5.5);
    let st = streams(tools, &done.path);
    assert_eq!(st.video_frames, 90, "1.5 s at 60 fps");
    assert_eq!(
        frame_at(tools, &done.path, 0.0, Seek::Exact),
        330,
        "starts at 5.5 s"
    );
    let audio = audio_samples(tools, &done.path, 0);
    assert!((audio.len() as f64 / 48e3 - 1.5).abs() < 0.05);
}

#[test]
fn hardware_encoders_that_pass_the_check_export() {
    let tools = require_ffmpeg!();
    let cancel = CancelToken::new();
    let found = encoders::detect(tools, &cancel);
    eprintln!("hardware encoders: {found:?}");
    let i = info(tools, &game_recording());
    for (codec, encoder) in found.working {
        let dir = out_dir(&format!("{encoder:?} {codec:?}"));
        let mut s = settings(
            ExportMode::Precise,
            AudioMode::Mix,
            &[(true, 1.0), (true, 1.0)],
        );
        s.codec = codec;
        s.encoder = encoder;
        let done = export(tools, &i, 1.0, 3.0, s, &dir);
        assert!(!done.fell_back, "{encoder:?} {codec:?} fell back to CPU");
        let st = streams(tools, &done.path);
        let expected = match codec {
            VideoCodec::H264 => "h264",
            VideoCodec::H265 => "hevc",
            VideoCodec::Av1 => "av1",
        };
        assert_eq!(st.video_codec, expected);
        assert_eq!(st.video_frames, 120);
    }
}

/// AV1 on the processor (SVT-AV1, else libaom), precise and fit to size:
/// an AV1 file, under the limit, in one pass.
#[test]
fn av1_exports_on_the_processor() {
    let tools = require_ffmpeg!();
    let found = encoders::detect(tools, &CancelToken::new());
    let Some(name) = found.cpu_av1() else {
        eprintln!("this ffmpeg has no AV1 encoder for the processor");
        return;
    };
    let aom = name == encoders::CPU_AV1_FALLBACK;
    let i = info(tools, &game_recording());
    let dir = out_dir("AV1 на процессоре");
    let mut s = settings(
        ExportMode::Precise,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    s.codec = VideoCodec::Av1;
    s.encoder = Encoder::Cpu;
    s.tuning.aom = aom;
    s.tuning.quality = framecut_core::config::GpuQuality::Faster;
    let done = export(tools, &i, 1.0, 3.0, s, &dir);
    let st = streams(tools, &done.path);
    assert_eq!(st.video_codec, "av1");
    assert_eq!(st.video_frames, 120);

    let mut job = fit_job(&i, 2.0, &dir);
    job.end = 5.0;
    job.settings.codec = VideoCodec::Av1;
    job.settings.encoder = Encoder::Cpu;
    job.settings.tuning.aom = aom;
    let mut passes = Vec::new();
    let done = export::run(tools, &job, &CancelToken::new(), |stage| {
        if let Stage::Encoding { pass, .. } = stage {
            passes.push(pass);
        }
    })
    .unwrap_or_else(|f| panic!("{name}: {}", f.message));
    let bytes = std::fs::metadata(&done.path).unwrap().len();
    assert!(bytes <= (2.0 * sizefit::MB) as u64, "{bytes} bytes");
    assert_eq!(streams(tools, &done.path).video_codec, "av1");
    assert!(!passes.contains(&Pass::First), "one pass: {passes:?}");
}

#[test]
fn rotation_is_kept_or_applied() {
    let tools = require_ffmpeg!();
    let i = info(tools, &rotated_phone_video());
    let dir = out_dir("поворот");
    let fast = export(
        tools,
        &i,
        0.0,
        2.0,
        settings(ExportMode::Fast, AudioMode::Mix, &[]),
        &dir,
    );
    let st = streams(tools, &fast.path);
    assert_eq!((st.width, st.height), (320, 180));
    assert!(st.rotation.is_some(), "copy keeps the display matrix");

    let precise = export(
        tools,
        &i,
        0.0,
        2.0,
        settings(ExportMode::Precise, AudioMode::Mix, &[]),
        &dir,
    );
    let st = streams(tools, &precise.path);
    assert_eq!(
        (st.width, st.height),
        (180, 320),
        "re-encoding rotates the pixels"
    );
    assert!(st.audio.is_empty());
}

#[test]
fn pcm_audio_goes_to_mkv() {
    let tools = require_ffmpeg!();
    let i = info(tools, &pcm_mkv());
    let dir = out_dir("pcm");
    let s = settings(
        ExportMode::Fast,
        AudioMode::Separate,
        &[(true, 1.0), (true, 1.0)],
    );
    let done = export(tools, &i, 2.0, 4.0, s, &dir);
    assert_eq!(done.path.extension().unwrap(), "mkv");
    assert_eq!(streams(tools, &done.path).audio, ["pcm_s16le", "pcm_s16le"]);
}

#[test]
fn silent_video_exports() {
    let tools = require_ffmpeg!();
    let i = info(tools, &silent_video());
    let dir = out_dir("тишина");
    let done = export(
        tools,
        &i,
        1.0,
        3.0,
        settings(ExportMode::Fast, AudioMode::Mix, &[]),
        &dir,
    );
    assert!(streams(tools, &done.path).audio.is_empty());
}

#[test]
fn cancelling_removes_the_partial_file() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("отмена");
    let mut s = settings(
        ExportMode::Precise,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    // A high bitrate keeps the encoder busy long enough to be stopped.
    s.precise.video_mbps = Some(40.0);
    let job = Job {
        info: i,
        start: 0.0,
        end: 20.0,
        settings: s,
        dir: dir.clone(),
        log_dir: dir.join("logs"),
        work_dir: dir.join("work"),
        suffix: export::CUT_SUFFIX.into(),
        name: None,
        copy_to: Vec::new(),
        replace: Vec::new(),
    };
    let cancel = CancelToken::new();
    let canceller = cancel.clone();
    let result = export::run(tools, &job, &cancel, move |stage| {
        if matches!(stage, Stage::Encoding { fraction, .. } if fraction > 0.05) {
            canceller.cancel();
        }
    });
    let failure = result.expect_err("cancelled");
    assert!(failure.cancelled);
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

/// The file to be replaced is there, as it was, until the new one is whole.
#[test]
fn the_old_file_is_replaced_only_by_a_finished_one() {
    let tools = require_ffmpeg!();
    let i = info(tools, &silent_video());
    let dir = out_dir("замена");
    let old = dir.join("клип.mp4");
    std::fs::write(&old, b"old").unwrap();
    let job = Job {
        start: 0.0,
        end: 2.0,
        settings: settings(ExportMode::Precise, AudioMode::Mix, &[]),
        info: i,
        dir: dir.clone(),
        log_dir: dir.join("logs"),
        work_dir: dir.join("work"),
        suffix: export::CUT_SUFFIX.into(),
        name: Some("клип".into()),
        copy_to: Vec::new(),
        replace: vec![old.clone()],
    };
    let files = || leftovers(&dir).0;
    // Stopped while encoding, and when all but the name is done.
    for at_the_end in [false, true] {
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let result = export::run(tools, &job, &cancel, move |stage| {
            if matches!(stage, Stage::Finishing) || !at_the_end {
                stop.cancel();
            }
        });
        assert!(result.expect_err("cancelled").cancelled);
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        assert_eq!(files(), std::slice::from_ref(&old));
    }
    // ffmpeg fails: it is not a video any more.
    let broken = dir.join("logs").join("broken.mp4");
    std::fs::write(&broken, b"no video").unwrap();
    let mut bad = job.clone();
    bad.info.path = broken;
    assert!(
        !export::run(tools, &bad, &CancelToken::new(), |_| {})
            .unwrap_err()
            .cancelled
    );
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
    assert_eq!(files(), std::slice::from_ref(&old));

    let done = export::run(tools, &job, &CancelToken::new(), |_| {}).unwrap();
    assert_eq!((done.path, done.warning), (old.clone(), None));
    assert!(std::fs::metadata(&old).unwrap().len() > 1000);
    assert_eq!(files(), std::slice::from_ref(&old));
    // The source itself is never replaced.
    let before = std::fs::read(&old).unwrap();
    let mut own = job.clone();
    own.info = info(tools, &old);
    own.end = 1.0;
    let done = export::run(tools, &own, &CancelToken::new(), |_| {}).unwrap();
    assert_eq!(done.path, dir.join("клип_2.mp4"));
    assert_eq!(std::fs::read(&old).unwrap(), before);
}

#[test]
fn one_encode_goes_to_several_folders() {
    let tools = require_ffmpeg!();
    let i = info(tools, &silent_video());
    let root = out_dir("несколько папок");
    let (a, b, gone) = (
        root.join("A"),
        root.join("Б с пробелом"),
        root.join("нет такой"),
    );
    for d in [&a, &b] {
        std::fs::create_dir_all(d).unwrap();
    }
    // "Б" already has a file of that name: it is not overwritten.
    let name = format!("{}_cut.mp4", i.path.file_stem().unwrap().to_string_lossy());
    std::fs::write(b.join(&name), b"old").unwrap();
    let job = Job {
        info: i,
        start: 0.0,
        end: 2.0,
        settings: settings(ExportMode::Fast, AudioMode::Mix, &[]),
        dir: a.clone(),
        log_dir: root.join("logs"),
        work_dir: std::env::temp_dir(),
        suffix: export::CUT_SUFFIX.into(),
        name: None,
        copy_to: vec![gone.clone(), b.clone()],
        replace: Vec::new(),
    };
    let mut stages = Vec::new();
    let done = export::run(tools, &job, &CancelToken::new(), |s| stages.push(s))
        .unwrap_or_else(|f| panic!("{}", f.message));
    assert_eq!(done.path, a.join(&name));
    assert_eq!(done.copies.len(), 2);
    assert_eq!(done.copies[0].dir, gone);
    assert!(done.copies[0].result.is_err());
    assert_eq!(done.copies[1].dir, b);
    let copy = done.copies[1].result.clone().unwrap();
    assert_eq!(
        copy.file_name().unwrap().to_string_lossy(),
        name.replace("_cut.mp4", "_cut_2.mp4")
    );
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(&done.path).unwrap()
    );
    assert_eq!(std::fs::read(b.join(&name)).unwrap(), b"old");
    // One ffmpeg run, then the copy; the bar never goes back.
    assert!(
        stages
            .iter()
            .any(|s| matches!(s, Stage::Copying { total: 1, .. })),
        "{stages:?}"
    );
    let fractions: Vec<f64> = stages
        .iter()
        .filter_map(|s| match s {
            Stage::Encoding { fraction, .. } | Stage::Copying { fraction, .. } => Some(*fraction),
            _ => None,
        })
        .collect();
    assert!(
        fractions.windows(2).all(|w| w[1] >= w[0] - 1e-9),
        "{fractions:?}"
    );
    assert!(fractions.iter().all(|f| *f <= 1.0));
    let log = std::fs::read_to_string(&done.log).unwrap();

    assert_eq!(
        log.lines().filter(|l| l.contains("-progress")).count(),
        1,
        "ffmpeg ran once"
    );
    for d in [&a, &b] {
        let parts = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "part"))
            .count();
        assert_eq!(parts, 0, "no temporary files left in {}", d.display());
    }
}

#[test]
fn missing_output_folder_is_reported() {
    let tools = require_ffmpeg!();
    let i = info(tools, &silent_video());
    let job = Job {
        info: i,
        start: 0.0,
        end: 1.0,
        settings: settings(ExportMode::Fast, AudioMode::Mix, &[]),
        dir: PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("нет такой папки"),
        log_dir: std::env::temp_dir(),
        work_dir: std::env::temp_dir(),
        suffix: export::CUT_SUFFIX.into(),
        name: None,
        copy_to: Vec::new(),
        replace: Vec::new(),
    };
    let failure = export::run(tools, &job, &CancelToken::new(), |_| {}).unwrap_err();
    assert!(failure.message.contains("Папка"));
}

/// Every character Windows allows that a shell would trip on, and a path
/// longer than the old 260-character limit: ffmpeg gets its arguments
/// without a shell, so they arrive as they are.
#[test]
fn awkward_and_long_paths_export() {
    let tools = require_ffmpeg!();
    let root = out_dir("пути");
    let awkward = root.join("Тест & #'()[] %PATH% ! ^ ; , = папка");
    let mut long = root.join("длинный путь");
    while long.as_os_str().len() < 300 {
        long = long.join("очень длинная папка с пробелами");
    }
    for dir in [&awkward, &long] {
        std::fs::create_dir_all(dir).unwrap();
        let source = dir.join("клип & #'()[] .mp4");
        std::fs::copy(silent_video(), &source).unwrap();
        let i = info(tools, &source);
        assert_eq!(i.path, source);
        for mode in [ExportMode::Fast, ExportMode::Precise] {
            let done = export(
                tools,
                &i,
                1.0,
                3.0,
                settings(mode, AudioMode::Mix, &[]),
                dir,
            );
            assert_eq!(done.path.parent(), Some(dir.as_path()));
            assert!(
                done.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("клип & #'()[] _cut")
            );
            // The fast mode starts at the keyframe before: a little longer.
            let length = streams(tools, &done.path).duration;
            assert!(length > 1.9 && length < 3.2, "{mode:?}: {length}");
        }
        // Two passes keep their statistics in the work folder: awkward too.
        let mut job = fit_job(&i, 1.0, dir);
        job.work_dir = dir.join("work [1] & co");
        let done = export::run(tools, &job, &CancelToken::new(), |_| {})
            .unwrap_or_else(|f| panic!("{}: {}", dir.display(), f.message));
        assert!(done.path.exists());
        assert!(
            std::fs::read_dir(&job.work_dir).map_or(true, |mut d| d.next().is_none()),
            "statistics left"
        );
        let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("framecut-2pass-{}-", std::process::id()))
            })
            .collect();
        assert!(
            left.is_empty(),
            "statistics left in the temporary folder: {left:?}"
        );
    }
}

/// A GIF: palette, then frames; no sound, loops, the bar goes 20 % + 80 %.
#[test]
fn gif_export_loops_without_sound() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("gif");
    let mut s = settings(
        ExportMode::Fast,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    s.format = OutputFormat::Gif;
    s.gif = export::GifOptions {
        fps: 15,
        width: 320,
    };
    let job = Job {
        settings: s,
        start: 2.0,
        end: 4.0,
        ..fit_job(&i, 10.0, &dir)
    };
    let mut stages = Vec::new();
    let done = export::run(tools, &job, &CancelToken::new(), |st| stages.push(st))
        .unwrap_or_else(|f| panic!("{}", f.message));
    assert_eq!(done.path.extension().unwrap(), "gif");
    let st = streams(tools, &done.path);
    assert_eq!(st.video_codec, "gif");
    assert!(st.audio.is_empty());
    assert_eq!((st.width, st.height), (320, 180));
    assert!(
        (st.video_frames as i64 - 30).abs() <= 1,
        "{} frames",
        st.video_frames
    );
    let bytes = std::fs::read(&done.path).unwrap();
    assert!(
        bytes.windows(11).any(|w| w == b"NETSCAPE2.0"),
        "loops for ever"
    );
    let fractions: Vec<(Pass, f64)> = stages
        .iter()
        .filter_map(|s| {
            if let Stage::Encoding { fraction, pass, .. } = s {
                Some((*pass, *fraction))
            } else {
                None
            }
        })
        .collect();
    // A short GIF may finish before ffmpeg reports the frames' progress at all.
    assert!(
        fractions
            .iter()
            .any(|(p, f)| *p == Pass::First && *f <= 0.2 + 1e-9),
        "{fractions:?}"
    );
    assert!(
        fractions
            .iter()
            .filter(|(p, _)| *p == Pass::Second)
            .all(|(_, f)| *f >= 0.2 - 1e-9),
        "{fractions:?}"
    );
    assert!(stages.contains(&Stage::Finishing));
    assert!(
        fractions.windows(2).all(|w| w[1].1 >= w[0].1 - 1e-9),
        "never goes back: {fractions:?}"
    );
    let (files, work) = leftovers(&dir);
    assert_eq!(files, std::slice::from_ref(&done.path));
    assert!(work.is_empty(), "palette left: {work:?}");
}

/// «Под размер» for a GIF: smaller width and rate until it fits.
#[test]
fn gif_fits_a_size_by_stepping_down() {
    let tools = require_ffmpeg!();
    let i = info(tools, &noisy_recording());
    let dir = out_dir("gif под размер");
    let mut job = fit_job(&i, 1.0, &dir);
    job.end = 4.0;
    job.settings.format = OutputFormat::Gif;
    job.settings.gif = export::GifOptions { fps: 30, width: 0 };
    let done = export::run(tools, &job, &CancelToken::new(), |_| {});
    let path = match done {
        Ok(done) => done.path,
        // Noise is the worst a GIF gets: five tries may still be over; the
        // user decides then. Either way nothing else is left.
        Err(f) => {
            let o = f.oversized.unwrap_or_else(|| panic!("{}", f.message));
            assert!(export::discard_oversized(&o));
            eprintln!("still over after the tries: {}", f.message);
            return;
        }
    };
    let bytes = std::fs::metadata(&path).unwrap().len();
    assert!(
        bytes <= (1.0 * framecut_core::sizefit::MB) as u64,
        "{bytes}"
    );
    let st = streams(tools, &path);
    assert!(st.width < 1280, "stepped down from 1280: {}", st.width);
    let (files, work) = leftovers(&dir);
    assert_eq!(files, std::slice::from_ref(&path));
    assert!(work.is_empty());
}

/// WebM: VP9 and Opus; «Под размер» in two VP9 passes under the limit.
#[test]
fn webm_export_and_fit() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let dir = out_dir("webm");
    let mut s = settings(
        ExportMode::Fast,
        AudioMode::Separate,
        &[(true, 1.0), (true, 1.0)],
    );
    s.format = OutputFormat::WebM;
    let done = export(tools, &i, 1.5, 4.0, s, &dir);
    assert_eq!(done.path.extension().unwrap(), "webm");
    assert_eq!(
        done.start, 1.5,
        "no keyframe snapping: encoded from the frame asked for"
    );
    let st = streams(tools, &done.path);
    assert_eq!(st.video_codec, "vp9");
    assert_eq!(st.audio, ["opus", "opus"]);
    assert!((st.duration - 2.5).abs() < 0.15, "{}", st.duration);

    let noisy = info(tools, &noisy_recording());
    let _one_at_a_time = TWO_PASS.lock().unwrap_or_else(|e| e.into_inner());
    let mut job = fit_job(&noisy, 2.0, &dir);
    job.end = 6.0;
    job.settings.format = OutputFormat::WebM;
    let done = export::run(tools, &job, &CancelToken::new(), |_| {})
        .unwrap_or_else(|f| panic!("{}", f.message));
    assert_eq!(done.path.extension().unwrap(), "webm");
    let bytes = std::fs::metadata(&done.path).unwrap().len();
    assert!(
        bytes <= (2.0 * framecut_core::sizefit::MB) as u64,
        "{bytes}"
    );
    let st = streams(tools, &done.path);
    assert_eq!(
        (st.video_codec.as_str(), st.audio.as_slice()),
        ("vp9", ["opus".to_string()].as_slice())
    );
    assert!(leftovers(&dir).1.is_empty(), "statistics left");
}

/// The precise mode encodes at the bitrate its field shows, typed or not:
/// the same file comes out, about as big as was said.
#[test]
fn a_precise_webm_is_as_big_as_its_bitrate_says() {
    let tools = require_ffmpeg!();
    let noisy = info(tools, &noisy_recording());
    let dir = out_dir("webm битрейт");
    let make = |typed: Option<f64>, seconds: f64| {
        let mut s = settings(ExportMode::Precise, AudioMode::Mix, &[(true, 1.0)]);
        s.format = OutputFormat::WebM;
        s.precise.short_side = Some(360);
        s.precise.video_mbps = typed;
        let said = export::estimate_webm(&noisy, &s, 0.0, seconds).unwrap();
        let shown = export::precise_out(&noisy, &s).video_kbps;
        let done = export(tools, &noisy, 0.0, seconds, s, &dir);
        let made = std::fs::metadata(&done.path).unwrap().len();
        println!("{typed:?}: {shown} kbit/s, said {said}, made {made}");
        (shown, said, made)
    };
    let (shown, said, made) = make(None, 0.5);
    let typed = make(Some(f64::from(shown) / 1000.0), 0.5);
    assert_eq!((typed.0, typed.1), (shown, said));
    let same = typed.2 as f64 / made as f64;
    assert!((0.95..1.05).contains(&same), "{made} and {}", typed.2);
    let low = make(Some(0.5), 3.0);
    let share = low.2 as f64 / low.1 as f64;
    assert!(
        (0.6..1.5).contains(&share),
        "said {}, made {}",
        low.1,
        low.2
    );
}

/// The file went away between opening and exporting.
#[test]
fn a_deleted_source_is_reported_and_nothing_is_left() {
    let tools = require_ffmpeg!();
    let dir = out_dir("исходник удалён");
    let source = dir.join("исчезнет.mp4");
    std::fs::copy(silent_video(), &source).unwrap();
    let i = info(tools, &source);
    std::fs::remove_file(&source).unwrap();
    for mode in [ExportMode::Fast, ExportMode::Precise, ExportMode::FitSize] {
        let job = Job {
            settings: settings(mode, AudioMode::Mix, &[]),
            ..fit_job(&i, 5.0, &dir)
        };
        let failure = export::run(tools, &job, &CancelToken::new(), |_| {}).unwrap_err();
        assert!(!failure.cancelled);
        assert!(
            failure.message.contains("больше недоступен"),
            "{mode:?}: {}",
            failure.message
        );
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "{mode:?}: nothing made"
        );
    }
}

/// A selection that is empty or runs past the end never reaches ffmpeg.
#[test]
fn an_impossible_selection_is_refused() {
    let tools = require_ffmpeg!();
    let i = info(tools, &silent_video());
    let dir = out_dir("пустое выделение");
    for (start, end) in [(2.0, 2.0), (3.0, 1.0), (0.0, 60.0), (5.0, 6.0)] {
        let job = Job {
            start,
            end,
            settings: settings(ExportMode::Fast, AudioMode::Mix, &[]),
            ..fit_job(&i, 5.0, &dir)
        };
        let failure = export::run(tools, &job, &CancelToken::new(), |_| {}).unwrap_err();
        assert!(
            !failure.cancelled && failure.log.is_none(),
            "{start}..{end}: {}",
            failure.message
        );
        assert!(
            failure.message.contains("Выделение"),
            "{start}..{end}: {}",
            failure.message
        );
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

/// OBS stopped by a crash: an MKV with no length written in it (a pipe
/// cannot be gone back into). Its length comes from its packets.
#[test]
fn an_unfinished_mkv_is_measured_by_its_packets() {
    let tools = require_ffmpeg!();
    let path = fixture("недописанная запись.mkv", |t, out| {
        let file = std::fs::File::create(out).unwrap();
        let status = Command::new(&t.ffmpeg)
            .args([
                "-hide_banner",
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=6",
            ])
            .args([
                "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-f", "matroska",
                "pipe:1",
            ])
            .stdout(file)
            .status()
            .unwrap();
        assert!(status.success());
    });
    let i = info(tools, &path);
    assert!(
        i.duration_from_packets,
        "the file stated a length after all: {}",
        i.duration
    );
    assert!((i.duration - 6.0).abs() < 0.1, "{}", i.duration);
    let dir = out_dir("недописанная запись");
    let done = export(
        tools,
        &i,
        1.0,
        4.0,
        settings(ExportMode::Precise, AudioMode::Mix, &[]),
        &dir,
    );
    assert!((streams(tools, &done.path).duration - 3.0).abs() < 0.2);
}

/// An MP4 cut off before its index: a clear message, not ffprobe's.
#[test]
fn an_mp4_without_its_index_is_explained() {
    let tools = require_ffmpeg!();
    let dir = out_dir("mp4 без moov");
    let whole = std::fs::read(silent_video()).unwrap();
    let cut = dir.join("оборвалась.mp4");
    // The fixture is written without faststart: the index is at the end.
    std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
    let e = probe::probe(tools, &cut, &CancelToken::new())
        .unwrap_err()
        .to_string();
    assert!(e.contains("moov") && e.contains("MKV"), "{e}");
}

#[test]
fn preview_decoding() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let cancel = CancelToken::new();
    let size = decode::fit_size(&i, 320, 320);
    assert_eq!(size, (320, 180));
    for seek in [Seek::Exact, Seek::Keyframe] {
        let p = decode::frame(tools, &i, 7.3, seek, size, false, &cancel)
            .unwrap()
            .unwrap();
        assert_eq!(p.rgba.len(), 320 * 180 * 4);
    }
    // Past the end still gives the last picture.
    assert!(
        decode::frame(tools, &i, 20.0, Seek::Exact, size, false, &cancel)
            .unwrap()
            .is_some()
    );

    let mut video = VideoPipe::spawn(tools, &i, 10.0, size, 60.0, false, &cancel).unwrap();
    let times: Vec<f64> = (0..30).map(|_| video.next_frame().unwrap().0).collect();
    assert!((times[0] - 10.0).abs() < 1e-9 && (times[29] - (10.0 + 29.0 / 60.0)).abs() < 1e-9);

    let mut audio = AudioPipe::spawn(tools, &i, 10.0, 48000, &cancel)
        .unwrap()
        .unwrap();
    let mut samples = Vec::new();
    while samples.len() < 48000 * 4 && audio.read_into(&mut samples, 4096) {}
    assert_eq!(samples.len() % 4, 0, "two stereo tracks");
    let channel = |c: usize| {
        samples
            .iter()
            .skip(c)
            .step_by(4)
            .copied()
            .collect::<Vec<f32>>()
    };
    let (game_left, mic_right) = (channel(0), channel(3));
    assert!(tone(&game_left, 440.0, 48e3) > 0.2 && tone(&game_left, 1000.0, 48e3) < 0.01);
    assert!(tone(&mic_right, 1000.0, 48e3) > 0.2 && tone(&mic_right, 440.0, 48e3) < 0.01);
}

/// Playback decoded on the video card (D3D11 on Windows) gives the same
/// frames, where they should be; without a card that can, ffmpeg decodes on
/// the processor and still gives them.
#[test]
fn playback_on_the_video_card_gives_the_same_frames() {
    let tools = require_ffmpeg!();
    let cancel = CancelToken::new();
    for path in [game_recording(), hevc_mkv_with_b_frames()] {
        let i = info(tools, &path);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let size = decode::fit_size(&i, 320, 320);
        let mut video = VideoPipe::spawn(tools, &i, 5.3, size, 60.0, true, &cancel).unwrap();
        let numbers: Vec<u32> = (0..10)
            .map(|_| frame_number(&video.next_frame().expect("a picture").1))
            .collect();
        assert_eq!(numbers, (318..328).collect::<Vec<u32>>(), "{name}");
    }
}

/// Playback opens MP4 and MKV without ffmpeg's probing; the pictures must still
/// start at the right frame and the sound at the right track.
#[test]
fn playback_pipes_start_at_the_right_frame_in_every_container() {
    let tools = require_ffmpeg!();
    let cancel = CancelToken::new();
    for path in [
        game_recording(),
        mkv_with_b_frames(),
        hevc_mkv_with_b_frames(),
        pcm_mkv(),
    ] {
        let i = info(tools, &path);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let size = decode::fit_size(&i, 320, 320);
        for (start, first) in [(5.3, 318), (12.0, 720), (0.0, 0)] {
            let mut video = VideoPipe::spawn(tools, &i, start, size, 60.0, false, &cancel).unwrap();
            let numbers: Vec<u32> = (0..10)
                .map(|_| frame_number(&video.next_frame().unwrap().1))
                .collect();
            let expected: Vec<u32> = (first..first + 10).collect();
            assert_eq!(numbers, expected, "{name} from {start}");
        }
        let mut audio = AudioPipe::spawn(tools, &i, 5.3, 48000, &cancel)
            .unwrap()
            .unwrap();
        let mut samples = Vec::new();
        while samples.len() < 48000 * 2 * i.audio.len() && audio.read_into(&mut samples, 4096) {}
        assert_eq!(samples.len() % (2 * i.audio.len()), 0, "{name}");
        let left: Vec<f32> = samples.iter().step_by(2 * i.audio.len()).copied().collect();
        assert!(
            tone(&left, 440.0, 48e3) > 0.05,
            "{name}: {}",
            tone(&left, 440.0, 48e3)
        );
    }
}

#[test]
fn preview_of_rotated_and_variable_fps_video() {
    let tools = require_ffmpeg!();
    let i = info(tools, &rotated_phone_video());
    let cancel = CancelToken::new();
    let size = decode::fit_size(&i, 1000, 1000);
    assert_eq!(size, (180, 320));
    let p = decode::frame(tools, &i, 1.0, Seek::Exact, size, false, &cancel)
        .unwrap()
        .unwrap();
    assert_eq!((p.width, p.height), (180, 320));
}

#[test]
fn waveform_and_thumbnails() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let cancel = CancelToken::new();
    let mut w = waveform::Waveform::new(i.audio.len());
    waveform::decode(tools, &i, &cancel, |chunk| w.push_mono(chunk)).unwrap();
    for track in &w.tracks {
        assert!(
            (track.known_seconds() - 20.0).abs() < 0.1,
            "{}",
            track.known_seconds()
        );
        let (lo, hi) = track.columns(5.0, 6.0, 1)[0].unwrap();
        assert!(hi > 0.4 && hi < 0.6 && lo < -0.4, "{lo} {hi}");
    }
    let jpeg = thumbs::grab(tools, &i, 3.0, false, &cancel)
        .unwrap()
        .unwrap();
    // The fixture frames are flat colours, so the pictures are tiny.
    assert!(
        jpeg.len() > 100 && jpeg.starts_with(&[0xFF, 0xD8]),
        "{} bytes",
        jpeg.len()
    );
    assert!(
        thumbs::grab(tools, &i, 3.5, true, &cancel)
            .unwrap()
            .is_some()
    );
}

#[test]
fn one_ffmpeg_makes_several_thumbnails() {
    let tools = require_ffmpeg!();
    let i = info(tools, &game_recording());
    let cancel = CancelToken::new();
    // 19 s by keyframes gives no picture (the last keyframe is at 18 s), as
    // with one ffmpeg per picture: the others of the batch still come.
    let times = [1.0, 7.5, 19.0, 15.0];
    for exact in [false, true] {
        let pictures = thumbs::grab_many(tools, &i, &times, exact, &cancel).unwrap();
        assert_eq!(pictures.len(), times.len());
        for (k, picture) in pictures.iter().enumerate() {
            let alone = thumbs::grab(tools, &i, times[k], exact, &cancel).unwrap();
            assert_eq!(
                picture.is_some(),
                alone.is_some(),
                "picture {k}, exact {exact}: batch {:?} bytes, alone {:?} bytes",
                picture.as_ref().map(Vec::len),
                alone.as_ref().map(Vec::len)
            );
            if let Some(jpeg) = picture {
                let img = image::load_from_memory(jpeg).unwrap();
                assert_eq!((img.width(), img.height()), thumbs::size(&i), "picture {k}");
            }
        }
        let made = pictures.iter().filter(|p| p.is_some()).count();
        assert!(made >= 3, "exact {exact}: {made} of 4");
    }
}

/// The two-pass tests run one at a time, so [`two_pass_ffmpegs`] sees only its own.
static TWO_PASS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Running ffmpeg children of this process that belong to a two-pass export.
#[cfg(windows)]
fn two_pass_ffmpegs() -> usize {
    let script = format!(
        "@(Get-CimInstance Win32_Process -Filter \"ParentProcessId={} AND Name='ffmpeg.exe'\" | \
         Where-Object {{ $_.CommandLine -like '*framecut-pass*' }}).Count",
        std::process::id()
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[cfg(not(windows))]
fn two_pass_ffmpegs() -> usize {
    0
}

fn fit_job(info: &MediaInfo, limit_mb: f64, dir: &Path) -> Job {
    let mut s = settings(
        ExportMode::FitSize,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    s.size_limit_mb = limit_mb;
    Job {
        info: info.clone(),
        start: 0.0,
        end: info.duration,
        settings: s,
        dir: dir.to_path_buf(),
        log_dir: dir.join("logs"),
        work_dir: dir.join("work"),
        suffix: export::CUT_SUFFIX.into(),
        name: None,
        copy_to: Vec::new(),
        replace: Vec::new(),
    }
}

/// Files directly in `dir`, and everything left in the two-pass work folder.
fn leftovers(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let files = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    let work = std::fs::read_dir(dir.join("work"))
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    (files, work)
}

/// Whether the MP4's index comes before the media data, for playback in browsers.
fn moov_first(path: &Path) -> bool {
    let bytes = std::fs::read(path).unwrap();
    let mut at = 0usize;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        match &bytes[at + 4..at + 8] {
            b"moov" => return true,
            b"mdat" => return false,
            _ => {}
        }
        if size < 8 {
            return false;
        }
        at += size;
    }
    false
}

#[test]
fn fit_to_size_lands_just_under_the_limit() {
    let tools = require_ffmpeg!();
    let i = info(tools, &noisy_recording());
    let _one_at_a_time = TWO_PASS.lock().unwrap_or_else(|e| e.into_inner());
    for (limit, size) in [(10.0, (1280, 720)), (25.0, (1280, 720)), (2.0, (640, 360))] {
        let dir = out_dir(&format!("под размер {limit}"));
        let job = fit_job(&i, limit, &dir);
        let mut passes = Vec::new();
        let done = export::run(tools, &job, &CancelToken::new(), |stage| {
            if let Stage::Encoding { pass, fraction, .. } = stage {
                passes.push((pass, fraction));
            }
        })
        .unwrap_or_else(|f| panic!("{limit} MB: {}", f.message));
        let bytes = std::fs::metadata(&done.path).unwrap().len();
        let limit_bytes = (limit * sizefit::MB) as u64;
        let report = done.fit.expect("a fit report");
        eprintln!(
            "{limit} MB: {bytes} bytes = {:.1} % of the limit, {}x{} {} fps, video {} kbit/s, re-encoded {} times",
            bytes as f64 / limit_bytes as f64 * 100.0,
            report.plan.width,
            report.plan.height,
            report.plan.fps,
            report.video_kbps,
            report.reencodes
        );
        assert_eq!(report.size, bytes);
        assert!(bytes <= limit_bytes, "{limit} MB: {bytes} bytes is over");
        assert!(
            bytes as f64 >= limit_bytes as f64 * 0.85,
            "{limit} MB: only {bytes} bytes"
        );
        assert_eq!(done.path.extension().unwrap(), "mp4");
        assert!(moov_first(&done.path), "faststart");
        let st = streams(tools, &done.path);
        assert_eq!(st.video_codec, "h264");
        assert_eq!(st.audio, ["aac"], "two tracks mixed into one");
        assert_eq!((st.width, st.height), size);
        assert!((st.duration - 30.0).abs() < 0.1, "{}", st.duration);
        // One bar for both passes: first half, then second half.
        assert!(passes.iter().any(|(p, f)| *p == Pass::First && *f < 0.5));
        assert!(passes.iter().any(|(p, f)| *p == Pass::Second && *f > 0.5));
        assert!(
            passes.windows(2).all(|w| w[1].1 >= w[0].1 - 1e-9),
            "never goes back"
        );
        let (files, work) = leftovers(&dir);
        assert_eq!(files, std::slice::from_ref(&done.path));
        assert!(work.is_empty(), "statistics left: {work:?}");
    }
}

/// A video card encoder that does not work here: the processor takes over
/// (or, with the fallback off, the export fails), in both modes.
#[test]
fn a_failing_video_card_falls_back_to_the_processor() {
    let tools = require_ffmpeg!();
    let found = encoders::detect(tools, &CancelToken::new());
    let Some(broken) = Encoder::HARDWARE
        .into_iter()
        .find(|e| !found.working.contains(&(VideoCodec::H264, *e)))
    else {
        eprintln!("every video card encoder works here: nothing to fall back from");
        return;
    };
    let i = info(tools, &noisy_recording());
    let dir = out_dir(&format!("откат {broken:?}"));
    let mut s = settings(
        ExportMode::Precise,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    s.encoder = broken;
    let done = export(tools, &i, 1.0, 3.0, s.clone(), &dir);
    assert!(done.fell_back);
    assert_eq!(
        (done.encoder, done.failed_encoder),
        (Some(Encoder::Cpu), Some(broken))
    );

    let mut job = fit_job(&i, 2.0, &dir);
    job.end = 5.0;
    job.settings.encoder = broken;
    let done = export::run(tools, &job, &CancelToken::new(), |_| {})
        .unwrap_or_else(|f| panic!("{}", f.message));
    assert!(done.fell_back && done.failed_encoder == Some(broken));
    assert_eq!(done.encoder, Some(Encoder::Cpu));
    assert!(std::fs::metadata(&done.path).unwrap().len() <= (2.0 * sizefit::MB) as u64);

    // No fallback: an error, and nothing left behind.
    s.fallback = false;
    let job = Job {
        settings: s,
        start: 1.0,
        end: 3.0,
        ..fit_job(&i, 2.0, &dir)
    };
    let before = leftovers(&dir).0.len();
    let failure = export::run(tools, &job, &CancelToken::new(), |_| {}).expect_err("no fallback");
    assert!(!failure.cancelled);
    assert_eq!(leftovers(&dir).0.len(), before, "nothing new");
}

/// Every video card encoder that passed the check: one pass, under the limit.
#[test]
fn fit_to_size_on_a_video_card_is_one_pass_under_the_limit() {
    let tools = require_ffmpeg!();
    let found = encoders::detect(tools, &CancelToken::new());
    let i = info(tools, &noisy_recording());
    for (codec, encoder) in found.working {
        for limit in [10.0, 2.0] {
            let dir = out_dir(&format!("под размер {encoder:?} {codec:?} {limit}"));
            let mut job = fit_job(&i, limit, &dir);
            job.settings.codec = codec;
            job.settings.encoder = encoder;
            let mut passes = Vec::new();
            let started = std::time::Instant::now();
            let done = export::run(tools, &job, &CancelToken::new(), |stage| {
                if let Stage::Encoding { pass, .. } = stage {
                    passes.push(pass);
                }
            })
            .unwrap_or_else(|f| panic!("{encoder:?} {codec:?} {limit} MB: {}", f.message));
            let bytes = std::fs::metadata(&done.path).unwrap().len();
            let limit_bytes = (limit * sizefit::MB) as u64;
            let report = done.fit.expect("a fit report");
            eprintln!(
                "{encoder:?} {codec:?} {limit} MB: {:.1} % of the limit, re-encoded {} times, {:.1} s",
                bytes as f64 / limit_bytes as f64 * 100.0,
                report.reencodes,
                started.elapsed().as_secs_f64()
            );
            assert_eq!(done.encoder, Some(encoder));
            assert!(!done.fell_back);
            assert!(bytes <= limit_bytes, "{limit} MB: {bytes} bytes is over");
            assert!(
                !passes.contains(&Pass::First) && !passes.contains(&Pass::Second),
                "one pass: {passes:?}"
            );
            let (files, work) = leftovers(&dir);
            assert_eq!(files, std::slice::from_ref(&done.path));
            assert!(work.is_empty(), "{work:?}");
        }
    }
}

#[test]
fn fit_to_size_refuses_an_impossible_limit() {
    let tools = require_ffmpeg!();
    let i = info(tools, &noisy_recording());
    let dir = out_dir("невозможный размер");
    let failure =
        export::run(tools, &fit_job(&i, 0.3, &dir), &CancelToken::new(), |_| {}).unwrap_err();
    assert!(!failure.cancelled);
    assert!(
        failure.message.contains("Сократите фрагмент в"),
        "{}",
        failure.message
    );
    let (files, work) = leftovers(&dir);
    assert!(files.is_empty() && work.is_empty());
}

#[test]
fn fit_to_size_cancels_cleanly_in_either_pass() {
    let tools = require_ffmpeg!();
    let i = info(tools, &noisy_recording());
    let _one_at_a_time = TWO_PASS.lock().unwrap_or_else(|e| e.into_inner());
    for when in [Pass::First, Pass::Second] {
        let dir = out_dir(&format!("отмена под размер {when:?}"));
        let cancel = CancelToken::new();
        let canceller = cancel.clone();
        let mut running = None;
        let result = export::run(tools, &fit_job(&i, 10.0, &dir), &cancel, |stage| {
            if let Stage::Encoding { pass, fraction, .. } = stage
                && pass == when
                && fraction > if when == Pass::First { 0.1 } else { 0.6 }
                && running.is_none()
            {
                // Proves the count below can see the process at all.
                running = Some(two_pass_ffmpegs());
                canceller.cancel();
            }
        });
        if cfg!(windows) {
            assert_eq!(
                running,
                Some(1),
                "{when:?}: ffmpeg was running when cancelled"
            );
        }
        assert!(running.is_some(), "{when:?} was reached");
        assert_eq!(two_pass_ffmpegs(), 0, "{when:?}: ffmpeg left running");
        let failure = result.expect_err("cancelled");
        assert!(failure.cancelled, "{when:?}: {}", failure.message);
        let (files, work) = leftovers(&dir);
        assert!(files.is_empty(), "{when:?} left {files:?}");
        assert!(work.is_empty(), "{when:?} left statistics {work:?}");
    }
}

/// Packet sizes of a whole file, as the editor reads them when it opens it.
fn size_index(tools: &FfTools, i: &MediaInfo) -> framecut_core::sizes::SizeIndex {
    let mut builder = framecut_core::sizes::Builder::new(i);
    frames::read_all(tools, i, &CancelToken::new(), &mut builder, |_, _| {}).unwrap();
    builder.finish()
}

struct Compared {
    name: String,
    estimate: u64,
    actual: u64,
}

impl Compared {
    fn deviation(&self) -> f64 {
        (self.estimate as f64 - self.actual as f64) / self.actual as f64 * 100.0
    }
}

/// Exports with these settings and compares the file with the estimate.
fn compare(
    tools: &FfTools,
    path: &Path,
    name: &str,
    start: f64,
    end: f64,
    s: Settings,
) -> Compared {
    let i = info(tools, path);
    let sizes = size_index(tools, &i);
    let e = framecut_core::estimate::estimate(&framecut_core::estimate::Input {
        info: &i,
        settings: &s,
        start,
        end,
        sizes: Some(&sizes),
        keyframe: None,
    })
    .unwrap_or_else(|| panic!("{name}: no estimate"));
    let dir = out_dir(&format!("оценка {name}"));
    let done = export(tools, &i, start, end, s, &dir);
    assert!(
        (done.start - e.start).abs() < 1e-3,
        "{name}: starts at {} vs {}",
        done.start,
        e.start
    );
    let c = Compared {
        name: name.into(),
        estimate: e.bytes,
        actual: std::fs::metadata(&done.path).unwrap().len(),
    };
    eprintln!(
        "| {} | {} | {} | {:+.2} % |",
        c.name,
        c.estimate,
        c.actual,
        c.deviation()
    );
    c
}

#[test]
fn fast_export_sizes_match_the_estimate() {
    let tools = require_ffmpeg!();
    let fast = |mode, tracks: &[(bool, f32)]| settings(ExportMode::Fast, mode, tracks);
    let game = game_recording();
    let both = [(true, 1.0), (true, 1.0)];
    let cases = [
        (
            game.clone(),
            "быстрый весь, дорожки раздельно",
            0.0,
            20.0,
            fast(AudioMode::Separate, &both),
        ),
        (
            game.clone(),
            "быстрый 3,3-11,7, раздельно",
            3.3,
            11.7,
            fast(AudioMode::Separate, &both),
        ),
        (
            game.clone(),
            "быстрый 3,3-11,7, свести в одну",
            3.3,
            11.7,
            fast(AudioMode::Mix, &both),
        ),
        (
            game.clone(),
            "быстрый 3,3-11,7, одна дорожка",
            3.3,
            11.7,
            fast(AudioMode::Mix, &[(true, 1.0), (false, 1.0)]),
        ),
        (
            game.clone(),
            "быстрый 3,3-11,7, громче",
            3.3,
            11.7,
            fast(AudioMode::Separate, &[(true, 1.5), (true, 1.0)]),
        ),
        (
            game.clone(),
            "быстрый 3,3-11,7, без звука",
            3.3,
            11.7,
            fast(AudioMode::Mix, &[(false, 1.0), (false, 1.0)]),
        ),
        (
            game.clone(),
            "быстрый 9,0-9,5 (короткий)",
            9.0,
            9.5,
            fast(AudioMode::Separate, &both),
        ),
        (
            mkv_with_b_frames(),
            "быстрый mkv b-кадры 5-15",
            5.0,
            15.0,
            fast(AudioMode::Mix, &[(true, 1.0)]),
        ),
        (
            hevc_mkv_with_b_frames(),
            "быстрый hevc b-кадры 5-15",
            5.0,
            15.0,
            fast(AudioMode::Mix, &[(true, 1.0)]),
        ),
        (
            pcm_mkv(),
            "быстрый pcm → mkv 2-12",
            2.0,
            12.0,
            fast(AudioMode::Separate, &both),
        ),
        (
            silent_video(),
            "быстрый без звука 1-4",
            1.0,
            4.0,
            fast(AudioMode::Mix, &[]),
        ),
        (
            noisy_recording(),
            "быстрый шумная 720p60 5-15",
            5.0,
            15.0,
            fast(AudioMode::Separate, &both),
        ),
    ];
    let mut worst: f64 = 0.0;
    for (path, name, start, end, s) in cases {
        let c = compare(tools, &path, name, start, end, s);
        worst = worst.max(c.deviation().abs());
        // The aim is 5 %; it comes out within 1.5 % on these files.
        assert!(
            c.deviation().abs() <= 3.0,
            "{}: {:+.2} %",
            c.name,
            c.deviation()
        );
    }
    eprintln!("worst fast deviation: {worst:.2} %");
}

#[test]
fn fit_to_size_and_precise_sizes_against_the_estimate() {
    let tools = require_ffmpeg!();
    let _one_at_a_time = TWO_PASS.lock().unwrap_or_else(|e| e.into_inner());
    let both = [(true, 1.0), (true, 1.0)];
    let fit = |limit: f64| Settings {
        size_limit_mb: limit,
        ..settings(ExportMode::FitSize, AudioMode::Mix, &both)
    };
    let noisy = noisy_recording();
    for (name, start, end, s) in [
        ("под размер 10 МБ, шумная 0-20", 0.0, 20.0, fit(10.0)),
        ("под размер 3 МБ, шумная 5-15", 5.0, 15.0, fit(3.0)),
        (
            "под размер 25 МБ, шумная 0-30 (потолок битрейта)",
            0.0,
            30.0,
            fit(25.0),
        ),
    ] {
        let c = compare(tools, &noisy, name, start, end, s);
        assert!(
            c.deviation().abs() <= 3.0,
            "{}: {:+.2} %",
            c.name,
            c.deviation()
        );
    }
    // Simple pictures need fewer bits than the plan offers: the file comes out
    // smaller than the estimate, which only says what the mode aims at.
    let c = compare(
        tools,
        &game_recording(),
        "под размер 2 МБ, простая картинка 0-20",
        0.0,
        20.0,
        fit(2.0),
    );
    assert!(c.actual <= (2.0 * sizefit::MB) as u64);
    // Precise at a set bitrate: a picture that needs the bits gets close to it.
    let precise = |mbps: f64, short_side: Option<u32>, fps: Option<f64>| Settings {
        precise: PreciseSettings {
            short_side,
            fps,
            video_mbps: Some(mbps),
            audio: true,
            audio_kbps: Some(128),
        },
        ..settings(ExportMode::Precise, AudioMode::Mix, &both)
    };
    for (name, start, end, s) in [
        (
            "точный 4 Мбит/с, шумная 0-10",
            0.0,
            10.0,
            precise(4.0, None, None),
        ),
        (
            "точный 1,5 Мбит/с 480p30, шумная 5-20",
            5.0,
            20.0,
            precise(1.5, Some(480), Some(30.0)),
        ),
    ] {
        let c = compare(tools, &noisy, name, start, end, s);
        assert!(
            c.deviation().abs() <= 10.0,
            "{}: {:+.2} %",
            c.name,
            c.deviation()
        );
    }
    // A simple picture cannot use all the bits: smaller, reported for the record.
    let c = compare(
        tools,
        &game_recording(),
        "точный 4 Мбит/с, простая картинка 0-20",
        0.0,
        20.0,
        precise(4.0, None, None),
    );
    assert!(
        c.actual as f64 <= c.estimate as f64 * 1.1,
        "{}: {:+.2} %",
        c.name,
        c.deviation()
    );
}

#[test]
fn precise_settings_shape_the_file() {
    let tools = require_ffmpeg!();
    let i = info(tools, &noisy_recording());
    let dir = out_dir("точный 480p30 без звука");
    let mut s = settings(
        ExportMode::Precise,
        AudioMode::Mix,
        &[(true, 1.0), (true, 1.0)],
    );
    s.precise = PreciseSettings {
        short_side: Some(480),
        fps: Some(30.0),
        video_mbps: Some(1.0),
        audio: false,
        audio_kbps: None,
    };
    let done = export(tools, &i, 2.0, 6.0, s.clone(), &dir);
    let out = streams(tools, &done.path);
    assert_eq!((out.width, out.height), (854, 480));
    assert!(out.audio.is_empty(), "sound off");
    assert!((out.duration - 4.0).abs() < 0.1, "{}", out.duration);
    assert!(
        (118..=122).contains(&out.video_frames),
        "30 fps for 4 s: {}",
        out.video_frames
    );

    // With sound at a set bitrate, as the source's size and rate.
    s.precise = PreciseSettings {
        video_mbps: Some(2.0),
        audio_kbps: Some(96),
        ..PreciseSettings::default()
    };
    let done = export(tools, &i, 2.0, 6.0, s, &dir);
    let out = streams(tools, &done.path);
    assert_eq!((out.width, out.height), (1280, 720));
    assert_eq!(out.audio, ["aac"]);
    assert!(
        (238..=242).contains(&out.video_frames),
        "60 fps kept: {}",
        out.video_frames
    );
    let audio = info(tools, &done.path).audio[0].bit_rate.unwrap();
    assert!(
        (80_000.0..=112_000.0).contains(&audio),
        "96 kbit/s: {audio}"
    );
}
/// Run by hand on a long file:
/// `FRAMECUT_LONG_FILE=<path> cargo test --release --test ffmpeg long_file -- --ignored --nocapture`
#[test]
#[ignore]
fn long_file_size_index() {
    let tools = require_ffmpeg!();
    let Some(path) = std::env::var_os("FRAMECUT_LONG_FILE") else {
        eprintln!("FRAMECUT_LONG_FILE is not set");
        return;
    };
    let path = PathBuf::from(path);
    let i = info(tools, &path);
    let file_bytes = std::fs::metadata(&path).unwrap().len();

    let started = std::time::Instant::now();
    let mut builder = framecut_core::sizes::Builder::new(&i);
    let mut frame_index = frames::FrameIndex::default();
    frames::read_all(tools, &i, &CancelToken::new(), &mut builder, |p, r| {
        frame_index.insert(p, r)
    })
    .unwrap();
    let read = started.elapsed();
    let sizes = builder.finish();
    let cache = sizes.to_bytes(&i);
    let started = std::time::Instant::now();
    let restored = framecut_core::sizes::SizeIndex::from_bytes(&cache, &i).unwrap();
    let load = started.elapsed();
    assert_eq!(restored, sizes);
    eprintln!(
        "{:.0} s of {}x{}, {:.2} GB: {} packets read in {:.1} s ({:.0} MB/s); index {:.1} MB in memory, \
         cache {:.1} MB, loaded from cache in {} ms; frame index {} frames",
        i.duration,
        i.video.width,
        i.video.height,
        file_bytes as f64 / 1e9,
        sizes.packet_count(),
        read.as_secs_f64(),
        file_bytes as f64 / 1e6 / read.as_secs_f64(),
        sizes.heap_bytes() as f64 / 1_048_576.0,
        cache.len() as f64 / 1_048_576.0,
        load.as_millis(),
        frame_index.frame_count(),
    );

    // What a moving slider costs: an estimate for many different ranges.
    let both = vec![(true, 1.0); i.audio.len()];
    let s = settings(ExportMode::Fast, AudioMode::Separate, &both);
    let calls = 100_000u32;
    let started = std::time::Instant::now();
    let mut total = 0u64;
    for n in 0..calls {
        let start = f64::from(n * 7919 % 7000);
        let end = start + f64::from(n % 3600) + 0.5;
        let e = framecut_core::estimate::estimate(&framecut_core::estimate::Input {
            info: &i,
            settings: &s,
            start,
            end,
            sizes: Some(&sizes),
            keyframe: None,
        });
        total += e.map_or(0, |e| e.bytes);
    }
    let per_call = started.elapsed().as_secs_f64() / f64::from(calls) * 1e6;
    eprintln!("estimate: {per_call:.2} µs a call ({total})");
    assert!(per_call < 1000.0);

    // Two minutes from the middle, copied for real.
    let c = compare(
        tools,
        &path,
        "быстрый 2 минуты из середины длинного файла",
        3600.5,
        3720.0,
        s,
    );
    assert!(c.deviation().abs() <= 3.0, "{:+.2} %", c.deviation());
}

/// 10 s that start black for 2 s, then white: the 10 % frame is black.
fn dark_start() -> PathBuf {
    fixture("тёмное начало.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=320x180:r=25:d=2",
                "-f",
                "lavfi",
                "-i",
                "color=c=white:s=320x180:r=25:d=8",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1[v]",
                "-map",
                "[v]",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-g",
                "25",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "mp4",
                out,
            ],
        )
    })
}

#[test]
fn list_thumbnails_skip_a_black_start() {
    let tools = require_ffmpeg!();
    let thumb = listthumbs::make(
        tools,
        &dark_start(),
        listthumbs::Size::List,
        &CancelToken::new(),
    );
    assert!(
        (thumb.duration.unwrap() - 10.0).abs() < 0.1,
        "{:?}",
        thumb.duration
    );
    assert_eq!(thumb.size, (128, 72));
    let rgb = thumb.rgb.expect("a frame");
    assert_eq!(rgb.len(), 128 * 72 * 3);
    assert!(
        listthumbs::mean_luma(&rgb) > 200.0,
        "the white part: {}",
        listthumbs::mean_luma(&rgb)
    );
}

#[test]
fn list_thumbnails_fill_16_9_without_stretching() {
    let tools = require_ffmpeg!();
    // A tall phone video: cut at the middle, not squeezed.
    let thumb = listthumbs::make(
        tools,
        &rotated_phone_video(),
        listthumbs::Size::Card,
        &CancelToken::new(),
    );
    assert_eq!(thumb.size, (284, 160));
    assert_eq!(thumb.rgb.map(|p| p.len()), Some(284 * 160 * 3));
    assert!((thumb.duration.unwrap() - 4.0).abs() < 0.1);
}

#[test]
fn list_thumbnails_of_broken_and_very_short_files() {
    let tools = require_ffmpeg!();
    let broken = fixtures().join("битый.mp4");
    std::fs::write(&broken, b"not a video at all, just bytes").unwrap();
    let thumb = listthumbs::make(tools, &broken, listthumbs::Size::List, &CancelToken::new());
    assert_eq!(thumb.rgb, None);
    assert_eq!(thumb.duration, None);

    let short = fixture("очень короткий.mp4", |t, out| {
        ffmpeg(
            t,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=0.1",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "mp4",
                out,
            ],
        )
    });
    let thumb = listthumbs::make(tools, &short, listthumbs::Size::List, &CancelToken::new());
    assert!(thumb.rgb.is_some(), "a frame of a 0.1 s video");
    assert!(thumb.duration.unwrap() < 0.5);
}

// ---- «Конвертировать в MP4» ----

/// The codecs, track names and kinds of every stream of a file.
fn stream_list(tools: &FfTools, path: &Path) -> Vec<(String, String)> {
    let out = Command::new(&tools.ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(','))
        .map(|(codec, kind)| (kind.trim().to_string(), codec.trim().to_string()))
        .collect()
}

/// An MKV of H.264 with Opus and FLAC sound, subtitles and an attached file.
fn mkv_with_everything() -> PathBuf {
    fixture("всё сразу.mkv", |tools, out| {
        let dir = fixtures();
        let srt = dir.join("субтитры.srt");
        std::fs::write(&srt, "1\n00:00:00,500 --> 00:00:02,000\nПривет\n\n").unwrap();
        let attached = dir.join("заметка.txt");
        std::fs::write(&attached, "FrameCut").unwrap();
        ffmpeg(
            tools,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=320x180:r=30:d=4",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=4",
                "-f",
                "lavfi",
                "-i",
                "sine=f=1000:d=4",
                "-i",
                srt.to_str().unwrap(),
                "-map",
                "0",
                "-map",
                "1",
                "-map",
                "2",
                "-map",
                "3",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a:0",
                "libopus",
                "-c:a:1",
                "flac",
                "-c:s",
                "srt",
                "-metadata:s:a:0",
                "title=Игра",
                "-metadata:s:a:1",
                "title=Микрофон",
                "-attach",
                attached.to_str().unwrap(),
                "-metadata:s:t",
                "mimetype=text/plain",
                "-f",
                "matroska",
                out,
            ],
        );
    })
}

#[test]
fn remux_keeps_every_sound_track_and_drops_the_rest() {
    let tools = require_ffmpeg!();
    let dir = out_dir("ремукс");
    let source = dir.join("всё сразу.mkv");
    std::fs::copy(mkv_with_everything(), &source).unwrap();
    let before = info(tools, &source);
    let mut last = 0.0;
    let done = remux::run(
        tools,
        &before,
        true,
        &dir.join("logs"),
        &CancelToken::new(),
        |f| last = f,
    )
    .unwrap();
    assert_eq!(done.path, dir.join("всё сразу.mp4"));
    assert!(done.audio_converted);
    assert!(done.warning.is_none(), "{:?}", done.warning);
    assert!(done.size > 0 && last > 0.9);
    let list = stream_list(tools, &done.path);
    assert_eq!(
        list,
        vec![
            ("video".to_string(), "h264".to_string()),
            ("audio".to_string(), "aac".to_string()),
            ("audio".to_string(), "aac".to_string()),
        ]
    );
    let after = info(tools, &done.path);
    assert!(
        (after.duration - before.duration).abs() < 0.1,
        "{} vs {}",
        after.duration,
        before.duration
    );
    // The video is the source's, untouched.
    assert_eq!(after.video.width, 320);
    // No unfinished file left behind; the source stays.
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!left.iter().any(|n| n.ends_with(".tmp")), "{left:?}");
    assert!(source.exists());
    // A second conversion does not overwrite the first.
    let again = remux::run(
        tools,
        &before,
        true,
        &dir.join("logs"),
        &CancelToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(again.path, dir.join("всё сразу_1.mp4"));
}

#[test]
fn remux_without_conversion_copies_the_sound_mp4_takes() {
    let tools = require_ffmpeg!();
    let dir = out_dir("ремукс как есть");
    let source = dir.join("всё сразу.mkv");
    std::fs::copy(mkv_with_everything(), &source).unwrap();
    let done = remux::run(
        tools,
        &info(tools, &source),
        false,
        &dir.join("logs"),
        &CancelToken::new(),
        |_| {},
    )
    .unwrap();
    assert!(!done.audio_converted);
    let codecs: Vec<String> = stream_list(tools, &done.path)
        .into_iter()
        .filter(|(k, _)| k == "audio")
        .map(|(_, c)| c)
        .collect();
    assert_eq!(codecs, ["opus", "flac"]);
}

#[test]
fn a_cancelled_remux_leaves_nothing() {
    let tools = require_ffmpeg!();
    let dir = out_dir("ремукс отмена");
    let source = dir.join("всё сразу.mkv");
    std::fs::copy(mkv_with_everything(), &source).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let failure = remux::run(
        tools,
        &info(tools, &source),
        true,
        &dir.join("logs"),
        &cancel,
        |_| {},
    )
    .unwrap_err();
    assert!(failure.cancelled);
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        left.iter().filter(|n| n.as_str() != "logs").count(),
        1,
        "{left:?}"
    );
}

/// The files in `testdata`, each copied to a temporary folder first: how
/// long a conversion takes and what comes out. Run by hand:
/// `cargo test -p framecut-core --test ffmpeg remux_testdata -- --ignored --nocapture`.
#[test]
#[ignore = "uses the large files of testdata"]
fn remux_testdata() {
    let tools = require_ffmpeg!();
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let dir = out_dir("ремукс testdata");
    for entry in std::fs::read_dir(&testdata).unwrap().flatten() {
        let src = entry.path();
        if !remux::offered_for(&src) {
            continue;
        }
        let copy = dir.join(src.file_name().unwrap());
        std::fs::copy(&src, &copy).unwrap();
        let before = info(tools, &copy);
        let size = std::fs::metadata(&copy).unwrap().len();
        match remux::run(
            tools,
            &before,
            true,
            &dir.join("logs"),
            &CancelToken::new(),
            |_| {},
        ) {
            Ok(done) => {
                let after = info(tools, &done.path);
                let tracks =
                    |i: &MediaInfo| i.audio.iter().map(|a| a.codec.clone()).collect::<Vec<_>>();
                println!(
                    "{}: {:.2} s, {:.1} MB -> {:.1} MB, duration {:.3} -> {:.3}, sound {:?} -> {:?}, tag {}, aac {}{}",
                    src.file_name().unwrap().to_string_lossy(),
                    done.seconds,
                    size as f64 / 1e6,
                    done.size as f64 / 1e6,
                    before.duration,
                    after.duration,
                    tracks(&before),
                    tracks(&after),
                    after.video.codec,
                    done.audio_converted,
                    done.warning
                        .map(|w| format!(", WARNING {w}"))
                        .unwrap_or_default(),
                );
                assert_eq!(after.audio.len(), before.audio.len());
                assert!((after.duration - before.duration).abs() < 0.2);
            }
            Err(f) => println!(
                "{}: FAILED {}",
                src.file_name().unwrap().to_string_lossy(),
                f.message
            ),
        }
    }
}
/// How long exports of the `testdata` files take against what
/// [`framecut_core::timing`] expected, with no earlier exports to go by.
/// Run by hand:
/// `cargo test -p framecut-core --test ffmpeg estimate_vs_actual -- --ignored --nocapture`.
#[test]
#[ignore = "encodes the large files of testdata for minutes"]
fn estimate_vs_actual() {
    use framecut_core::timing;
    let tools = require_ffmpeg!();
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let none = std::collections::BTreeMap::new();
    let cases: [(&str, f64, ExportMode, Encoder); 7] = [
        (
            "игра с двумя дорожками.mp4",
            30.0,
            ExportMode::Precise,
            Encoder::Cpu,
        ),
        (
            "игра с двумя дорожками.mp4",
            30.0,
            ExportMode::Precise,
            Encoder::Nvenc,
        ),
        (
            "игра с двумя дорожками.mp4",
            30.0,
            ExportMode::FitSize,
            Encoder::Cpu,
        ),
        (
            "игра с двумя дорожками.mp4",
            30.0,
            ExportMode::Fast,
            Encoder::Cpu,
        ),
        ("4k hevc 90с.mkv", 20.0, ExportMode::Precise, Encoder::Cpu),
        ("4k hevc 90с.mkv", 20.0, ExportMode::Precise, Encoder::Nvenc),
        ("4k hevc 90с.mkv", 90.0, ExportMode::Fast, Encoder::Cpu),
    ];
    for (k, (name, length, mode, encoder)) in cases.into_iter().enumerate() {
        let path = testdata.join(name);
        let i = info(tools, &path);
        let dir = out_dir(&format!("оценка {k}"));
        let tracks: Vec<(bool, f32)> = i.audio.iter().map(|_| (true, 1.0)).collect();
        let mut s = settings(mode, AudioMode::Separate, &tracks);
        s.encoder = encoder;
        s.size_limit_mb = 8.0;
        let job = Job {
            info: i.clone(),
            start: 0.0,
            end: length,
            settings: s.clone(),
            dir: dir.clone(),
            log_dir: dir.join("logs"),
            work_dir: dir.join("work"),
            suffix: export::CUT_SUFFIX.into(),
            name: None,
            copy_to: Vec::new(),
            replace: Vec::new(),
        };
        let started = std::time::Instant::now();
        let done = export::run(tools, &job, &CancelToken::new(), |_| {}).unwrap();
        let actual = started.elapsed().as_secs_f64();
        let source = (i.video.width, i.video.height, i.video.fps());
        let output = match (mode, &done.fit) {
            (ExportMode::FitSize, Some(f)) => (f.plan.width, f.plan.height, f.plan.fps),
            (ExportMode::Precise, _) => {
                let o = export::precise_out(&i, &s);
                (o.width, o.height, o.fps)
            }
            _ => source,
        };
        let size = std::fs::metadata(&path).unwrap().len();
        let used = done.encoder.unwrap_or(encoder);
        let t = timing::Job {
            format: OutputFormat::Mp4,
            mode,
            encoder: used,
            codec: VideoCodec::H264,
            seconds: length,
            source,
            output,
            bytes: (size as f64 * length / i.duration) as u64,
            two_pass: mode == ExportMode::FitSize && used == Encoder::Cpu,
        };
        let expected = timing::estimate(&t, &none).unwrap().seconds;
        println!(
            "{name} {length:.0} s, {mode:?} {used:?}{}: expected {expected:.1} s, took {actual:.1} s ({:+.0} %)",
            if done.fell_back { " (fell back)" } else { "" },
            (expected / actual - 1.0) * 100.0
        );
    }
}
