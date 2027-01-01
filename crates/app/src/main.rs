// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anim;
mod app;
mod bench;
mod browser;
mod colorpick;
mod crash;
mod hwdecode;
mod icons;
mod jobs;
mod keys;
mod listthumbs;
mod media;
mod perf;
mod player;
mod probecache;
mod taskbar;
mod theme;
mod timeline;
mod trace;
mod watch;
mod widgets;
mod winframe;
mod winicon;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};

use eframe::egui;
use framecut_core::config::{self, Config};
use framecut_core::i18n::{self, t};
use framecut_core::instance::{self, Command, Role};
use framecut_core::selfupdate;
use framecut_core::shellmenu;
use framecut_core::tr;

use crate::trace::trace;

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Launch {
    Run(Command),
    Bench(PathBuf),
    /// For an installer: add or remove the Explorer menu, then exit.
    Register,
    /// «Произошла ошибка» with the report in this file (see `crash`).
    CrashReport(PathBuf),
    Unregister,
}

/// The command line's help, in the interface's language.
fn usage() -> &'static str {
    t("cli.usage")
}

fn parse(args: Vec<OsString>) -> Result<Launch, String> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Launch::Run(Command::Focus));
    };
    let rest =
        |args: std::vec::IntoIter<OsString>| -> Vec<PathBuf> { args.map(PathBuf::from).collect() };
    let need_files = |files: Vec<PathBuf>| {
        if files.is_empty() {
            Err(format!("{}\n{}", t("cli.no_files"), usage()))
        } else {
            Ok(files)
        }
    };
    match first.to_str() {
        Some("--open") => Ok(Launch::Run(Command::Open(need_files(rest(args))?))),
        Some("--quick") => Ok(Launch::Run(Command::Quick(need_files(rest(args))?))),
        Some("--remux") => Ok(Launch::Run(Command::Remux(need_files(rest(args))?))),
        Some("--compress") => {
            let limit_mb = args
                .next()
                .and_then(|a| a.to_str().map(|s| s.replace(',', ".")))
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|mb| mb.is_finite() && *mb >= 0.1)
                .ok_or_else(|| format!("{}\n{}", t("cli.need_size"), usage()))?;
            Ok(Launch::Run(Command::Compress {
                limit_mb,
                paths: need_files(rest(args))?,
            }))
        }
        Some("--register-shell") => Ok(Launch::Register),
        Some(crash::CRASH_FLAG) => args
            .next()
            .map(|p| Launch::CrashReport(PathBuf::from(p)))
            .ok_or_else(|| usage().to_string()),
        Some("--unregister-shell") => Ok(Launch::Unregister),
        Some("--bench-latency") => args
            .next()
            .map(|p| Launch::Bench(PathBuf::from(p)))
            .ok_or_else(|| format!("{}\n{}", t("cli.need_video"), usage())),
        Some("--help" | "-h" | "/?") => Err(usage().into()),
        Some(flag) if flag.starts_with("--") => {
            Err(format!("{}\n{}", tr!("cli.unknown", flag = flag), usage()))
        }
        // A plain file, as from "Open with" or a drop onto the program's icon.
        _ => {
            let mut files = vec![PathBuf::from(first)];
            files.extend(rest(args));
            Ok(Launch::Run(Command::Open(files)))
        }
    }
}

/// The argument of a start after an update (or after putting the previous
/// version back), taken off the command line.
fn take_update_arg(args: &mut Vec<OsString>) -> Option<&'static str> {
    let found = [selfupdate::CLEANUP_ARG, selfupdate::FAILED_ARG]
        .into_iter()
        .find(|flag| args.first().and_then(|a| a.to_str()) == Some(flag))?;
    args.remove(0);
    Some(found)
}

#[derive(Debug, PartialEq, Eq)]
enum AfterStart {
    Run,
    /// The previous version was put back and started: this one leaves.
    Exit,
}

/// What an update left for this start: the launch counted (a version that
/// never got going is replaced by the previous one), files that waited put
/// in place, the old ones and temporary folders taken away.
fn update_start(after: Option<&'static str>) -> AfterStart {
    let (Some(data), Ok(exe)) = (config::app_dir(), std::env::current_exe()) else {
        return AfterStart::Run;
    };
    let (Some(dir), Some(name)) = (exe.parent().map(PathBuf::from), exe.file_name()) else {
        return AfterStart::Run;
    };
    let name = name.to_string_lossy().into_owned();
    if after == Some(selfupdate::FAILED_ARG) {
        selfupdate::remove_pending(&data);
        app::updater::set_start_notice(t("update.restored").into());
    }
    match selfupdate::on_start(&data, &dir, env!("CARGO_PKG_VERSION")) {
        selfupdate::Start::Normal => {}
        selfupdate::Start::Restore => match selfupdate::restore_previous(&dir, &name) {
            Ok(()) => {
                let restored = dir.join(&name);
                match std::process::Command::new(&restored)
                    .arg(selfupdate::FAILED_ARG)
                    .spawn()
                {
                    Ok(_) => return AfterStart::Exit,
                    Err(e) => {
                        framecut_core::applog::warn(format_args!(
                            "updater: {} did not start: {e}",
                            restored.display()
                        ));
                        app::updater::set_start_notice(t("update.restored_restart").into());
                    }
                }
            }
            Err(e) => {
                framecut_core::applog::warn(format_args!("updater: could not put back: {e}"));
                app::updater::set_start_notice(t("update.cannot_restore").into());
            }
        },
        selfupdate::Start::CannotRestore => {
            app::updater::set_start_notice(t("update.cannot_restore").into());
        }
    }
    let temp = std::env::temp_dir();
    let _ = std::thread::Builder::new()
        .name("update cleanup".into())
        .spawn(move || {
            if after.is_some() {
                selfupdate::cleanup(&dir, &temp);
            } else {
                selfupdate::cleanup_temp(&temp);
            }
        });
    AfterStart::Run
}

/// How the window starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The editor.
    Full,
    /// One file, a small window, "save" and done.
    Compact,
    /// Only the list of files being compressed.
    Jobs,
}

pub fn mode_for(command: &Command) -> Mode {
    match command {
        Command::Quick(_) => Mode::Compact,
        Command::Compress { .. } | Command::Remux(_) => Mode::Jobs,
        Command::Focus | Command::Open(_) => Mode::Full,
    }
}

pub const JOBS_SIZE: [f32; 2] = [460.0, 230.0];

/// The program's name: the window's title, alone or before an open dialog's.
pub const APP_NAME: &str = "FrameCut";

/// The disk cache. The tests have an empty one of their own: hundreds of them
/// at once went through all of this computer's, and wrote into it.
fn cache_root() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join("framecut-test-cache"));
    }
    config::cache_root()
}

fn main() -> eframe::Result {
    trace::init();
    trace!("main: started");
    crate::perf::init();
    // The journal first: everything after it may need to write there.
    if let Some(dir) = framecut_core::applog::dir() {
        framecut_core::applog::init(&dir);
    }
    crash::install();
    framecut_core::applog::info(format_args!(
        "FrameCut {} started, {}",
        env!("CARGO_PKG_VERSION"),
        framecut_core::report::windows_version()
    ));
    // The program used to be QuickCut: its settings are taken over once.
    let migrated = match config::migrate_old_settings() {
        Ok(config::Migration::Copied(from)) => {
            trace!("main: settings copied from {}", from.display());
            true
        }
        Ok(config::Migration::NotNeeded) => false,
        Err(e) => {
            trace!("main: settings were not taken over: {e}");
            false
        }
    };
    let config_path = config::default_path();
    let first_start = config_path.as_ref().is_some_and(|p| !p.exists());
    let mut config = config_path
        .as_ref()
        .map(|p| Config::load(p))
        .unwrap_or_default();
    // The performance log as the settings say, from the start: the steps
    // before the window are in it too.
    crate::perf::set_enabled(config.perf_log);
    crate::perf::log("startup: process_start at 0 ms");
    crate::perf::log(format_args!(
        "startup: settings_loaded at {:.0} ms",
        crate::perf::since_start() * 1000.0
    ));
    // The language: the saved one; the first start (or a deleted settings
    // file) takes the system's and saves it at once.
    let (lang, decided) = config.settle_language(i18n::detect);
    i18n::set(lang);
    if decided {
        trace!(
            "main: language {lang:?} from the system ({:?})",
            i18n::system_language()
        );
        // The very first start follows Windows: «Показывать анимацию в Windows»
        // off, the transitions start off too. The setting can be turned on later.
        if first_start && !anim::system_allows() {
            config.animations = false;
        }
        if let Some(path) = &config_path {
            let _ = config.save(path);
        }
    }
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let after_update = take_update_arg(&mut args);
    let launch = match parse(args) {
        Ok(l) => l,
        Err(message) => {
            // Release builds have no console: run as `framecut.exe --help | Out-Host`.
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let command = match launch {
        // Before the single-instance check: the program that crashed may
        // still be going away.
        Launch::CrashReport(path) => return crash::show(path, &config),
        Launch::Bench(path) => {
            if let Err(e) = bench::run(&path) {
                eprintln!("{}", tr!("cli.error", error = format!("{e:#}")));
                std::process::exit(1);
            }
            return Ok(());
        }
        Launch::Register | Launch::Unregister => {
            let result =
                match launch {
                    Launch::Register => std::env::current_exe()
                        .map_err(|e| e.to_string())
                        .and_then(|exe| {
                            shellmenu::register(
                                shellmenu::CLASSES,
                                &exe,
                                &config::menu_sizes(&config),
                            )
                        }),
                    _ => shellmenu::unregister(shellmenu::CLASSES),
                };
            if let Err(e) = result {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return Ok(());
        }
        Launch::Run(command) => command,
    };

    // One program per session: a later launch hands its files over and leaves
    // before it creates a window.
    let name = instance::default_name();
    let mut guard = None;
    if after_update.is_some() {
        // Started by the version before, which is closing: its place is
        // waited for, not handed over to.
        for _ in 0..50 {
            if let Role::First(g) = instance::claim(&name) {
                guard = Some(g);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    if guard.is_none() {
        for _ in 0..3 {
            match instance::claim(&name) {
                Role::First(g) => {
                    guard = Some(g);
                    break;
                }
                Role::Later => match instance::send(&name, &command, instance::SEND_PATIENCE) {
                    Ok(()) => {
                        trace!("main: handed over to the running copy");
                        return Ok(());
                    }
                    // The other copy was just closing: try to be the first.
                    Err(_) => continue,
                },
            }
        }
    }
    // Only the one running copy looks at the update: a second launch in the
    // first seconds must not count as a failed start.
    if guard.is_some() && update_start(after_update) == AfterStart::Exit {
        return Ok(());
    }
    let (tx, inbox) = mpsc::channel();
    let ctx_slot: Arc<OnceLock<egui::Context>> = Arc::default();
    if guard.is_some() {
        let slot = ctx_slot.clone();
        let _ = instance::serve(&name, move |c| {
            trace!("main: command from another launch: {c:?}");
            let _ = tx.send(c);
            if let Some(ctx) = slot.get() {
                ctx.request_repaint();
            }
        });
    }

    let mode = mode_for(&command);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_drag_and_drop(true);
    // On Windows the window takes its icons from the program's icon resource
    // (winicon.rs), at the sizes drawn for them. An empty icon here keeps eframe
    // from putting a scaled-down picture over them: it would also look for the
    // window with GetActiveWindow, which may be another program's.
    #[cfg(windows)]
    {
        viewport = viewport.with_icon(Arc::new(egui::IconData::default()));
    }
    #[cfg(not(windows))]
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../assets/icon2/framecut-bw-dark.png"
    )) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    // Where the window was last, if it still shows on a monitor; else
    // centred on the primary one.
    let saved = match mode {
        Mode::Full => config.window_full,
        Mode::Compact => config.window_compact,
        Mode::Jobs => None,
    };
    let place = saved.map(|p| match winframe::screens() {
        (screens, Some(primary)) => framecut_core::config::restore_place(p, &screens, primary),
        _ => p,
    });
    let viewport = match mode {
        // Maximized the first time: 1080p screens at 125-150 % scaling have
        // little height. Later as it was left.
        Mode::Full => viewport
            .with_maximized(place.is_none())
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size(app::FULL_MIN),
        Mode::Compact => viewport
            .with_inner_size(config.compact_size)
            .with_min_inner_size(app::COMPACT_MIN),
        Mode::Jobs => viewport
            .with_title(if matches!(command, Command::Remux(_)) {
                t("jobs.window_title_remux")
            } else {
                t("jobs.window_title")
            })
            .with_inner_size(JOBS_SIZE)
            .with_min_inner_size([360.0, 160.0]),
    };
    // OpenGL starts about 0.3 s sooner than wgpu here, which matters for a
    // window opened from the Explorer menu. Should OpenGL fail, wgpu takes over.
    let first = match std::env::var("FRAMECUT_RENDERER").as_deref() {
        Ok("wgpu") => eframe::Renderer::Wgpu,
        _ => eframe::Renderer::Glow,
    };
    let payload = std::rc::Rc::new(std::cell::RefCell::new(Some((config, command, inbox))));
    let mut result = Ok(());
    for renderer in [first, eframe::Renderer::Wgpu] {
        let options = eframe::NativeOptions {
            viewport: viewport.clone(),
            centered: mode != Mode::Full && place.is_none(),
            renderer,
            ..Default::default()
        };
        trace!("main: creating the window ({mode:?}, {renderer:?})");
        let (given, slot) = (payload.clone(), ctx_slot.clone());
        result = eframe::run_native(
            "FrameCut",
            options,
            Box::new(move |cc| {
                let _ = slot.set(cc.egui_ctx.clone());
                winicon::apply(cc);
                winframe::apply(cc);
                if let Some(place) = place {
                    // The compact window keeps its own size setting.
                    winframe::put(cc, place, mode == Mode::Full);
                }
                let (config, command, inbox) = given
                    .borrow_mut()
                    .take()
                    .ok_or("the window was already made")?;
                Ok(Box::new(app::App::new(
                    cc, config, mode, command, inbox, migrated,
                )))
            }),
        );
        // Retry only when the window never got as far as the program.
        if result.is_ok() || payload.borrow().is_none() || renderer == eframe::Renderer::Wgpu {
            break;
        }
    }
    drop(guard);
    if let Err(e) = &result {
        framecut_core::applog::error(format_args!("the window could not be made: {e}"));
    }
    framecut_core::applog::info("FrameCut closed");
    framecut_core::applog::flush(std::time::Duration::from_secs(2));
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn command_lines_from_the_explorer_menu() {
        assert_eq!(parse(args(&[])), Ok(Launch::Run(Command::Focus)));
        assert_eq!(
            parse(args(&["--quick", r"D:\Видео с пробелом\клип.mp4"])),
            Ok(Launch::Run(Command::Quick(vec![PathBuf::from(
                r"D:\Видео с пробелом\клип.mp4"
            )])))
        );
        assert_eq!(
            parse(args(&["--compress", "7,5", "a.mkv", "b.mov"])),
            Ok(Launch::Run(Command::Compress {
                limit_mb: 7.5,
                paths: vec![PathBuf::from("a.mkv"), PathBuf::from("b.mov")]
            }))
        );
        assert_eq!(
            parse(args(&["клип.mp4"])),
            Ok(Launch::Run(Command::Open(vec![PathBuf::from("клип.mp4")])))
        );
        assert_eq!(parse(args(&["--register-shell"])), Ok(Launch::Register));
        // After an update: the flag is taken off, the rest is a plain start.
        let mut after = args(&["--cleanup-old"]);
        assert_eq!(take_update_arg(&mut after), Some(selfupdate::CLEANUP_ARG));
        assert_eq!(parse(after), Ok(Launch::Run(Command::Focus)));
        let mut failed = args(&["--update-failed"]);
        assert_eq!(take_update_arg(&mut failed), Some(selfupdate::FAILED_ARG));
        let mut file = args(&["clip.mp4"]);
        assert_eq!(take_update_arg(&mut file), None);
        assert_eq!(file.len(), 1);
        assert_eq!(
            parse(args(&["--remux", r"D:\Видео\клип.mkv"])),
            Ok(Launch::Run(Command::Remux(vec![PathBuf::from(
                r"D:\Видео\клип.mkv"
            )])))
        );
        assert!(parse(args(&["--remux"])).is_err());
        assert_eq!(mode_for(&Command::Remux(vec![])), Mode::Jobs);
        assert!(parse(args(&["--compress", "много", "a.mp4"])).is_err());
        assert!(parse(args(&["--quick"])).is_err());
        assert!(parse(args(&["--что-то"])).is_err());
        assert_eq!(
            parse(args(&[
                crash::CRASH_FLAG,
                r"C:\Users\x\AppData\Roaming\FrameCut\logs\crash-1.txt"
            ])),
            Ok(Launch::CrashReport(PathBuf::from(
                r"C:\Users\x\AppData\Roaming\FrameCut\logs\crash-1.txt"
            )))
        );
        assert!(parse(args(&[crash::CRASH_FLAG])).is_err());
        assert_eq!(mode_for(&Command::Quick(vec![])), Mode::Compact);
    }
}
