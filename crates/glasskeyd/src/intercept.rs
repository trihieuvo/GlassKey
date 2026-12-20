//! InputPlumber `CompositeDevice0.InterceptMode` fallback backend.
//!
//! Used by `glasskeyd` only when DeckPanel's daemon is absent on the system bus.

use std::{fs, io, path::Path};

use zbus::Connection;

use crate::traits::{BoxFuture, InterceptBackend};

pub const INPUTPLUMBER_BUS: &str = "org.shadowblip.InputPlumber";
pub const INPUTPLUMBER_PATH: &str = "/org/shadowblip/InputPlumber/CompositeDevice0";
pub const INTERCEPT_MODE_FILE: &str = "/run/glasskeyd/intercept-mode";

pub const INTERCEPT_OFF: u32 = 0;
pub const INTERCEPT_PASS: u32 = 1;
pub const INTERCEPT_ALL: u32 = 2;
pub const INTERCEPT_GAMEPAD_ONLY: u32 = 3;

/// Normalizes a read `InterceptMode` value to a valid resting mode (`0..=3`,
/// excluding `2` which glasskeyd only uses while holding the intercept),
/// defaulting to `0` if absent/unreadable or unexpected.
pub fn normalize_saved_mode(mode: Option<u32>) -> u32 {
    match mode {
        Some(m) if matches!(m, INTERCEPT_OFF | INTERCEPT_PASS | INTERCEPT_GAMEPAD_ONLY) => m,
        _ => INTERCEPT_OFF,
    }
}

/// Persists the saved baseline intercept mode (`0` or `1`) to `path`.
/// Silently ignores errors when the runtime directory is not writable (e.g. tests/dev).
pub fn persist_saved_mode(path: &Path, mode: u32) {
    let normalized = normalize_saved_mode(Some(mode));
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, normalized.to_string());
}

/// Loads a previously persisted baseline intercept mode (`0` or `1`) from `path`.
pub fn load_saved_mode(path: &Path) -> Option<u32> {
    let raw = fs::read_to_string(path).ok()?;
    match raw.trim().parse::<u32>().ok()? {
        m @ (INTERCEPT_OFF | INTERCEPT_PASS | INTERCEPT_GAMEPAD_ONLY) => Some(m),
        _ => None,
    }
}

/// Removes the persisted baseline intercept mode file, ignoring errors silently.
pub fn clear_saved_mode(path: &Path) {
    let _ = fs::remove_file(path);
}

/// No-op intercept backend used in `--session-bus` test mode.
pub struct NoopIntercept;

impl InterceptBackend for NoopIntercept {
    fn read_mode<'a>(&'a self) -> BoxFuture<'a, Option<u32>> {
        Box::pin(async { None })
    }

    fn set_mode<'a>(&'a self, _mode: u32) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// Reads and writes InputPlumber's `CompositeDevice0.InterceptMode` over the system bus.
///
/// Returns gracefully (`None` / `Ok(())`) whenever `org.shadowblip.InputPlumber` is not owned.
pub struct InputPlumberIntercept {
    conn: Connection,
}

impl InputPlumberIntercept {
    pub fn new(conn: Connection) -> Self {
        Self { conn }
    }
}

impl InterceptBackend for InputPlumberIntercept {
    fn read_mode<'a>(&'a self) -> BoxFuture<'a, Option<u32>> {
        let conn = self.conn.clone();
        Box::pin(async move {
            if !inputplumber_present(&conn).await {
                return None;
            }
            let proxy = composite_proxy(&conn).await.ok()?;
            proxy.intercept_mode().await.ok()
        })
    }

    fn set_mode<'a>(&'a self, mode: u32) -> BoxFuture<'a, io::Result<()>> {
        let conn = self.conn.clone();
        Box::pin(async move {
            if !inputplumber_present(&conn).await {
                return Ok(());
            }
            let proxy = composite_proxy(&conn)
                .await
                .map_err(|err| io::Error::other(format!("InputPlumber proxy error: {err}")))?;
            proxy
                .set_intercept_mode(mode)
                .await
                .map_err(|err| io::Error::other(format!("InputPlumber SetInterceptMode: {err}")))
        })
    }
}

#[zbus::proxy(
    interface = "org.shadowblip.Input.CompositeDevice",
    default_service = "org.shadowblip.InputPlumber",
    default_path = "/org/shadowblip/InputPlumber/CompositeDevice0"
)]
trait CompositeDevice {
    #[zbus(property)]
    fn intercept_mode(&self) -> zbus::Result<u32>;

    #[zbus(property)]
    fn set_intercept_mode(&self, mode: u32) -> zbus::Result<()>;
}

async fn inputplumber_present(conn: &Connection) -> bool {
    let Ok(bus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(INPUTPLUMBER_BUS) else {
        return false;
    };
    bus.name_has_owner(name).await.unwrap_or(false)
}

async fn composite_proxy(conn: &Connection) -> zbus::Result<CompositeDeviceProxy<'static>> {
    CompositeDeviceProxy::builder(conn)
        .destination(INPUTPLUMBER_BUS)
        .path(INPUTPLUMBER_PATH)
        .build()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_saved_mode_keeps_valid_resting_modes_and_defaults_to_0() {
        assert_eq!(normalize_saved_mode(Some(0)), INTERCEPT_OFF);
        assert_eq!(normalize_saved_mode(Some(1)), INTERCEPT_PASS);
        assert_eq!(normalize_saved_mode(Some(2)), INTERCEPT_OFF);
        assert_eq!(normalize_saved_mode(Some(3)), INTERCEPT_GAMEPAD_ONLY);
        assert_eq!(normalize_saved_mode(Some(99)), INTERCEPT_OFF);
        assert_eq!(normalize_saved_mode(None), INTERCEPT_OFF);
    }

    #[test]
    fn persists_loads_and_clears_saved_mode_file() {
        let dir = std::env::temp_dir().join(format!(
            "glasskeyd-intercept-test-{}",
            std::process::id()
        ));
        let path = dir.join("intercept-mode");
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(load_saved_mode(&path), None);
        persist_saved_mode(&path, INTERCEPT_PASS);
        assert_eq!(load_saved_mode(&path), Some(INTERCEPT_PASS));
        persist_saved_mode(&path, INTERCEPT_ALL);
        assert_eq!(load_saved_mode(&path), Some(INTERCEPT_OFF));
        clear_saved_mode(&path);
        assert_eq!(load_saved_mode(&path), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
