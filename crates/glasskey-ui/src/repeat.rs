//! Press-and-hold auto-repeat state machine and cancelable timer subscription
//! for editing and navigation keys (`Backspace`, `Delete`, `Space`, arrows).

use std::{
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

use futures_channel::mpsc::{UnboundedReceiver, unbounded};
use futures_util::Stream;
use glasskey_core::{
    KeyDef, KeyKind, Layer,
    keymap::{
        KEY_BACKSPACE, KEY_DELETE, KEY_DOWN, KEY_LEFT, KEY_RIGHT, KEY_SPACE, KEY_UP,
    },
};

use crate::message::Message;

/// Delay before the first repeated keystroke after press.
pub const INITIAL_DELAY: Duration = Duration::from_millis(380);
/// Interval between subsequent repeated keystrokes while held.
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(55);

/// Identifies which pointer or touch finger initiated a key press so multi-touch
/// taps on other keys do not cancel an active hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerSource {
    Mouse,
    Touch(u64),
}

/// Snapshot of the currently repeating key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveRepeat {
    pub generation: u64,
    pub layer: Layer,
    pub row: usize,
    pub col: usize,
    pub source: PointerSource,
    pub next_fire: Instant,
}

/// Returns `true` for keys that support press-and-hold auto-repeat.
pub fn is_repeatable(key: &KeyDef) -> bool {
    matches!(
        key.kind,
        KeyKind::Key(
            KEY_BACKSPACE
                | KEY_DELETE
                | KEY_SPACE
                | KEY_LEFT
                | KEY_RIGHT
                | KEY_UP
                | KEY_DOWN
        )
    )
}

/// Pure auto-repeat state machine independent of the UI toolkit.
#[derive(Debug, Default)]
pub struct RepeatState {
    active: Option<ActiveRepeat>,
    next_generation: u64,
}

impl RepeatState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts repeating `(row, col)` on `layer` from `source`, returning a new generation token.
    pub fn start(
        &mut self,
        layer: Layer,
        row: usize,
        col: usize,
        source: PointerSource,
        now: Instant,
    ) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.active = Some(ActiveRepeat {
            generation,
            layer,
            row,
            col,
            source,
            next_fire: now + INITIAL_DELAY,
        });
        generation
    }

    /// Stops any active repeat immediately. Returns `true` if a repeat was active.
    pub fn stop(&mut self) -> bool {
        self.active.take().is_some()
    }

    /// Stops repeat only if it was started by `source`. Returns `true` if stopped.
    pub fn stop_for_source(&mut self, source: PointerSource) -> bool {
        if self.active.is_some_and(|a| a.source == source) {
            self.active = None;
            true
        } else {
            false
        }
    }

    pub fn active(&self) -> Option<ActiveRepeat> {
        self.active
    }

    #[cfg(test)]
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Validates a timer tick for `generation` at `now`.
    ///
    /// Returns `Some((layer, row, col))` and schedules the next fire at `now + REPEAT_INTERVAL`
    /// when `generation` matches the active hold and its deadline has elapsed.
    pub fn poll(&mut self, generation: u64, now: Instant) -> Option<(Layer, usize, usize)> {
        let active = self.active.as_mut()?;
        if active.generation != generation || now < active.next_fire {
            return None;
        }
        active.next_fire = now + REPEAT_INTERVAL;
        Some((active.layer, active.row, active.col))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RepeatSpec {
    generation: u64,
    first_fire: Instant,
}

/// Returns an idle subscription when no key is held, or a cancelable timer
/// subscription keyed by the active repeat generation.
pub fn subscription(active: Option<ActiveRepeat>) -> iced::Subscription<Message> {
    let Some(active) = active else {
        return iced::Subscription::none();
    };
    let spec = RepeatSpec {
        generation: active.generation,
        first_fire: active.next_fire,
    };
    iced::Subscription::run_with(spec, repeat_stream)
}

struct TimerCancel {
    state: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for TimerCancel {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut cancelled) = lock.lock() {
            *cancelled = true;
            cvar.notify_all();
        }
    }
}

struct RepeatStream {
    rx: UnboundedReceiver<u64>,
    _cancel: TimerCancel,
}

impl Stream for RepeatStream {
    type Item = Message;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx)
            .poll_next(cx)
            .map(|opt| opt.map(Message::RepeatTick))
    }
}

fn repeat_stream(spec: &RepeatSpec) -> RepeatStream {
    let generation = spec.generation;
    let first_fire = spec.first_fire;
    let (tx, rx) = unbounded();
    let cancel_state = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_cancel = cancel_state.clone();

    let _ = thread::Builder::new()
        .name("glasskey-repeat".to_owned())
        .spawn(move || {
            let mut deadline = first_fire;
            let (lock, cvar) = &*worker_cancel;
            loop {
                {
                    let Ok(mut cancelled) = lock.lock() else {
                        return;
                    };
                    loop {
                        if *cancelled {
                            return;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let wait = deadline.saturating_duration_since(now);
                        let (guard, _) = match cvar.wait_timeout(cancelled, wait) {
                            Ok(res) => res,
                            Err(_) => return,
                        };
                        cancelled = guard;
                    }
                }
                if tx.unbounded_send(generation).is_err() {
                    return;
                }
                deadline = Instant::now() + REPEAT_INTERVAL;
            }
        });

    RepeatStream {
        rx,
        _cancel: TimerCancel {
            state: cancel_state,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasskey_core::layout::rows;

    fn find_key(layer: Layer, id: &str) -> (usize, usize, &'static KeyDef) {
        for (r, row) in rows(layer).iter().enumerate() {
            for (c, key) in row.iter().enumerate() {
                if key.id == id {
                    return (r, c, key);
                }
            }
        }
        panic!("key '{id}' not found in {layer:?}");
    }

    #[test]
    fn repeatable_keys_match_exact_set_across_both_layers() {
        for (layer, id) in [
            (Layer::Main, "backspace"),
            (Layer::Main, "space"),
            (Layer::Main, "left"),
            (Layer::Main, "right"),
            (Layer::Main, "up"),
            (Layer::Main, "down"),
            (Layer::SymFn, "sym_backspace"),
            (Layer::SymFn, "del"),
            (Layer::SymFn, "sym_space"),
            (Layer::SymFn, "sym_left"),
            (Layer::SymFn, "sym_right"),
            (Layer::SymFn, "sym_up"),
            (Layer::SymFn, "sym_down"),
        ] {
            let (_, _, key) = find_key(layer, id);
            assert!(is_repeatable(key), "{layer:?}/{id} should be repeatable");
        }

        for (layer, id) in [
            (Layer::Main, "a"),
            (Layer::Main, "enter"),
            (Layer::Main, "tab"),
            (Layer::Main, "shift_l"),
            (Layer::Main, "capslock"),
            (Layer::Main, "sym"),
            (Layer::Main, "esc"),
            (Layer::SymFn, "copy"),
            (Layer::SymFn, "abc"),
            (Layer::SymFn, "f1"),
        ] {
            let (_, _, key) = find_key(layer, id);
            assert!(!is_repeatable(key), "{layer:?}/{id} must not repeat");
        }
    }

    #[test]
    fn timing_uses_380ms_initial_delay_and_55ms_interval() {
        assert_eq!(INITIAL_DELAY, Duration::from_millis(380));
        assert_eq!(REPEAT_INTERVAL, Duration::from_millis(55));

        let mut state = RepeatState::new();
        let t0 = Instant::now();
        let token = state.start(Layer::Main, 0, 13, PointerSource::Touch(7), t0);
        assert!(state.is_active());

        // Too early before initial delay.
        assert_eq!(state.poll(token, t0 + Duration::from_millis(379)), None);

        // First repeat fires at exactly 380 ms.
        let t1 = t0 + Duration::from_millis(380);
        assert_eq!(state.poll(token, t1), Some((Layer::Main, 0, 13)));

        // Too early before repeat interval.
        assert_eq!(state.poll(token, t1 + Duration::from_millis(54)), None);

        // Next repeat fires at +55 ms.
        let t2 = t1 + Duration::from_millis(55);
        assert_eq!(state.poll(token, t2), Some((Layer::Main, 0, 13)));

        // A delayed tick emits once and resets next_fire to now + 55 ms (no burst catch-up).
        let t3 = t2 + Duration::from_millis(300);
        assert_eq!(state.poll(token, t3), Some((Layer::Main, 0, 13)));
        assert_eq!(state.poll(token, t3 + Duration::from_millis(1)), None);
        assert_eq!(
            state.poll(token, t3 + Duration::from_millis(55)),
            Some((Layer::Main, 0, 13))
        );
    }

    #[test]
    fn stale_generations_and_other_pointers_are_handled_safely() {
        let mut state = RepeatState::new();
        let t0 = Instant::now();

        let gen1 = state.start(Layer::Main, 0, 13, PointerSource::Touch(1), t0);
        // Releasing a different finger or mouse does not cancel finger 1's hold.
        assert!(!state.stop_for_source(PointerSource::Touch(2)));
        assert!(!state.stop_for_source(PointerSource::Mouse));
        assert!(state.is_active());

        // Starting a new hold bumps the generation and invalidates gen1.
        let gen2 = state.start(Layer::SymFn, 0, 13, PointerSource::Mouse, t0);
        assert_ne!(gen1, gen2);
        assert_eq!(state.poll(gen1, t0 + Duration::from_secs(1)), None);
        assert_eq!(
            state.poll(gen2, t0 + INITIAL_DELAY),
            Some((Layer::SymFn, 0, 13))
        );

        // Matching release stops repeat immediately.
        assert!(state.stop_for_source(PointerSource::Mouse));
        assert!(!state.is_active());
        assert_eq!(state.poll(gen2, t0 + Duration::from_secs(2)), None);

        // Unconditional stop handles window close / unfocus cleanly.
        let _gen3 = state.start(Layer::Main, 4, 4, PointerSource::Touch(9), t0);
        assert!(state.stop());
        assert!(!state.stop());
        assert!(!state.is_active());
    }
}
