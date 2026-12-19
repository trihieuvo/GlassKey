//! Messages shared between the UI, layer-shell host, and background IPC worker.

use glasskey_core::Layer;

use crate::{gamepad::PadAction, repeat::PointerSource};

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
}
