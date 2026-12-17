//! Looking at something outside the program now and then (a folder's files,
//! whether the export folders are still there) without waking the window:
//! a background thread looks, and the window is repainted only when the
//! answer changed.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use eframe::egui;
use framecut_core::process::lock;

struct State<I, O> {
    input: I,
    /// Counts the inputs, so an answer about an old one is dropped.
    generation: u64,
    /// The answer the window has.
    known: O,
    /// A new answer the window has not taken yet.
    fresh: Option<O>,
}

pub struct Watch<I, O> {
    state: Arc<Mutex<State<I, O>>>,
}

impl<I, O> Watch<I, O>
where
    I: Clone + Send + 'static,
    O: Clone + PartialEq + Send + 'static,
{
    /// Looks with `look` every `every`, from now until this is dropped.
    /// `known`: the answer the window has for `input`.
    pub fn new(
        ctx: &egui::Context,
        every: Duration,
        input: I,
        known: O,
        look: impl Fn(&I) -> O + Send + 'static,
    ) -> Self {
        let state = Arc::new(Mutex::new(State {
            input,
            generation: 0,
            known,
            fresh: None,
        }));
        let weak: Weak<Mutex<State<I, O>>> = Arc::downgrade(&state);
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(every);
                    let Some(state) = weak.upgrade() else { break };
                    let (input, generation) = {
                        let s = lock(&state);
                        (s.input.clone(), s.generation)
                    };
                    let answer = look(&input);
                    let mut s = lock(&state);
                    if s.generation == generation && s.known != answer {
                        s.known = answer.clone();
                        s.fresh = Some(answer);
                        ctx.request_repaint();
                    }
                }
            });
        Self { state }
    }

    /// From now on looks at `input`, for which the window has `known`.
    pub fn set(&self, input: I, known: O) {
        let mut s = lock(&self.state);
        s.input = input;
        s.generation += 1;
        s.known = known;
        s.fresh = None;
    }

    /// An answer that differs from what the window has, once.
    pub fn take(&self) -> Option<O> {
        lock(&self.state).fresh.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn wait_for<O>(watch: &Watch<u32, O>) -> Option<O>
    where
        O: Clone + PartialEq + Send + 'static,
    {
        for _ in 0..200 {
            if let Some(o) = watch.take() {
                return Some(o);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn only_a_change_is_told_and_an_old_input_is_dropped() {
        let ctx = egui::Context::default();
        let outside = Arc::new(AtomicU32::new(1));
        let seen = outside.clone();
        let watch = Watch::new(&ctx, Duration::from_millis(5), 10, 11, move |i| {
            i + seen.load(Ordering::SeqCst)
        });
        // The window already has 11: nothing to tell.
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(watch.take(), None);
        outside.store(2, Ordering::SeqCst);
        assert_eq!(wait_for(&watch), Some(12));
        // Told once.
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(watch.take(), None);
        // A new input: answers are about it.
        watch.set(20, 22);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(watch.take(), None);
        outside.store(3, Ordering::SeqCst);
        assert_eq!(wait_for(&watch), Some(23));
    }
}
