//! Core daemon service: authorization, keycode allowlist validation, and
//! per-sender pressed-key tracking with automatic release on disconnect/shutdown.

use std::{
    collections::{HashMap, HashSet},
    fmt, io,
    sync::Mutex,
};

use glasskey_core::is_supported_keycode;

use crate::{
    intercept::{INTERCEPT_ALL, normalize_saved_mode},
    traits::{AuthBackend, InterceptBackend, KeyDevice},
};

#[derive(Debug)]
pub enum ServiceError {
    AccessDenied(String),
    InvalidKeycode(u16),
    Io(io::Error),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessDenied(msg) => write!(f, "access denied: {msg}"),
            Self::InvalidKeycode(code) => write!(f, "unsupported evdev keycode: {code}"),
            Self::Io(err) => write!(f, "uinput error: {err}"),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<io::Error> for ServiceError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<ServiceError> for zbus::fdo::Error {
    fn from(err: ServiceError) -> Self {
        match err {
            ServiceError::AccessDenied(msg) => Self::AccessDenied(msg),
            ServiceError::InvalidKeycode(code) => {
                Self::InvalidArgs(format!("unsupported evdev keycode: {code}"))
            }
            ServiceError::Io(io_err) => Self::IOError(io_err.to_string()),
        }
    }
}

#[derive(Debug, Default)]
struct InterceptState {
    owners: HashSet<String>,
    saved_mode: Option<u32>,
}

/// Validates and dispatches virtual keyboard sequences while tracking held keys
/// and InputPlumber intercept owners per caller.
pub struct Service {
    auth: Box<dyn AuthBackend>,
    device: Box<dyn KeyDevice>,
    intercept: Box<dyn InterceptBackend>,
    pressed_by_sender: Mutex<HashMap<String, Vec<u16>>>,
    intercept_state: Mutex<InterceptState>,
}

impl Service {
    pub fn new(
        auth: Box<dyn AuthBackend>,
        device: Box<dyn KeyDevice>,
        intercept: Box<dyn InterceptBackend>,
    ) -> Self {
        Self {
            auth,
            device,
            intercept,
            pressed_by_sender: Mutex::new(HashMap::new()),
            intercept_state: Mutex::new(InterceptState::default()),
        }
    }

    pub async fn key_sequence(
        &self,
        sender: &str,
        events: Vec<(u16, bool)>,
    ) -> Result<(), ServiceError> {
        self.ensure_authorized(sender).await?;

        // Validate the full batch before emitting anything.
        for &(code, _) in &events {
            if !is_supported_keycode(code) {
                return Err(ServiceError::InvalidKeycode(code));
            }
        }
        if events.is_empty() {
            return Ok(());
        }

        let mut pressed = self
            .pressed_by_sender
            .lock()
            .map_err(|_| io::Error::other("pressed-keys lock poisoned"))?;
        self.device.emit_events(&events)?;

        let held = pressed.entry(sender.to_owned()).or_default();
        for &(code, is_down) in &events {
            if is_down {
                if !held.contains(&code) {
                    held.push(code);
                }
            } else {
                held.retain(|&c| c != code);
            }
        }
        if held.is_empty() {
            pressed.remove(sender);
        }
        Ok(())
    }

    pub async fn release_all(&self, sender: &str) -> Result<(), ServiceError> {
        self.ensure_authorized(sender).await?;
        self.release_every_held_key()?;
        Ok(())
    }

    /// Reference-counted InputPlumber `InterceptMode` toggle gated by `io.github.glasskey.inject`.
    pub async fn set_input_intercept(
        &self,
        sender: &str,
        enabled: bool,
    ) -> Result<(), ServiceError> {
        self.ensure_authorized(sender).await?;
        if enabled {
            let need_read = {
                let state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                if state.owners.contains(sender) {
                    return Ok(());
                }
                state.owners.is_empty()
            };

            let candidate_mode = if need_read {
                Some(normalize_saved_mode(self.intercept.read_mode().await))
            } else {
                None
            };

            let should_enable = {
                let mut state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                if state.owners.contains(sender) {
                    return Ok(());
                }
                let was_empty = state.owners.is_empty();
                state.owners.insert(sender.to_owned());
                if was_empty {
                    state.saved_mode = Some(candidate_mode.unwrap_or(0));
                }
                was_empty
            };

            if should_enable && let Err(err) = self.intercept.set_mode(INTERCEPT_ALL).await {
                let mut state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                state.owners.remove(sender);
                if state.owners.is_empty() {
                    state.saved_mode = None;
                }
                return Err(ServiceError::Io(err));
            }
            Ok(())
        } else {
            self.release_intercept_for_sender(sender).await?;
            Ok(())
        }
    }

    /// Releases an intercept hold owned by `sender` and restores the saved mode
    /// if `sender` was the last remaining owner.
    pub async fn release_intercept_for_sender(&self, sender: &str) -> io::Result<()> {
        let restore_mode = {
            let mut state = self
                .intercept_state
                .lock()
                .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
            let removed = state.owners.remove(sender);
            if removed && state.owners.is_empty() {
                state.saved_mode.take()
            } else {
                None
            }
        };
        if let Some(mode) = restore_mode {
            self.intercept.set_mode(mode).await?;
        }
        Ok(())
    }

    /// Restores the saved InputPlumber `InterceptMode` on daemon shutdown if any owner remained.
    pub async fn restore_intercept_on_shutdown(&self) -> io::Result<()> {
        let restore_mode = {
            let mut state = self
                .intercept_state
                .lock()
                .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
            state.owners.clear();
            state.saved_mode.take()
        };
        if let Some(mode) = restore_mode {
            self.intercept.set_mode(mode).await?;
        }
        Ok(())
    }

    /// Releases keys still held by a D-Bus client that disappeared from the bus,
    /// leaving any key still held by another connected client untouched.
    pub fn on_sender_disconnected(&self, sender: &str) -> io::Result<()> {
        let mut pressed = self
            .pressed_by_sender
            .lock()
            .map_err(|_| io::Error::other("pressed-keys lock poisoned"))?;
        let Some(orphaned) = pressed.remove(sender) else {
            return Ok(());
        };

        let mut releases = Vec::new();
        for code in orphaned.into_iter().rev() {
            let still_held = pressed.values().any(|keys| keys.contains(&code));
            if !still_held {
                releases.push((code, false));
            }
        }
        if !releases.is_empty() {
            self.device.emit_events(&releases)?;
        }
        Ok(())
    }

    /// Releases every tracked pressed key during daemon shutdown.
    pub fn shutdown(&self) -> io::Result<()> {
        self.release_every_held_key()
    }

    async fn ensure_authorized(&self, sender: &str) -> Result<(), ServiceError> {
        if !self.auth.authorize(sender).await {
            return Err(ServiceError::AccessDenied(
                "polkit denied io.github.glasskey.inject".into(),
            ));
        }
        Ok(())
    }

    fn release_every_held_key(&self) -> io::Result<()> {
        let mut pressed = self
            .pressed_by_sender
            .lock()
            .map_err(|_| io::Error::other("pressed-keys lock poisoned"))?;
        let mut seen = HashSet::new();
        let mut releases = Vec::new();
        for keys in pressed.values() {
            for &code in keys.iter().rev() {
                if seen.insert(code) {
                    releases.push((code, false));
                }
            }
        }
        if !releases.is_empty() {
            self.device.emit_events(&releases)?;
        }
        pressed.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use glasskey_core::keymap::{KEY_A, KEY_B, KEY_LEFTCTRL, KEY_LEFTSHIFT};

    use super::*;
    use crate::traits::BoxFuture;

    struct FixedAuth(bool);

    impl AuthBackend for FixedAuth {
        fn authorize<'a>(&'a self, _sender: &'a str) -> BoxFuture<'a, bool> {
            let allowed = self.0;
            Box::pin(async move { allowed })
        }
    }

    #[derive(Default)]
    struct RecordingDevice {
        events: Mutex<Vec<Vec<(u16, bool)>>>,
    }

    impl RecordingDevice {
        fn flat(&self) -> Vec<(u16, bool)> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .flatten()
                .copied()
                .collect()
        }
    }

    struct SharedDevice(Arc<RecordingDevice>);

    impl KeyDevice for SharedDevice {
        fn emit_events(&self, events: &[(u16, bool)]) -> io::Result<()> {
            self.0.events.lock().unwrap().push(events.to_vec());
            Ok(())
        }
    }

    struct RecordingIntercept {
        current: Mutex<Option<u32>>,
        writes: Mutex<Vec<u32>>,
        fail_writes: Mutex<bool>,
    }

    impl RecordingIntercept {
        fn new(initial: Option<u32>) -> Arc<Self> {
            Arc::new(Self {
                current: Mutex::new(initial),
                writes: Mutex::new(Vec::new()),
                fail_writes: Mutex::new(false),
            })
        }

        fn writes(&self) -> Vec<u32> {
            self.writes.lock().unwrap().clone()
        }
    }

    struct SharedIntercept(Arc<RecordingIntercept>);

    impl InterceptBackend for SharedIntercept {
        fn read_mode<'a>(&'a self) -> BoxFuture<'a, Option<u32>> {
            let mode = *self.0.current.lock().unwrap();
            Box::pin(async move { mode })
        }

        fn set_mode<'a>(&'a self, mode: u32) -> BoxFuture<'a, io::Result<()>> {
            let inner = self.0.clone();
            Box::pin(async move {
                if *inner.fail_writes.lock().unwrap() {
                    return Err(io::Error::other("mock write failure"));
                }
                inner.writes.lock().unwrap().push(mode);
                *inner.current.lock().unwrap() = Some(mode);
                Ok(())
            })
        }
    }

    fn make_service(allowed: bool) -> (Service, Arc<RecordingDevice>) {
        let (service, recorder, _intercept) = make_service_with_intercept(allowed, Some(0));
        (service, recorder)
    }

    fn make_service_with_intercept(
        allowed: bool,
        initial_mode: Option<u32>,
    ) -> (Service, Arc<RecordingDevice>, Arc<RecordingIntercept>) {
        let recorder = Arc::new(RecordingDevice::default());
        let intercept = RecordingIntercept::new(initial_mode);
        let service = Service::new(
            Box::new(FixedAuth(allowed)),
            Box::new(SharedDevice(recorder.clone())),
            Box::new(SharedIntercept(intercept.clone())),
        );
        (service, recorder, intercept)
    }

    #[test]
    fn polkit_denial_blocks_key_sequence_and_release_all() {
        let (service, recorder) = make_service(false);
        let err = zbus::block_on(service.key_sequence(":1.10", vec![(KEY_A, true), (KEY_A, false)]))
            .unwrap_err();
        assert!(matches!(err, ServiceError::AccessDenied(_)));

        let err = zbus::block_on(service.release_all(":1.10")).unwrap_err();
        assert!(matches!(err, ServiceError::AccessDenied(_)));
        assert!(recorder.flat().is_empty());
    }

    #[test]
    fn invalid_keycode_rejects_entire_batch_atomically() {
        let (service, recorder) = make_service(true);
        let err = zbus::block_on(service.key_sequence(
            ":1.20",
            vec![(KEY_LEFTSHIFT, true), (999, true), (KEY_LEFTSHIFT, false)],
        ))
        .unwrap_err();
        assert!(matches!(err, ServiceError::InvalidKeycode(999)));
        assert!(recorder.flat().is_empty());
    }

    #[test]
    fn sender_disconnect_releases_only_orphaned_keys_in_reverse_order() {
        let (service, recorder) = make_service(true);

        // Sender A holds Shift + A; Sender B also holds A + Ctrl.
        zbus::block_on(service.key_sequence(":1.1", vec![(KEY_LEFTSHIFT, true), (KEY_A, true)]))
            .unwrap();
        zbus::block_on(service.key_sequence(":1.2", vec![(KEY_A, true), (KEY_LEFTCTRL, true)]))
            .unwrap();

        // When Sender A disconnects, only Shift should be released (B still holds A).
        service.on_sender_disconnected(":1.1").unwrap();
        assert_eq!(
            recorder.flat(),
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_A, true),
                (KEY_A, true),
                (KEY_LEFTCTRL, true),
                (KEY_LEFTSHIFT, false),
            ]
        );

        // When Sender B disconnects, Ctrl then A are released in reverse press order.
        service.on_sender_disconnected(":1.2").unwrap();
        assert_eq!(
            recorder.flat(),
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_A, true),
                (KEY_A, true),
                (KEY_LEFTCTRL, true),
                (KEY_LEFTSHIFT, false),
                (KEY_LEFTCTRL, false),
                (KEY_A, false),
            ]
        );

        // Disconnecting again or an unknown sender is a no-op.
        let count_before = recorder.flat().len();
        service.on_sender_disconnected(":1.1").unwrap();
        service.on_sender_disconnected(":1.999").unwrap();
        assert_eq!(recorder.flat().len(), count_before);
    }

    #[test]
    fn release_all_and_shutdown_clear_all_stuck_keys() {
        let (service, recorder) = make_service(true);

        zbus::block_on(service.key_sequence(":1.1", vec![(KEY_A, true)])).unwrap();
        zbus::block_on(service.key_sequence(":1.2", vec![(KEY_B, true)])).unwrap();
        zbus::block_on(service.release_all(":1.3")).unwrap();

        let events = recorder.flat();
        assert_eq!(events.len(), 4);
        assert!(events.contains(&(KEY_A, false)));
        assert!(events.contains(&(KEY_B, false)));

        // Calling shutdown after release_all emits nothing extra.
        service.shutdown().unwrap();
        assert_eq!(recorder.flat().len(), 4);

        // Pressing a new key and shutting down releases it.
        zbus::block_on(service.key_sequence(":1.4", vec![(KEY_LEFTSHIFT, true)])).unwrap();
        service.shutdown().unwrap();
        assert_eq!(recorder.flat().last(), Some(&(KEY_LEFTSHIFT, false)));
    }

    #[test]
    fn intercept_denies_unauthorized_callers() {
        let (service, _rec, intercept) = make_service_with_intercept(false, Some(1));
        let err = zbus::block_on(service.set_input_intercept(":1.10", true)).unwrap_err();
        assert!(matches!(err, ServiceError::AccessDenied(_)));
        let err = zbus::block_on(service.set_input_intercept(":1.10", false)).unwrap_err();
        assert!(matches!(err, ServiceError::AccessDenied(_)));
        assert!(intercept.writes().is_empty());
    }

    #[test]
    fn intercept_refcounts_owners_and_restores_saved_mode() {
        let (service, _rec, intercept) = make_service_with_intercept(true, Some(1));

        // First owner saves mode 1 and switches to ALL (2).
        zbus::block_on(service.set_input_intercept(":1.1", true)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL]);

        // Duplicate acquire from same owner is a no-op.
        zbus::block_on(service.set_input_intercept(":1.1", true)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL]);

        // Second owner increments refcount without re-writing mode.
        zbus::block_on(service.set_input_intercept(":1.2", true)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL]);

        // Releasing first owner keeps ALL (2) active because :1.2 still holds it.
        zbus::block_on(service.set_input_intercept(":1.1", false)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL]);

        // Disconnecting last owner restores saved mode (1).
        zbus::block_on(service.release_intercept_for_sender(":1.2")).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL, 1]);

        // Disconnecting unknown owner is a no-op.
        zbus::block_on(service.release_intercept_for_sender(":1.99")).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL, 1]);
    }

    #[test]
    fn intercept_defaults_unreadable_mode_to_zero_and_restores_on_shutdown() {
        let (service, _rec, intercept) = make_service_with_intercept(true, None);
        zbus::block_on(service.set_input_intercept(":1.5", true)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL]);

        zbus::block_on(service.restore_intercept_on_shutdown()).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL, 0]);
    }

    #[test]
    fn intercept_rolls_back_owner_if_initial_write_fails() {
        let (service, _rec, intercept) = make_service_with_intercept(true, Some(1));
        *intercept.fail_writes.lock().unwrap() = true;
        let err = zbus::block_on(service.set_input_intercept(":1.7", true)).unwrap_err();
        assert!(matches!(err, ServiceError::Io(_)));

        // Owner was rolled back, so a subsequent success acquires cleanly and restores mode 1.
        *intercept.fail_writes.lock().unwrap() = false;
        zbus::block_on(service.set_input_intercept(":1.7", true)).unwrap();
        zbus::block_on(service.set_input_intercept(":1.7", false)).unwrap();
        assert_eq!(intercept.writes(), vec![INTERCEPT_ALL, 1]);
    }
}
