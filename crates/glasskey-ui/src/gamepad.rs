//! SteamOS-style gamepad input mapping, analog hysteresis tracker, Linux `/dev/input/js*`
//! decoder, and two-tier background listener (InputPlumber D-Bus primary, joystick fallback).

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use futures_channel::mpsc::UnboundedSender;
use futures_util::StreamExt;
use zbus::Connection;

use crate::{io::IoCommand, message::Message};

pub const INPUTPLUMBER_BUS: &str = "org.shadowblip.InputPlumber";
pub const INPUTPLUMBER_COMPOSITE_PATH: &str = "/org/shadowblip/InputPlumber/CompositeDevice0";
pub const INPUTPLUMBER_COMPOSITE_IFACE: &str = "org.shadowblip.Input.CompositeDevice";
pub const DECKPANEL_BUS: &str = "io.github.deckpanel.Daemon1";
pub const DECKPANEL_OBJECT_PATH: &str = "/io/github/deckpanel/Daemon1";

/// Analog press threshold (`> 0.55` triggers rising edge).
pub const PRESS_THRESHOLD: f64 = 0.55;
/// Analog release threshold (`< 0.35` triggers falling edge).
pub const RELEASE_THRESHOLD: f64 = 0.35;

/// Linux joystick API event flags (`<linux/joystick.h>`).
pub const JS_EVENT_BUTTON: u8 = 0x01;
pub const JS_EVENT_AXIS: u8 = 0x02;
pub const JS_EVENT_INIT: u8 = 0x80;

const JS_SCAN_INTERVAL: Duration = Duration::from_millis(1000);
const RECONNECT_INTERVAL: Duration = Duration::from_millis(1500);
const JS_DEVICE_PATHS: [&str; 4] = [
    "/dev/input/js0",
    "/dev/input/js1",
    "/dev/input/js2",
    "/dev/input/js3",
];

/// Cardinal focus navigation direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }
}

/// Logical SteamOS-style gamepad actions supported by GlassKey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadAction {
    Nav(Direction),
    /// A / `ui_accept` — activates focused key (with repeat for repeatable keys).
    Accept,
    /// Physical X (InputPlumber `North` / `ui_context`) — emits `KEY_BACKSPACE` directly (with repeat).
    Backspace,
    /// Physical Y (InputPlumber `West` / `ui_action`) — emits `KEY_SPACE` directly (with repeat).
    Space,
    /// B / `ui_back` — closes GlassKey (edge-triggered).
    Close,
    /// RT / `ui_r2` and Start/Menu / `ui_option` — emits `KEY_ENTER` directly.
    Enter,
    /// LT / `ui_l2` — taps sticky Shift (supports one-shot and double-tap lock).
    Shift,
    /// LB / `ui_l1` — switches to Main layer.
    LayerPrev,
    /// RB / `ui_r1` — switches to SymFn layer.
    LayerNext,
    /// Select/View / `ui_select` — cycles Fcitx5 input method.
    CycleIm,
}

/// Rising/falling edge event emitted by [`GamepadTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadEvent {
    Down(PadAction),
    Up(PadAction),
}

/// Decoded 8-byte Linux `struct js_event` (`<linux/joystick.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsEvent {
    pub time: u32,
    pub value: i16,
    pub event_type: u8,
    pub number: u8,
}

impl JsEvent {
    /// Decodes a raw 8-byte native-endian Linux `js_event`.
    pub fn decode(bytes: [u8; 8]) -> Self {
        Self {
            time: u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            value: i16::from_ne_bytes([bytes[4], bytes[5]]),
            event_type: bytes[6],
            number: bytes[7],
        }
    }

    /// Returns `true` for synthetic initial-state events emitted when opening `/dev/input/js*`.
    pub fn is_init(self) -> bool {
        self.event_type & JS_EVENT_INIT != 0
    }
}

/// Maps an InputPlumber `DBusDevice::InputEvent` action name to a [`PadAction`].
pub fn map_inputplumber_action(event: &str) -> Option<PadAction> {
    match event {
        "ui_up" => Some(PadAction::Nav(Direction::Up)),
        "ui_down" => Some(PadAction::Nav(Direction::Down)),
        "ui_left" => Some(PadAction::Nav(Direction::Left)),
        "ui_right" => Some(PadAction::Nav(Direction::Right)),
        "ui_accept" => Some(PadAction::Accept),
        // InputPlumber's native DBus target maps physical North (ROG Ally X)
        // to `ui_context` and physical West (ROG Ally Y) to `ui_action`.
        "ui_context" => Some(PadAction::Backspace),
        "ui_action" => Some(PadAction::Space),
        "ui_back" => Some(PadAction::Close),
        "ui_r2" | "ui_option" => Some(PadAction::Enter),
        "ui_l2" => Some(PadAction::Shift),
        "ui_l1" => Some(PadAction::LayerPrev),
        "ui_r1" => Some(PadAction::LayerNext),
        "ui_select" => Some(PadAction::CycleIm),
        _ => None,
    }
}

/// Maps standard Linux/Xbox gamepad button numbers from `/dev/input/js*`.
fn map_js_button(number: u8) -> Option<PadAction> {
    match number {
        0 => Some(PadAction::Accept),    // A
        1 => Some(PadAction::Close),     // B
        2 => Some(PadAction::Backspace), // X
        3 => Some(PadAction::Space),     // Y
        4 => Some(PadAction::LayerPrev), // LB
        5 => Some(PadAction::LayerNext), // RB
        6 => Some(PadAction::CycleIm),   // Select / View
        7 => Some(PadAction::Enter),     // Start / Menu
        _ => None,
    }
}

/// Normalizes a trigger axis (`-32767..=32767`) to `0.0..=1.0`.
pub fn normalize_trigger(value: i16) -> f64 {
    ((f64::from(value) + 32767.0) / 65534.0).clamp(0.0, 1.0)
}

/// Normalizes a signed stick/hat axis (`-32767..=32767`) to `-1.0..=1.0`.
pub fn normalize_axis(value: i16) -> f64 {
    (f64::from(value) / 32767.0).clamp(-1.0, 1.0)
}

/// Edge-triggered analog hysteresis tracker shared by InputPlumber and `/dev/input/js*`.
///
/// Uses `> 0.55` to press and `< 0.35` to release so analog sticks and triggers never
/// jitter or double-fire. Also refcounts logical actions when multiple physical inputs
/// map to the same [`PadAction`] (e.g., `ui_r2` and `ui_option` both map to `Enter`).
#[derive(Debug, Default)]
pub struct GamepadTracker {
    down: HashMap<String, PadAction>,
}

impl GamepadTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processes an InputPlumber `InputEvent(event, value)` and returns a rising/falling edge.
    pub fn process_inputplumber(&mut self, event: &str, value: f64) -> Option<PadEvent> {
        let action = map_inputplumber_action(event)?;
        self.update_key(event, action, value)
    }

    /// Processes a decoded Linux joystick event, skipping synthetic `JS_EVENT_INIT` events.
    pub fn process_js_event(&mut self, ev: JsEvent) -> Vec<PadEvent> {
        if ev.is_init() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(2);
        match ev.event_type {
            JS_EVENT_BUTTON => {
                if let Some(action) = map_js_button(ev.number) {
                    let key = format!("js_btn_{}", ev.number);
                    let value = if ev.value != 0 { 1.0 } else { 0.0 };
                    if let Some(edge) = self.update_key(&key, action, value) {
                        out.push(edge);
                    }
                }
            }
            JS_EVENT_AXIS => match ev.number {
                0 => self.push_split_axis(
                    &mut out,
                    "js_lx_neg",
                    PadAction::Nav(Direction::Left),
                    "js_lx_pos",
                    PadAction::Nav(Direction::Right),
                    normalize_axis(ev.value),
                ),
                1 => self.push_split_axis(
                    &mut out,
                    "js_ly_neg",
                    PadAction::Nav(Direction::Up),
                    "js_ly_pos",
                    PadAction::Nav(Direction::Down),
                    normalize_axis(ev.value),
                ),
                6 => self.push_split_axis(
                    &mut out,
                    "js_hx_neg",
                    PadAction::Nav(Direction::Left),
                    "js_hx_pos",
                    PadAction::Nav(Direction::Right),
                    normalize_axis(ev.value),
                ),
                7 => self.push_split_axis(
                    &mut out,
                    "js_hy_neg",
                    PadAction::Nav(Direction::Up),
                    "js_hy_pos",
                    PadAction::Nav(Direction::Down),
                    normalize_axis(ev.value),
                ),
                2 => {
                    if let Some(edge) =
                        self.update_key("js_lt", PadAction::Shift, normalize_trigger(ev.value))
                    {
                        out.push(edge);
                    }
                }
                5 => {
                    if let Some(edge) =
                        self.update_key("js_rt", PadAction::Enter, normalize_trigger(ev.value))
                    {
                        out.push(edge);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        out
    }

    /// Clears every tracked held input and emits `PadEvent::Up` for each active action.
    pub fn reset(&mut self) -> Vec<PadEvent> {
        let mut released = Vec::new();
        for (_, action) in self.down.drain() {
            if !released.contains(&PadEvent::Up(action)) {
                released.push(PadEvent::Up(action));
            }
        }
        released
    }

    fn update_key(&mut self, key: &str, action: PadAction, value: f64) -> Option<PadEvent> {
        if value > PRESS_THRESHOLD {
            if self.down.contains_key(key) {
                return None;
            }
            let already_held = self.down.values().any(|&a| a == action);
            self.down.insert(key.to_owned(), action);
            if already_held {
                None
            } else {
                Some(PadEvent::Down(action))
            }
        } else if value < RELEASE_THRESHOLD {
            let removed = self.down.remove(key)?;
            let still_held = self.down.values().any(|&a| a == removed);
            if still_held {
                None
            } else {
                Some(PadEvent::Up(removed))
            }
        } else {
            None
        }
    }

    fn push_split_axis(
        &mut self,
        out: &mut Vec<PadEvent>,
        neg_key: &str,
        neg_action: PadAction,
        pos_key: &str,
        pos_action: PadAction,
        norm: f64,
    ) {
        if let Some(edge) = self.update_key(neg_key, neg_action, (-norm).max(0.0)) {
            out.push(edge);
        }
        if let Some(edge) = self.update_key(pos_key, pos_action, norm.max(0.0)) {
            out.push(edge);
        }
    }
}

/// D-Bus signal proxy for InputPlumber's `DBusDevice` target.
#[zbus::proxy(
    interface = "org.shadowblip.Input.DBusDevice",
    default_service = "org.shadowblip.InputPlumber",
    default_path = "/org/shadowblip/InputPlumber/devices/target/dbus0"
)]
pub trait InputPlumberDevice {
    #[zbus(signal)]
    fn input_event(&self, event: &str, value: f64) -> zbus::Result<()>;
}

/// Client proxy for DeckPanel's daemon (`SetInputIntercept`) so GlassKey can share
/// DeckPanel's reference-counted InputPlumber intercept owners cleanly.
#[zbus::proxy(
    interface = "io.github.deckpanel.Daemon1",
    default_service = "io.github.deckpanel.Daemon1",
    default_path = "/io/github/deckpanel/Daemon1"
)]
pub trait DeckPanelDaemon {
    fn set_input_intercept(&self, enabled: bool) -> zbus::Result<()>;
}

/// Shared shutdown signal for the background gamepad listener thread.
pub struct StopSignal {
    stopped: AtomicBool,
    wake: (Mutex<bool>, Condvar),
}

impl StopSignal {
    pub fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            wake: (Mutex::new(false), Condvar::new()),
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let (lock, cvar) = &self.wake;
        if let Ok(mut flag) = lock.lock() {
            *flag = true;
            cvar.notify_all();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn wait_timeout(&self, duration: Duration) -> bool {
        let (lock, cvar) = &self.wake;
        let Ok(guard) = lock.lock() else {
            return self.is_stopped();
        };
        if *guard {
            return true;
        }
        let (guard, _) = match cvar.wait_timeout(guard, duration) {
            Ok(res) => res,
            Err(_) => return true,
        };
        *guard
    }
}

/// Spawns the two-tier gamepad listener (InputPlumber primary, `/dev/input/js*` fallback).
pub fn spawn_listener(
    ui_tx: UnboundedSender<Message>,
    cmd_tx: UnboundedSender<IoCommand>,
    stop: Arc<StopSignal>,
) {
    let _ = thread::Builder::new()
        .name("glasskey-gamepad".to_owned())
        .spawn(move || {
            listener_loop(ui_tx, cmd_tx, stop);
        });
}

fn listener_loop(
    ui_tx: UnboundedSender<Message>,
    cmd_tx: UnboundedSender<IoCommand>,
    stop: Arc<StopSignal>,
) {
    while !stop.is_stopped() {
        match zbus::block_on(check_inputplumber_owned()) {
            Ok(true) => {
                let _ = zbus::block_on(run_inputplumber(&ui_tx, &cmd_tx, &stop));
                if stop.wait_timeout(RECONNECT_INTERVAL) {
                    break;
                }
            }
            Ok(false) | Err(_) => {
                if let Some(file) = open_first_js_device() {
                    run_js_device(file, &ui_tx, &stop);
                    if stop.wait_timeout(Duration::from_millis(400)) {
                        break;
                    }
                } else if stop.wait_timeout(JS_SCAN_INTERVAL) {
                    break;
                }
            }
        }
    }
}

async fn check_inputplumber_owned() -> zbus::Result<bool> {
    let conn = Connection::system().await?;
    let bus = zbus::fdo::DBusProxy::new(&conn).await?;
    let name = zbus::names::BusName::try_from(INPUTPLUMBER_BUS)?;
    Ok(bus.name_has_owner(name).await?)
}

async fn run_inputplumber(
    ui_tx: &UnboundedSender<Message>,
    cmd_tx: &UnboundedSender<IoCommand>,
    stop: &Arc<StopSignal>,
) -> zbus::Result<()> {
    enum LoopEvent {
        Input(PadEvent),
        InputPlumberLost,
        ReacquireIntercept,
    }

    let conn = Connection::system().await?;
    let bus = zbus::fdo::DBusProxy::new(&conn).await?;
    let owner_changes = bus
        .receive_name_owner_changed_with_args(&[(0, INPUTPLUMBER_BUS)])
        .await?;
    let deckpanel_changes = bus
        .receive_name_owner_changed_with_args(&[(0, DECKPANEL_BUS)])
        .await?;
    let props_proxy = zbus::fdo::PropertiesProxy::builder(&conn)
        .destination(INPUTPLUMBER_BUS)
        .path(INPUTPLUMBER_COMPOSITE_PATH)
        .build()
        .await?;
    let prop_changes = props_proxy.receive_properties_changed().await?;

    let name = zbus::names::BusName::try_from(INPUTPLUMBER_BUS)?;
    if !bus.name_has_owner(name).await? {
        return Ok(());
    }

    // Subscribe to InputEvent FIRST before requesting intercept mode.
    let proxy = InputPlumberDeviceProxy::new(&conn).await?;
    let events = proxy.receive_input_event().await?;

    let _ = ui_tx.unbounded_send(Message::GamepadConnected(true));
    let _ = cmd_tx.unbounded_send(IoCommand::AcquireIntercept);

    let mut tracker = GamepadTracker::new();

    let input_stream = events.filter_map(|signal| {
        let edge = signal
            .args()
            .ok()
            .and_then(|args| tracker.process_inputplumber(args.event, args.value));
        std::future::ready(edge.map(LoopEvent::Input))
    });
    let ip_owner_stream = owner_changes.filter_map(|change| {
        let lost = change
            .args()
            .is_ok_and(|args| args.new_owner().is_none());
        std::future::ready(lost.then_some(LoopEvent::InputPlumberLost))
    });
    let dp_owner_stream = deckpanel_changes.filter_map(|change| {
        let restarted = change
            .args()
            .is_ok_and(|args| args.new_owner().is_some());
        std::future::ready(restarted.then_some(LoopEvent::ReacquireIntercept))
    });
    let prop_stream = prop_changes.filter_map(|signal| {
        let dropped = signal.args().is_ok_and(|args| {
            args.interface_name.as_str() == INPUTPLUMBER_COMPOSITE_IFACE
                && args
                    .changed_properties
                    .get("InterceptMode")
                    .and_then(|val| u32::try_from(val).ok())
                    .is_some_and(|mode| mode != 2)
        });
        std::future::ready(dropped.then_some(LoopEvent::ReacquireIntercept))
    });

    let mut merged = futures_util::stream::select(
        futures_util::stream::select(input_stream, ip_owner_stream),
        futures_util::stream::select(dp_owner_stream, prop_stream),
    );

    while !stop.is_stopped() {
        let Some(event) = merged.next().await else {
            break;
        };
        match event {
            LoopEvent::Input(edge) => {
                if ui_tx.unbounded_send(pad_message(edge)).is_err() {
                    break;
                }
            }
            LoopEvent::InputPlumberLost => break,
            LoopEvent::ReacquireIntercept => {
                if !stop.is_stopped() {
                    let _ = cmd_tx.unbounded_send(IoCommand::AcquireIntercept);
                }
            }
        }
    }

    drop(merged);
    for edge in tracker.reset() {
        let _ = ui_tx.unbounded_send(pad_message(edge));
    }
    let _ = ui_tx.unbounded_send(Message::GamepadConnected(false));
    let _ = cmd_tx.unbounded_send(IoCommand::ReleaseIntercept);
    Ok(())
}

fn open_first_js_device() -> Option<File> {
    for path in JS_DEVICE_PATHS {
        if let Ok(file) = File::open(path) {
            return Some(file);
        }
    }
    None
}

fn run_js_device(mut file: File, ui_tx: &UnboundedSender<Message>, stop: &Arc<StopSignal>) {
    let _ = ui_tx.unbounded_send(Message::GamepadConnected(true));
    let mut tracker = GamepadTracker::new();
    let mut buf = [0u8; 8];

    while !stop.is_stopped() {
        if file.read_exact(&mut buf).is_err() {
            break;
        }
        let ev = JsEvent::decode(buf);
        for edge in tracker.process_js_event(ev) {
            if ui_tx.unbounded_send(pad_message(edge)).is_err() {
                return;
            }
        }
    }

    for edge in tracker.reset() {
        let _ = ui_tx.unbounded_send(pad_message(edge));
    }
    let _ = ui_tx.unbounded_send(Message::GamepadConnected(false));
}

fn pad_message(edge: PadEvent) -> Message {
    match edge {
        PadEvent::Down(action) => Message::PadDown(action),
        PadEvent::Up(action) => Message::PadUp(action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_steamos_inputplumber_actions() {
        let cases = [
            ("ui_up", PadAction::Nav(Direction::Up)),
            ("ui_down", PadAction::Nav(Direction::Down)),
            ("ui_left", PadAction::Nav(Direction::Left)),
            ("ui_right", PadAction::Nav(Direction::Right)),
            ("ui_accept", PadAction::Accept),
            ("ui_action", PadAction::Space),
            ("ui_context", PadAction::Backspace),
            ("ui_back", PadAction::Close),
            ("ui_r2", PadAction::Enter),
            ("ui_option", PadAction::Enter),
            ("ui_l2", PadAction::Shift),
            ("ui_l1", PadAction::LayerPrev),
            ("ui_r1", PadAction::LayerNext),
            ("ui_select", PadAction::CycleIm),
        ];
        for (name, expected) in cases {
            assert_eq!(map_inputplumber_action(name), Some(expected), "{name}");
        }
        assert_eq!(map_inputplumber_action("ui_guide"), None);
        assert_eq!(map_inputplumber_action("unknown"), None);
    }

    #[test]
    fn tracker_enforces_analog_hysteresis_and_rising_falling_edges() {
        let mut tracker = GamepadTracker::new();

        // Below press threshold -> nothing
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.0), None);
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.55), None);

        // Above press threshold -> Down edge once
        assert_eq!(
            tracker.process_inputplumber("ui_l2", 0.56),
            Some(PadEvent::Down(PadAction::Shift))
        );
        assert_eq!(tracker.process_inputplumber("ui_l2", 1.0), None);

        // Deadzone hysteresis (0.35..=0.55) does NOT release or re-fire
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.50), None);
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.35), None);
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.80), None);

        // Below release threshold -> Up edge once
        assert_eq!(
            tracker.process_inputplumber("ui_l2", 0.34),
            Some(PadEvent::Up(PadAction::Shift))
        );
        assert_eq!(tracker.process_inputplumber("ui_l2", 0.0), None);

        // Rising edge again after release
        assert_eq!(
            tracker.process_inputplumber("ui_l2", 0.70),
            Some(PadEvent::Down(PadAction::Shift))
        );
    }

    #[test]
    fn tracker_refcounts_multiple_sources_for_same_action() {
        let mut tracker = GamepadTracker::new();

        // RT and Start both map to Enter.
        assert_eq!(
            tracker.process_inputplumber("ui_r2", 1.0),
            Some(PadEvent::Down(PadAction::Enter))
        );
        assert_eq!(tracker.process_inputplumber("ui_option", 1.0), None);
        assert_eq!(tracker.process_inputplumber("ui_r2", 0.0), None);
        assert_eq!(
            tracker.process_inputplumber("ui_option", 0.0),
            Some(PadEvent::Up(PadAction::Enter))
        );
    }

    #[test]
    fn decodes_raw_8_byte_js_event_and_skips_init() {
        let mut bytes = [0u8; 8];
        bytes[0..4].copy_from_slice(&12345u32.to_ne_bytes());
        bytes[4..6].copy_from_slice(&(-32767i16).to_ne_bytes());
        bytes[6] = JS_EVENT_AXIS | JS_EVENT_INIT;
        bytes[7] = 2; // LT

        let ev = JsEvent::decode(bytes);
        assert_eq!(ev.time, 12345);
        assert_eq!(ev.value, -32767);
        assert_eq!(ev.event_type, JS_EVENT_AXIS | JS_EVENT_INIT);
        assert_eq!(ev.number, 2);
        assert!(ev.is_init());

        let mut tracker = GamepadTracker::new();
        assert!(tracker.process_js_event(ev).is_empty());
    }

    #[test]
    fn js_event_maps_buttons_sticks_hat_and_triggers() {
        let mut tracker = GamepadTracker::new();

        let btn = |num: u8, val: i16| JsEvent {
            time: 0,
            value: val,
            event_type: JS_EVENT_BUTTON,
            number: num,
        };
        let axis = |num: u8, val: i16| JsEvent {
            time: 0,
            value: val,
            event_type: JS_EVENT_AXIS,
            number: num,
        };

        let btn_cases = [
            (0, PadAction::Accept),
            (1, PadAction::Close),
            (2, PadAction::Backspace),
            (3, PadAction::Space),
            (4, PadAction::LayerPrev),
            (5, PadAction::LayerNext),
            (6, PadAction::CycleIm),
            (7, PadAction::Enter),
        ];
        for (num, action) in btn_cases {
            assert_eq!(
                tracker.process_js_event(btn(num, 1)),
                vec![PadEvent::Down(action)],
                "button {num} down"
            );
            assert_eq!(
                tracker.process_js_event(btn(num, 0)),
                vec![PadEvent::Up(action)],
                "button {num} up"
            );
        }

        // Left stick X swing directly from left to right
        assert_eq!(
            tracker.process_js_event(axis(0, -32767)),
            vec![PadEvent::Down(PadAction::Nav(Direction::Left))]
        );
        assert_eq!(
            tracker.process_js_event(axis(0, 32767)),
            vec![
                PadEvent::Up(PadAction::Nav(Direction::Left)),
                PadEvent::Down(PadAction::Nav(Direction::Right)),
            ]
        );
        assert_eq!(
            tracker.process_js_event(axis(0, 0)),
            vec![PadEvent::Up(PadAction::Nav(Direction::Right))]
        );

        // Left stick Y up/down and D-Pad Hat Y
        assert_eq!(
            tracker.process_js_event(axis(1, -30000)),
            vec![PadEvent::Down(PadAction::Nav(Direction::Up))]
        );
        assert_eq!(
            tracker.process_js_event(axis(1, 0)),
            vec![PadEvent::Up(PadAction::Nav(Direction::Up))]
        );
        assert_eq!(
            tracker.process_js_event(axis(7, 32767)),
            vec![PadEvent::Down(PadAction::Nav(Direction::Down))]
        );
        assert_eq!(
            tracker.process_js_event(axis(7, 0)),
            vec![PadEvent::Up(PadAction::Nav(Direction::Down))]
        );

        // D-Pad Hat X
        assert_eq!(
            tracker.process_js_event(axis(6, -32767)),
            vec![PadEvent::Down(PadAction::Nav(Direction::Left))]
        );
        assert_eq!(
            tracker.process_js_event(axis(6, 0)),
            vec![PadEvent::Up(PadAction::Nav(Direction::Left))]
        );

        // LT (axis 2) and RT (axis 5) normalized from -32767..=32767 to 0.0..=1.0
        assert!(tracker.process_js_event(axis(2, -32767)).is_empty());
        assert!(tracker.process_js_event(axis(2, 0)).is_empty()); // 0.50 <= 0.55
        assert_eq!(
            tracker.process_js_event(axis(2, 20000)),
            vec![PadEvent::Down(PadAction::Shift)]
        );
        assert_eq!(
            tracker.process_js_event(axis(2, -20000)),
            vec![PadEvent::Up(PadAction::Shift)]
        );
        assert_eq!(
            tracker.process_js_event(axis(5, 32767)),
            vec![PadEvent::Down(PadAction::Enter)]
        );
        assert_eq!(
            tracker.process_js_event(axis(5, -32767)),
            vec![PadEvent::Up(PadAction::Enter)]
        );

        // Reset releases any still-held inputs
        tracker.process_js_event(btn(2, 1));
        assert_eq!(tracker.reset(), vec![PadEvent::Up(PadAction::Backspace)]);
        assert!(tracker.reset().is_empty());
    }
}
