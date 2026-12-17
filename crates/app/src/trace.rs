//! Timing trace for playback: `FRAMECUT_TRACE=1` prints every step with the
//! milliseconds since the program started. Off by default and then free.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);

fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

pub fn init() {
    origin();
    if std::env::var_os("FRAMECUT_TRACE").is_some_and(|v| v != "0") {
        enable();
    }
}

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn log(what: std::fmt::Arguments) {
    if on() {
        eprintln!(
            "[{:>9.3} ms] {what}",
            origin().elapsed().as_secs_f64() * 1000.0
        );
    }
}

macro_rules! trace {
    ($($arg:tt)*) => {
        if $crate::trace::on() {
            $crate::trace::log(format_args!($($arg)*));
        }
    };
}
pub(crate) use trace;
