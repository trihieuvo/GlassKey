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

use crate::{gamepad::Direction, message::Message};

/// Delay before the first repeated keystroke after press.
pub const INITIAL_DELAY: Duration = Duration::from_millis(380);
/// Interval between subsequent repeated keystrokes while held.
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(55);
/// Delay before the first repeated gamepad navigation step.
pub const NAV_INITIAL_DELAY: Duration = Duration::from_millis(320);
/// Interval between subsequent repeated gamepad navigation steps while held.
pub const NAV_REPEAT_INTERVAL: Duration = Duration::from_millis(95);

/// Identifies which pointer or touch finger initiated a key press so multi-touch
/// taps on other keys do not cancel an active hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerSource {
    Mouse,
    Touch(u64),
}

/// Identifies what initiated an auto-repeat hold so releases only cancel their own hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeatSource {
    Pointer(PointerSource),
    PadAccept,
    PadDirect(u16),
    PadNav(Direction),
}

/// Action emitted on each repeat timer tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatTarget {
    /// Activates `(row, col)` on `layer` (touch/mouse or gamepad `A`).
    GridKey {
        layer: Layer,
        row: usize,
        col: usize,
    },
    /// Emits a direct evdev keycode with active sticky modifiers (gamepad `X`/`Y`).
    DirectKey(u16),
    /// Moves the gamepad focus cursor one step in `Direction`.
    Nav(Direction),
}

/// Snapshot of the currently repeating action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveRepeat {
    pub generation: u64,
    pub target: RepeatTarget,
    pub source: RepeatSource,
    pub interval: Duration,
    pub initial_fire: Instant,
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

    /// Starts repeating `(row, col)` on `layer` from a pointer/touch `source`.
    pub fn start(
        &mut self,
        layer: Layer,
        row: usize,
        col: usize,
        source: PointerSource,
        now: Instant,
    ) -> u64 {
        self.start_target(
            RepeatTarget::GridKey { layer, row, col },
            RepeatSource::Pointer(source),
            INITIAL_DELAY,
            REPEAT_INTERVAL,
            now,
        )
    }

    /// Starts repeating the focused key `(row, col)` on `layer` from gamepad `A`.
    pub fn start_pad_key(&mut self, layer: Layer, row: usize, col: usize, now: Instant) -> u64 {
        self.start_target(
            RepeatTarget::GridKey { layer, row, col },
            RepeatSource::PadAccept,
            INITIAL_DELAY,
            REPEAT_INTERVAL,
            now,
        )
    }

    /// Starts repeating a direct evdev keycode (e.g., Backspace `X` or Space `Y`).
    pub fn start_direct_key(&mut self, code: u16, now: Instant) -> u64 {
        self.start_target(
            RepeatTarget::DirectKey(code),
            RepeatSource::PadDirect(code),
            INITIAL_DELAY,
            REPEAT_INTERVAL,
            now,
        )
    }

    /// Starts repeating gamepad focus navigation (`320 ms` delay, `95 ms` interval).
    pub fn start_nav(&mut self, dir: Direction, now: Instant) -> u64 {
        self.start_target(
            RepeatTarget::Nav(dir),
            RepeatSource::PadNav(dir),
            NAV_INITIAL_DELAY,
            NAV_REPEAT_INTERVAL,
            now,
        )
    }

    fn start_target(
        &mut self,
        target: RepeatTarget,
        source: RepeatSource,
        initial_delay: Duration,
        interval: Duration,
        now: Instant,
    ) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        let first_fire = now + initial_delay;
        self.active = Some(ActiveRepeat {
            generation,
            target,
            source,
            interval,
            initial_fire: first_fire,
            next_fire: first_fire,
        });
        generation
    }

    /// Stops any active repeat immediately. Returns `true` if a repeat was active.
    pub fn stop(&mut self) -> bool {
        self.active.take().is_some()
    }

    /// Stops repeat only if it was started by pointer/touch `source`. Returns `true` if stopped.
    pub fn stop_for_source(&mut self, source: PointerSource) -> bool {
        self.stop_for_repeat_source(RepeatSource::Pointer(source))
    }

    /// Stops repeat only if it was started by `source`. Returns `true` if stopped.
    pub fn stop_for_repeat_source(&mut self, source: RepeatSource) -> bool {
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
    /// Returns `Some(target)` and schedules the next fire at `now + active.interval`
    /// when `generation` matches the active hold and its deadline has elapsed.
    pub fn poll(&mut self, generation: u64, now: Instant) -> Option<RepeatTarget> {
        let active = self.active.as_mut()?;
        if active.generation != generation || now < active.next_fire {
            return None;
        }
        active.next_fire = now + active.interval;
        Some(active.target)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RepeatSpec {
    generation: u64,
    initial_fire: Instant,
    interval: Duration,
}

fn spec_for(active: ActiveRepeat) -> RepeatSpec {
    RepeatSpec {
        generation: active.generation,
        initial_fire: active.initial_fire,
        interval: active.interval,
    }
}

/// Returns an idle subscription when no key is held, or a cancelable timer
/// subscription keyed by the active repeat generation.
pub fn subscription(active: Option<ActiveRepeat>) -> iced::Subscription<Message> {
    let Some(active) = active else {
        return iced::Subscription::none();
    };
    let spec = spec_for(active);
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
    let first_fire = spec.initial_fire;
    let interval = spec.interval;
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
                deadline = Instant::now() + interval;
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

        let expected = RepeatTarget::GridKey {
            layer: Layer::Main,
            row: 0,
            col: 13,
        };

        // Too early before initial delay.
        assert_eq!(state.poll(token, t0 + Duration::from_millis(379)), None);

        // First repeat fires at exactly 380 ms.
        let t1 = t0 + Duration::from_millis(380);
        assert_eq!(state.poll(token, t1), Some(expected));

        // Too early before repeat interval.
        assert_eq!(state.poll(token, t1 + Duration::from_millis(54)), None);

        // Next repeat fires at +55 ms.
        let t2 = t1 + Duration::from_millis(55);
        assert_eq!(state.poll(token, t2), Some(expected));

        // A delayed tick emits once and resets next_fire to now + 55 ms (no burst catch-up).
        let t3 = t2 + Duration::from_millis(300);
        assert_eq!(state.poll(token, t3), Some(expected));
        assert_eq!(state.poll(token, t3 + Duration::from_millis(1)), None);
        assert_eq!(state.poll(token, t3 + Duration::from_millis(55)), Some(expected));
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
            Some(RepeatTarget::GridKey {
                layer: Layer::SymFn,
                row: 0,
                col: 13,
            })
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

    #[test]
    fn gamepad_nav_direct_and_focused_key_repeats() {
        assert_eq!(NAV_INITIAL_DELAY, Duration::from_millis(320));
        assert_eq!(NAV_REPEAT_INTERVAL, Duration::from_millis(95));

        let mut state = RepeatState::new();
        let t0 = Instant::now();

        // Gamepad navigation uses 320 ms / 95 ms.
        let nav_gen = state.start_nav(Direction::Right, t0);
        assert_eq!(state.poll(nav_gen, t0 + Duration::from_millis(319)), None);
        let t1 = t0 + Duration::from_millis(320);
        assert_eq!(state.poll(nav_gen, t1), Some(RepeatTarget::Nav(Direction::Right)));
        assert_eq!(state.poll(nav_gen, t1 + Duration::from_millis(94)), None);
        assert_eq!(
            state.poll(nav_gen, t1 + Duration::from_millis(95)),
            Some(RepeatTarget::Nav(Direction::Right))
        );
        // Releasing a different direction does not stop Right.
        assert!(!state.stop_for_repeat_source(RepeatSource::PadNav(Direction::Left)));
        assert!(state.stop_for_repeat_source(RepeatSource::PadNav(Direction::Right)));
        assert!(!state.is_active());

        // Direct Backspace uses 380 ms / 55 ms.
        let bs_gen = state.start_direct_key(KEY_BACKSPACE, t0);
        assert_eq!(state.poll(bs_gen, t0 + Duration::from_millis(379)), None);
        assert_eq!(
            state.poll(bs_gen, t0 + Duration::from_millis(380)),
            Some(RepeatTarget::DirectKey(KEY_BACKSPACE))
        );
        assert_eq!(
            state.poll(bs_gen, t0 + Duration::from_millis(435)),
            Some(RepeatTarget::DirectKey(KEY_BACKSPACE))
        );
        assert!(state.stop_for_repeat_source(RepeatSource::PadDirect(KEY_BACKSPACE)));
        assert!(!state.is_active());

        // Direct Space stops only on Space release.
        let sp_gen = state.start_direct_key(KEY_SPACE, t0);
        assert!(!state.stop_for_repeat_source(RepeatSource::PadDirect(KEY_BACKSPACE)));
        assert_eq!(
            state.poll(sp_gen, t0 + INITIAL_DELAY),
            Some(RepeatTarget::DirectKey(KEY_SPACE))
        );
        assert!(state.stop_for_repeat_source(RepeatSource::PadDirect(KEY_SPACE)));

        // Gamepad focused key (A).
        let pad_a_gen = state.start_pad_key(Layer::Main, 4, 4, t0);
        assert_eq!(
            state.poll(pad_a_gen, t0 + INITIAL_DELAY),
            Some(RepeatTarget::GridKey {
                layer: Layer::Main,
                row: 4,
                col: 4,
            })
        );
        assert!(state.stop_for_repeat_source(RepeatSource::PadAccept));
        assert!(!state.is_active());
    }

    #[test]
    fn repeat_spec_stays_constant_across_poll_ticks() {
        let mut state = RepeatState::new();
        let t0 = Instant::now();
        let gen1 = state.start(Layer::Main, 0, 13, PointerSource::Mouse, t0);
        let initial_spec = spec_for(state.active().unwrap());

        let t1 = t0 + INITIAL_DELAY;
        assert!(state.poll(gen1, t1).is_some());
        assert_eq!(spec_for(state.active().unwrap()), initial_spec);
        assert_eq!(state.active().unwrap().next_fire, t1 + REPEAT_INTERVAL);

        let t2 = t1 + REPEAT_INTERVAL;
        assert!(state.poll(gen1, t2).is_some());
        assert_eq!(spec_for(state.active().unwrap()), initial_spec);
        assert_eq!(state.active().unwrap().next_fire, t2 + REPEAT_INTERVAL);

        let t3 = t2 + Duration::from_millis(250);
        assert!(state.poll(gen1, t3).is_some());
        assert_eq!(spec_for(state.active().unwrap()), initial_spec);

        // A brand-new hold produces a distinct RepeatSpec.
        let _gen2 = state.start(Layer::Main, 0, 13, PointerSource::Mouse, t3);
        assert_ne!(spec_for(state.active().unwrap()), initial_spec);
    }
}
