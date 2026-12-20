//! Messages shared between the UI, layer-shell host, and background IPC worker.

use glasskey_core::Layer;

use crate::{gamepad::PadAction, repeat::PointerSource};

/// Event streamed from the thin Fcitx5 bridge addon (exact IME preedit/commit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeEvent {
    Preedit(String),
    Commit(String),
    Reset,
}

/// Focused editable text snapshot read best-effort through AT-SPI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtspiSnapshot {
    pub text: String,
    pub caret: usize,
    pub password: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderCaps {
    pub is_gpu: bool,
    pub blur_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonStatus {
    Preview,
    Connecting,
    Online,
    Offline(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImInfo {
    pub raw_name: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub enum Message {
    KeyPressed(usize, usize),
    RepeatKeyDown(usize, usize, PointerSource),
    RepeatTick(u64),
    PointerReleased(PointerSource),
    CancelRepeat,
    SwitchLayer(Layer),
    CycleInputMethod,
    CloseRequested,
    RemoteClose,
    RenderCaps(RenderCaps),
    DaemonStatus(DaemonStatus),
    FcitxChanged(Option<ImInfo>),
    GamepadConnected(bool),
    PadDown(PadAction),
    PadUp(PadAction),
    PreviewBridge(BridgeEvent),
    AtspiPreview(Option<AtspiSnapshot>),
}
