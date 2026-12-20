//! Core daemon service: authorization, keycode allowlist validation, and
//! per-sender pressed-key tracking with automatic release on disconnect/shutdown.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt, io,
    path::PathBuf,
    sync::Mutex,
};

use futures_channel::oneshot;
use glasskey_core::is_supported_keycode;

use crate::{
    intercept::{
        INTERCEPT_ALL, INTERCEPT_MODE_FILE, INTERCEPT_PASS, clear_saved_mode, load_saved_mode,
        normalize_saved_mode, persist_saved_mode,
    },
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

#[derive(Default)]
struct AsyncMutexState {
    locked: bool,
    waiters: VecDeque<oneshot::Sender<()>>,
}

/// Tiny zero-dependency FIFO async mutex used to serialize InputPlumber intercept transitions.
struct AsyncMutex {
    state: Mutex<AsyncMutexState>,
}

impl AsyncMutex {
    fn new() -> Self {
        Self {
            state: Mutex::new(AsyncMutexState::default()),
        }
    }

    async fn lock(&self) -> AsyncMutexGuard<'_> {
        loop {
            let rx = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !state.locked {
                    state.locked = true;
                    return AsyncMutexGuard { mutex: self };
                }
                let (tx, rx) = oneshot::channel();
                state.waiters.push_back(tx);
                rx
            };
            if rx.await.is_ok() {
                return AsyncMutexGuard { mutex: self };
            }
        }
    }
}

struct AsyncMutexGuard<'a> {
    mutex: &'a AsyncMutex,
}

impl Drop for AsyncMutexGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .mutex
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Some(waiter) = state.waiters.pop_front() {
            if waiter.send(()).is_ok() {
                // Ownership transfers directly to the woken waiter.
                return;
            }
        }
        state.locked = false;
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
    intercept_mode_file: Option<PathBuf>,
    pressed_by_sender: Mutex<HashMap<String, Vec<u16>>>,
    intercept_state: Mutex<InterceptState>,
    intercept_lock: AsyncMutex,
}

impl Service {
    pub fn new(
        auth: Box<dyn AuthBackend>,
        device: Box<dyn KeyDevice>,
        intercept: Box<dyn InterceptBackend>,
    ) -> Self {
        Self::with_mode_file(
            auth,
            device,
            intercept,
            Some(PathBuf::from(INTERCEPT_MODE_FILE)),
        )
    }

    pub fn with_mode_file(
        auth: Box<dyn AuthBackend>,
        device: Box<dyn KeyDevice>,
        intercept: Box<dyn InterceptBackend>,
        intercept_mode_file: Option<PathBuf>,
    ) -> Self {
        Self {
            auth,
            device,
            intercept,
            intercept_mode_file,
            pressed_by_sender: Mutex::new(HashMap::new()),
            intercept_state: Mutex::new(InterceptState::default()),
            intercept_lock: AsyncMutex::new(),
        }
    }

    /// Restores InputPlumber `InterceptMode` at startup if a previous crash left
    /// it stuck in `2`. Only runs when a persisted baseline proves glasskeyd
    /// previously owned the intercept, so a live DeckPanel/OpenGamepadUI
    /// interception is never clobbered.
    pub async fn recover_intercept_on_startup(&self) -> io::Result<()> {
        let _guard = self.intercept_lock.lock().await;
        let Some(baseline) = self
            .intercept_mode_file
            .as_deref()
            .and_then(load_saved_mode)
        else {
            return Ok(());
        };
        if self.intercept.read_mode().await == Some(INTERCEPT_ALL) {
            self.intercept.set_mode(baseline).await?;
            if let Some(path) = self.intercept_mode_file.as_deref() {
                clear_saved_mode(path);
            }
        }
        Ok(())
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

        // Isolate key-up events per sender: only emit key-up when no other sender holds that key.
        let mut sender_held = pressed.get(sender).cloned().unwrap_or_default();
        let mut to_emit = Vec::with_capacity(events.len());
        for &(code, is_down) in &events {
            if is_down {
                to_emit.push((code, true));
                if !sender_held.contains(&code) {
                    sender_held.push(code);
                }
            } else {
                sender_held.retain(|&c| c != code);
                let held_by_other = pressed
                    .iter()
                    .any(|(other, keys)| other != sender && keys.contains(&code));
                if !held_by_other {
                    to_emit.push((code, false));
                }
            }
        }

        if !to_emit.is_empty() {
            self.device.emit_events(&to_emit)?;
        }

        if sender_held.is_empty() {
            pressed.remove(sender);
        } else {
            pressed.insert(sender.to_owned(), sender_held);
        }
        Ok(())
    }

    pub async fn release_all(&self, sender: &str) -> Result<(), ServiceError> {
        self.ensure_authorized(sender).await?;
        self.on_sender_disconnected(sender)?;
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
            let _guard = self.intercept_lock.lock().await;
            let (already_owner, is_empty) = {
                let state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                (state.owners.contains(sender), state.owners.is_empty())
            };
            if already_owner {
                return Ok(());
            }

            if is_empty {
                let baseline = normalize_saved_mode(self.intercept.read_mode().await);
                if let Some(path) = self.intercept_mode_file.as_deref() {
                    persist_saved_mode(path, baseline);
                }
                if let Err(err) = self.intercept.set_mode(INTERCEPT_ALL).await {
                    if let Some(path) = self.intercept_mode_file.as_deref() {
                        clear_saved_mode(path);
                    }
                    return Err(ServiceError::Io(err));
                }
                let mut state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                state.saved_mode = Some(baseline);
                state.owners.insert(sender.to_owned());
            } else {
                let mut state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                state.owners.insert(sender.to_owned());
            }
            Ok(())
        } else {
            self.release_intercept_for_sender(sender).await?;
            Ok(())
        }
    }

    /// Releases only an intercept hold actually owned by `sender`. Used by the
    /// `NameOwnerChanged` watcher so disconnected unrelated bus clients can
    /// never reset a live intercept held through DeckPanel or another daemon.
    pub async fn release_intercept_owner(&self, sender: &str) -> io::Result<bool> {
        let _guard = self.intercept_lock.lock().await;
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
        let Some(mode) = restore_mode else {
            return Ok(false);
        };
        if let Err(err) = self.intercept.set_mode(mode).await {
            let mut state = self
                .intercept_state
                .lock()
                .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
            if state.owners.is_empty() {
                state.saved_mode = Some(mode);
            }
            return Err(err);
        }
        if let Some(path) = self.intercept_mode_file.as_deref() {
            clear_saved_mode(path);
        }
        Ok(true)
    }

    /// Releases an intercept hold owned by `sender` and restores the saved mode
    /// if `sender` was the last remaining owner. If `owners` is already empty but
    /// live `InterceptMode` is still stuck at `2`, restores the persisted baseline (or `1`).
    pub async fn release_intercept_for_sender(&self, sender: &str) -> io::Result<()> {
        let _guard = self.intercept_lock.lock().await;
        let (restore_mode, check_orphaned) = {
            let mut state = self
                .intercept_state
                .lock()
                .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
            let removed = state.owners.remove(sender);
            if removed && state.owners.is_empty() {
                (state.saved_mode.take(), false)
            } else if !removed && state.owners.is_empty() {
                (None, true)
            } else {
                (None, false)
            }
        };

        if let Some(mode) = restore_mode {
            if let Err(err) = self.intercept.set_mode(mode).await {
                let mut state = self
                    .intercept_state
                    .lock()
                    .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
                if state.owners.is_empty() {
                    state.saved_mode = Some(mode);
                }
                return Err(err);
            }
            if let Some(path) = self.intercept_mode_file.as_deref() {
                clear_saved_mode(path);
            }
        } else if check_orphaned && self.intercept.read_mode().await == Some(INTERCEPT_ALL) {
            let baseline = self
                .intercept_mode_file
                .as_deref()
                .and_then(load_saved_mode)
                .unwrap_or(INTERCEPT_PASS);
            self.intercept.set_mode(baseline).await?;
            if let Some(path) = self.intercept_mode_file.as_deref() {
                clear_saved_mode(path);
            }
        }
        Ok(())
    }

    /// Restores the saved InputPlumber `InterceptMode` on daemon shutdown if any owner remained
    /// or if live mode is still stuck in `2`.
    pub async fn restore_intercept_on_shutdown(&self) -> io::Result<()> {
        let _guard = self.intercept_lock.lock().await;
        let saved_mode = {
            let mut state = self
                .intercept_state
                .lock()
                .map_err(|_| io::Error::other("intercept-state lock poisoned"))?;
            state.owners.clear();
            state.saved_mode.take()
        };

        let target_mode = if let Some(mode) = saved_mode {
            Some(mode)
        } else if self.intercept.read_mode().await == Some(INTERCEPT_ALL) {
            Some(
                self.intercept_mode_file
                    .as_deref()
                    .and_then(load_saved_mode)
                    .unwrap_or(INTERCEPT_PASS),
            )
        } else {
            None
        };

        if let Some(mode) = target_mode {
            self.intercept.set_mode(mode).await?;
            if let Some(path) = self.intercept_mode_file.as_deref() {
                clear_saved_mode(path);
            }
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
        make_service_with_intercept_file(allowed, initial_mode, None)
    }

    fn make_service_with_intercept_file(
        allowed: bool,
        initial_mode: Option<u32>,
        mode_file: Option<PathBuf>,
    ) -> (Service, Arc<RecordingDevice>, Arc<RecordingIntercept>) {
        let recorder = Arc::new(RecordingDevice::default());
        let intercept = RecordingIntercept::new(initial_mode);
        let service = Service::with_mode_file(
            Box::new(FixedAuth(allowed)),
            Box::new(SharedDevice(recorder.clone())),
            Box::new(SharedIntercept(intercept.clone())),
            mode_file,
        );
        (service, recorder, intercept)
    }

    fn temp_mode_file(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("glasskeyd-svc-{tag}-{}", std::process::id()))
            .join("intercept-mode")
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
    fn release_all_is_per_sender_and_shutdown_clears_remaining_keys() {
        let (service, recorder) = make_service(true);

        zbus::block_on(service.key_sequence(":1.1", vec![(KEY_A, true)])).unwrap();
        zbus::block_on(service.key_sequence(":1.2", vec![(KEY_B, true)])).unwrap();

        // Unknown sender releasing does not drop other senders' held keys.
        zbus::block_on(service.release_all(":1.3")).unwrap();
        assert_eq!(recorder.flat(), vec![(KEY_A, true), (KEY_B, true)]);

        // Releasing :1.1 releases only KEY_A.
        zbus::block_on(service.release_all(":1.1")).unwrap();
        assert_eq!(
            recorder.flat(),
            vec![(KEY_A, true), (KEY_B, true), (KEY_A, false)]
        );

        // Shutdown clears KEY_B still held by :1.2.
        service.shutdown().unwrap();
        assert_eq!(
            recorder.flat(),
            vec![(KEY_A, true), (KEY_B, true), (KEY_A, false), (KEY_B, false)]
        );

        // Calling shutdown again emits nothing extra.
        service.shutdown().unwrap();
        assert_eq!(recorder.flat().len(), 4);

        // Pressing a new key and shutting down releases it.
        zbus::block_on(service.key_sequence(":1.4", vec![(KEY_LEFTSHIFT, true)])).unwrap();
        service.shutdown().unwrap();
        assert_eq!(recorder.flat().last(), Some(&(KEY_LEFTSHIFT, false)));
    }

    #[test]
    fn key_sequence_isolates_key_up_across_senders() {
        let (service, recorder) = make_service(true);

        zbus::block_on(service.key_sequence(":1.1", vec![(KEY_A, true)])).unwrap();
        zbus::block_on(service.key_sequence(":1.2", vec![(KEY_A, true)])).unwrap();

        // Sender 1 sends key-up while Sender 2 still holds KEY_A -> suppress key-up.
        zbus::block_on(service.key_sequence(":1.1", vec![(KEY_A, false)])).unwrap();
        assert_eq!(recorder.flat(), vec![(KEY_A, true), (KEY_A, true)]);

        // Sender 2 sends key-up -> now emit key-up.
        zbus::block_on(service.key_sequence(":1.2", vec![(KEY_A, false)])).unwrap();
        assert_eq!(
            recorder.flat(),
            vec![(KEY_A, true), (KEY_A, true), (KEY_A, false)]
        );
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

    #[test]
    fn startup_and_orphaned_release_recover_stuck_mode_2() {
        let mode_file = temp_mode_file("recover");
        let _ = std::fs::remove_dir_all(mode_file.parent().unwrap());

        // Persisted baseline 0 is restored on startup when live mode is 2.
        persist_saved_mode(&mode_file, 0);
        let (service, _rec, intercept) =
            make_service_with_intercept_file(true, Some(INTERCEPT_ALL), Some(mode_file.clone()));
        zbus::block_on(service.recover_intercept_on_startup()).unwrap();
        assert_eq!(intercept.writes(), vec![0]);
        assert_eq!(load_saved_mode(&mode_file), None);

        // Without a persisted baseline, startup recovery must not clobber a live
        // interception owned by another daemon (e.g. DeckPanel).
        let (service_no_file, _rec_no_file, intercept_no_file) =
            make_service_with_intercept_file(true, Some(INTERCEPT_ALL), Some(mode_file.clone()));
        zbus::block_on(service_no_file.recover_intercept_on_startup()).unwrap();
        assert!(intercept_no_file.writes().is_empty());

        // Explicit orphaned release still falls back to 1 (INTERCEPT_PASS).
        let (service2, _rec2, intercept2) =
            make_service_with_intercept_file(true, Some(INTERCEPT_ALL), Some(mode_file.clone()));
        zbus::block_on(service2.release_intercept_for_sender(":1.unknown")).unwrap();
        assert_eq!(intercept2.writes(), vec![INTERCEPT_PASS]);

        // Owner-only disconnect release ignores unrelated clients when
        // glasskeyd has no owners (intercept is held via DeckPanel).
        let (service3, _rec3, intercept3) =
            make_service_with_intercept_file(true, Some(INTERCEPT_ALL), Some(mode_file.clone()));
        let released = zbus::block_on(service3.release_intercept_owner(":1.unrelated")).unwrap();
        assert!(!released);
        assert!(intercept3.writes().is_empty());

        let _ = std::fs::remove_dir_all(mode_file.parent().unwrap());
    }

    #[test]
    fn intercept_persists_baseline_and_clears_on_clean_restore() {
        let mode_file = temp_mode_file("persist");
        let _ = std::fs::remove_dir_all(mode_file.parent().unwrap());

        let (service, _rec, _intercept) =
            make_service_with_intercept_file(true, Some(0), Some(mode_file.clone()));
        zbus::block_on(service.set_input_intercept(":1.1", true)).unwrap();
        assert_eq!(load_saved_mode(&mode_file), Some(0));

        zbus::block_on(service.set_input_intercept(":1.1", false)).unwrap();
        assert_eq!(load_saved_mode(&mode_file), None);

        let _ = std::fs::remove_dir_all(mode_file.parent().unwrap());
    }

    #[test]
    fn concurrent_set_input_intercept_is_serialized_single_flight() {
        struct GatedIntercept {
            started: Mutex<Option<oneshot::Sender<()>>>,
            release: Mutex<Option<oneshot::Receiver<()>>>,
            writes: Mutex<Vec<u32>>,
        }

        impl InterceptBackend for GatedIntercept {
            fn read_mode<'a>(&'a self) -> BoxFuture<'a, Option<u32>> {
                Box::pin(async { Some(1) })
            }

            fn set_mode<'a>(&'a self, mode: u32) -> BoxFuture<'a, io::Result<()>> {
                let started = self.started.lock().unwrap().take();
                let release = self.release.lock().unwrap().take();
                if let Some(tx) = started {
                    let _ = tx.send(());
                }
                Box::pin(async move {
                    if let Some(rx) = release {
                        let _ = rx.await;
                    }
                    self.writes.lock().unwrap().push(mode);
                    Ok(())
                })
            }
        }

        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let gated = Arc::new(GatedIntercept {
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(Some(release_rx)),
            writes: Mutex::new(Vec::new()),
        });
        struct ArcGated(Arc<GatedIntercept>);
        impl InterceptBackend for ArcGated {
            fn read_mode<'a>(&'a self) -> BoxFuture<'a, Option<u32>> {
                self.0.read_mode()
            }
            fn set_mode<'a>(&'a self, mode: u32) -> BoxFuture<'a, io::Result<()>> {
                self.0.set_mode(mode)
            }
        }

        let service = Arc::new(Service::with_mode_file(
            Box::new(FixedAuth(true)),
            Box::new(SharedDevice(Arc::new(RecordingDevice::default()))),
            Box::new(ArcGated(gated.clone())),
            None,
        ));

        let s1 = service.clone();
        let t1 = std::thread::spawn(move || zbus::block_on(s1.set_input_intercept(":1.1", true)));
        zbus::block_on(started_rx).unwrap();

        let (done2_tx, mut done2_rx) = oneshot::channel();
        let s2 = service.clone();
        let t2 = std::thread::spawn(move || {
            let res = zbus::block_on(s2.set_input_intercept(":1.2", true));
            let _ = done2_tx.send(res.is_ok());
        });

        // Give t2 a moment to hit the async mutex; it must NOT finish before t1 completes set_mode(2).
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert!(done2_rx.try_recv().unwrap().is_none());

        release_tx.send(()).unwrap();
        assert!(t1.join().unwrap().is_ok());
        t2.join().unwrap();
        assert_eq!(done2_rx.try_recv().unwrap(), Some(true));
        assert_eq!(*gated.writes.lock().unwrap(), vec![INTERCEPT_ALL]);
    }
}
