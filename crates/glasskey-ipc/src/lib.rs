//! D-Bus contract between `glasskeyd` (system bus), the GlassKey UI (session bus),
//! and external controllers.

use std::sync::Arc;

/// System bus well-known name for `glasskeyd`.
pub const BUS_NAME: &str = "io.github.glasskey.Daemon1";
/// System bus object path for `glasskeyd`.
pub const OBJECT_PATH: &str = "/io/github/glasskey/Daemon";
/// Polkit action required to inject key events or release held keys.
pub const POLKIT_ACTION: &str = "io.github.glasskey.inject";

/// Session bus well-known name for the GlassKey UI controller.
pub const UI_BUS_NAME: &str = "io.github.glasskey.UI1";
/// Session bus object path for the GlassKey UI controller.
pub const UI_OBJECT_PATH: &str = "/io/github/glasskey/UI";

/// Client proxy for the system-bus keyboard injection daemon (`glasskeyd`).
#[zbus::proxy(
    interface = "io.github.glasskey.Daemon1",
    default_service = "io.github.glasskey.Daemon1",
    default_path = "/io/github/glasskey/Daemon"
)]
pub trait Daemon {
    /// Injects an ordered sequence of `(evdev_keycode, pressed)` events.
    fn key_sequence(&self, events: Vec<(u16, bool)>) -> zbus::Result<()>;

    /// Releases every key currently tracked as pressed on the virtual keyboard.
    fn release_all(&self) -> zbus::Result<()>;

    /// Reference-counted InputPlumber `InterceptMode` fallback.
    ///
    /// Acquires `INTERCEPT_ALL` (2) on the first owner (saving the prior `0`/`1` mode)
    /// and restores the saved mode when the last owner releases or disconnects.
    fn set_input_intercept(&self, enabled: bool) -> zbus::Result<()>;
}

/// Client proxy for the session-bus GlassKey UI controller.
#[zbus::proxy(
    interface = "io.github.glasskey.UI1",
    default_service = "io.github.glasskey.UI1",
    default_path = "/io/github/glasskey/UI"
)]
pub trait Ui {
    fn show(&self) -> zbus::Result<()>;
    fn hide(&self) -> zbus::Result<()>;
    fn toggle(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn visible(&self) -> zbus::Result<bool>;
}

/// Backend implemented by the Phase 2 UI host to serve [`UiInterface`].
pub trait UiBackend: Send + Sync {
    fn show(&self);
    fn hide(&self);
    fn toggle(&self);
    fn visible(&self) -> bool;
}

/// Reusable `io.github.glasskey.UI1` D-Bus object served on the session bus.
pub struct UiInterface {
    backend: Arc<dyn UiBackend>,
}

impl UiInterface {
    pub fn new(backend: Arc<dyn UiBackend>) -> Self {
        Self { backend }
    }
}

#[zbus::interface(name = "io.github.glasskey.UI1")]
impl UiInterface {
    async fn show(&self) -> zbus::fdo::Result<()> {
        self.backend.show();
        Ok(())
    }

    async fn hide(&self) -> zbus::fdo::Result<()> {
        self.backend.hide();
        Ok(())
    }

    async fn toggle(&self) -> zbus::fdo::Result<()> {
        self.backend.toggle();
        Ok(())
    }

    #[zbus(property)]
    async fn visible(&self) -> bool {
        self.backend.visible()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_constants_are_valid_dbus_identifiers() {
        assert_eq!(BUS_NAME, "io.github.glasskey.Daemon1");
        assert_eq!(OBJECT_PATH, "/io/github/glasskey/Daemon");
        assert_eq!(POLKIT_ACTION, "io.github.glasskey.inject");
        assert_eq!(UI_BUS_NAME, "io.github.glasskey.UI1");
        assert_eq!(UI_OBJECT_PATH, "/io/github/glasskey/UI");
    }
}
