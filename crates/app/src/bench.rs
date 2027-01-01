//! `framecut --bench-latency <file>`: measures Play/Pause delays without a window.
//!
//! Sound times are when the sound leaves the speakers: the moment the device
//! callback took the samples plus the device's own latency. The picture time is
//! when the player hands the first frame to the window.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use framecut_core::decode::{self, Seek};
use framecut_core::process::{self, Priority};
use framecut_core::{CancelToken, FfTools, MediaInfo, probe};

use crate::player::Player;

struct Bench {
    tools: FfTools,
    info: Arc<MediaInfo>,
    player: Player,
    size: (u32, u32),
    gains: Vec<f32>,
    cursor: f64,
    drift: Vec<f64>,
}

#[derive(Default)]
struct Stats(Vec<f64>);

impl Stats {
    fn push(&mut self, ms: f64) {
        self.0.push(ms);
    }
    fn line(&self, name: &str) -> String {
        if self.0.is_empty() {
            return format!("{name:<44} —");
        }
        let mean = self.0.iter().sum::<f64>() / self.0.len() as f64;
        let max = self.0.iter().copied().fold(f64::MIN, f64::max);
        let min = self.0.iter().copied().fold(f64::MAX, f64::min);
        format!(
            "{name:<44} mean {mean:7.1} ms   min {min:7.1}   max {max:7.1}   (n={})",
            self.0.len()
        )
    }
}

fn ms(d: f64) -> f64 {
    d * 1000.0
}

fn since(t0: Instant, t: Instant) -> f64 {
    if t >= t0 {
        t.duration_since(t0).as_secs_f64()
    } else {
        -t0.duration_since(t).as_secs_f64()
    }
}

impl Bench {
    // What the window does on these actions.
    fn api_seek(&mut self, t: f64) {
        if self.player.is_playing() {
            self.player.stop();
        }
        self.cursor = t;
    }

    /// Waits like the window: the cursor rests, and after a moment playback is
    /// prepared there.
    fn idle(&mut self, ms: u64) {
        let t0 = Instant::now();
        let mut prepared = false;
        while t0.elapsed() < Duration::from_millis(ms) {
            if !prepared && t0.elapsed() >= crate::player::SETTLE {
                self.player.prepare(
                    &self.tools,
                    &self.info,
                    self.cursor,
                    self.size.into(),
                    &self.gains,
                );
                prepared = true;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    fn api_play(&mut self) {
        self.player.play(
            &self.tools,
            &self.info,
            self.cursor,
            self.size.into(),
            &self.gains,
            None,
        );
    }

    fn api_pause(&mut self) {
        if let Some(t) = self.player.pause() {
            self.cursor = t;
        }
    }

    /// Play; returns (sound, picture) delays in ms.
    fn play(&mut self) -> Result<(f64, f64)> {
        let t0 = Instant::now();
        self.api_play();
        let (mut sound, mut picture) = (None, None);
        while t0.elapsed() < Duration::from_secs(10) {
            if let Some(tick) = self.player.tick(self.info.duration) {
                self.cursor = tick.position;
                if tick.picture.is_some() && picture.is_none() {
                    picture = Some(ms(t0.elapsed().as_secs_f64()));
                }
            }
            if sound.is_none()
                && let Some(st) = self.player.sound_times()
                && let Some(first) = st.first
                && first >= t0
            {
                sound = Some(ms(since(t0, first) + st.latency));
            }
            let no_sound = self.info.audio.is_empty();
            if picture.is_some() && (sound.is_some() || no_sound) {
                return Ok((sound.unwrap_or(0.0), picture.unwrap_or(0.0)));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        bail!("playback did not start within 10 s")
    }

    /// Keeps playing like the window does, collecting picture-to-sound drift.
    fn run_for(&mut self, seconds: f64, keep_drift: bool) {
        let t0 = Instant::now();
        while t0.elapsed().as_secs_f64() < seconds {
            if let Some(tick) = self.player.tick(self.info.duration) {
                self.cursor = tick.position;
                if keep_drift && tick.picture.is_some() {
                    self.drift.push(ms(tick.position - tick.picture_at));
                }
                if tick.ended {
                    break;
                }
            }
            // About the refresh rate of a 240 Hz screen.
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Pause; returns when the sound stopped, in ms after the call.
    fn pause(&mut self) -> f64 {
        let t1 = Instant::now();
        self.api_pause();
        std::thread::sleep(Duration::from_millis(150));
        match self.player.sound_times() {
            Some(st) => match st.last {
                // `last` is where the handed-over sound ends.
                Some(last) => ms(since(t1, last) + st.latency),
                None => 0.0,
            },
            None => 0.0,
        }
    }
}

fn ffmpeg_count() -> Option<usize> {
    if !cfg!(windows) {
        return None;
    }
    let mut command = process::command(Path::new("tasklist"), Priority::Normal);
    command.args(["/FI", "IMAGENAME eq ffmpeg.exe", "/FO", "CSV", "/NH"]);
    let out = process::run(command, &framecut_core::CancelToken::new()).ok()?;
    Some(
        String::from_utf8_lossy(&out.stdout)
            .matches("ffmpeg.exe")
            .count(),
    )
}

pub fn run(path: &Path) -> Result<()> {
    let tools =
        FfTools::locate().map_err(|missing| anyhow!("not found: {}", missing.join(", ")))?;
    let info = Arc::new(
        probe::probe(&tools, path, &CancelToken::new()).context("could not open the file")?,
    );
    let mut player = Player::new();
    player.open_audio();
    if let Some(e) = &player.audio_error {
        bail!("{e}");
    }
    let size = decode::fit_size(&info, 1280, 720);
    println!("File: {}", path.display());
    println!(
        "  {}x{} {:.3} fps {}, audio tracks: {}, length {:.1} s; preview {}x{}",
        info.video.width,
        info.video.height,
        info.video.fps(),
        info.video.codec,
        info.audio.len(),
        info.duration,
        size.0,
        size.1
    );
    let ffmpeg_before = ffmpeg_count();
    let mut b = Bench {
        gains: vec![1.0; info.audio.len()],
        tools,
        info,
        player,
        size,
        cursor: 0.0,
        drift: Vec::new(),
    };
    let duration = b.info.duration;

    // 1. Play/Pause in place: the cursor has been sitting there.
    b.api_seek(duration * 0.3);
    b.idle(2000);
    let (mut sound, mut picture, mut pause) =
        (Stats::default(), Stats::default(), Stats::default());
    for _ in 0..20 {
        let (s, p) = b.play()?;
        sound.push(s);
        picture.push(p);
        b.run_for(0.6, false);
        pause.push(b.pause());
        b.idle(300);
    }
    if let Some(st) = b.player.sound_times() {
        println!(
            "  sound device: buffer {:.1} ms, output latency {:.1} ms",
            ms(st.period),
            ms(st.latency)
        );
    }
    println!();
    println!("Play/Pause in place, 20 rounds:");
    println!("  {}", sound.line("Play → sound"));
    println!("  {}", picture.line("Play → first frame"));
    println!("  {}", pause.line("Pause → silence"));

    // 2. Play right after jumping elsewhere.
    let (mut sound, mut picture) = (Stats::default(), Stats::default());
    let (mut warm_sound, mut warm_picture) = (Stats::default(), Stats::default());
    for k in 0..10 {
        let t = duration * (0.05 + 0.09 * k as f64);
        b.api_seek(t);
        let (s, p) = b.play()?;
        sound.push(s);
        picture.push(p);
        b.run_for(0.3, false);
        b.pause();
        // The same after a second of looking at the new place.
        b.api_seek(t + duration * 0.03);
        b.idle(1000);
        let (s, p) = b.play()?;
        warm_sound.push(s);
        warm_picture.push(p);
        b.run_for(0.3, false);
        b.pause();
    }
    println!("Seek and Play at once, 10 times:");
    println!("  {}", sound.line("Play → sound"));
    println!("  {}", picture.line("Play → first frame"));
    println!("Seek, 1 s pause, then Play, 10 times:");
    println!("  {}", warm_sound.line("Play → sound"));
    println!("  {}", warm_picture.line("Play → first frame"));

    // 3. How long after a jump Play is instant, as in the window: the exact
    // still picture is decoded at the same time as playback is prepared.
    let (mut ready, mut alone, mut stills) = (Stats::default(), Stats::default(), Stats::default());
    let still_size = decode::fit_size(&b.info, 1920, 1080);
    for k in 0..6 {
        let t = duration * (0.12 + 0.13 * k as f64);
        for with_still in [true, false] {
            b.api_seek(t + if with_still { 0.0 } else { 1.0 });
            let t0 = Instant::now();
            let still = with_still.then(|| {
                let (tools, info, at) = (b.tools.clone(), b.info.clone(), b.cursor);
                std::thread::spawn(move || {
                    let s = Instant::now();
                    let _ = decode::frame(
                        &tools,
                        &info,
                        at,
                        Seek::Exact,
                        still_size,
                        false,
                        &CancelToken::new(),
                    );
                    s.elapsed().as_secs_f64()
                })
            });
            let mut prepared = false;
            while t0.elapsed() < Duration::from_secs(10) {
                if !prepared && t0.elapsed() >= crate::player::SETTLE {
                    b.player
                        .prepare(&b.tools, &b.info, b.cursor, b.size.into(), &b.gains);
                    prepared = true;
                }
                if prepared && b.player.ready() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let took = ms(t0.elapsed().as_secs_f64());
            if let Some(still) = still {
                ready.push(took);
                stills.push(ms(still.join().unwrap_or(0.0)));
            } else {
                alone.push(took);
            }
        }
    }
    println!("Seek while paused → player ready (Play is instant then), 6 times:");
    println!("  {}", ready.line("with the exact frame, as in the window"));
    println!("  {}", stills.line("  the exact frame itself meanwhile"));
    println!("  {}", alone.line("without the exact frame"));

    // 4. Still picture after a pause, as the window requests it.
    let mut still = Stats::default();
    for k in 0..3 {
        let t = duration * (0.2 + 0.2 * k as f64);
        let t0 = Instant::now();
        decode::frame(
            &b.tools,
            &b.info,
            t,
            Seek::Exact,
            still_size,
            false,
            &CancelToken::new(),
        )?;
        still.push(ms(t0.elapsed().as_secs_f64()));
    }
    println!(
        "A single exact frame {}x{} (how the window redraws the preview):",
        still_size.0, still_size.1
    );
    println!("  {}", still.line("decoding"));

    // 5. Sync after many cycles.
    b.api_seek(duration * 0.1);
    b.idle(1000);
    for _ in 0..50 {
        b.play()?;
        b.run_for(0.15, false);
        b.pause();
        b.idle(50);
    }
    b.drift.clear();
    let from = b.cursor;
    let t0 = Instant::now();
    b.play()?;
    b.run_for(3.0, true);
    let wall = t0.elapsed().as_secs_f64();
    b.pause();
    let speed = (b.cursor - from) / wall;
    let drift = &b.drift;
    let worst = drift.iter().map(|d| d.abs()).fold(0.0, f64::max);
    let mean = drift.iter().sum::<f64>() / drift.len().max(1) as f64;
    println!("After 50 Play/Pause rounds, 3 s of playback:");
    println!(
        "  sound leads the picture by {mean:.1} ms on average, worst case {worst:.1} ms \
         (frames shown {}; one frame = {:.1} ms)",
        drift.len(),
        ms(b.info.video.frame_duration())
    );
    println!(
        "  playback speed {:.3} of real time (including ~36 ms for the sound to start)",
        speed
    );

    drop(b);
    std::thread::sleep(Duration::from_millis(500));
    if let (Some(before), Some(after)) = (ffmpeg_before, ffmpeg_count()) {
        println!("ffmpeg processes: before the test {before}, after {after}");
    }
    Ok(())
}
