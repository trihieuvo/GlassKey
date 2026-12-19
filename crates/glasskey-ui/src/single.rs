//! Single-instance session D-Bus controller (`io.github.glasskey.UI1`).

use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use futures_channel::mpsc::UnboundedSender;
use glasskey_ipc::{UI_BUS_NAME, UI_OBJECT_PATH, UiBackend, UiInterface, UiProxy};
use zbus::{
    Connection,
    fdo::{DBusProxy, RequestNameFlags, RequestNameReply},
};

use crate::{cli::LaunchMode, message::Message};

const HANDOFF_MAX_RETRIES: usize = 15;
const HANDOFF_RETRY_DELAY: Duration = Duration::from_millis(40);

struct UiControlInner {
    visible: bool,
    close_requested: bool,
    tx: Option<UnboundedSender<Message>>,
}

/// Shared visibility and close-signal state exposed through `io.github.glasskey.UI1`.
pub struct UiControl {
    inner: Mutex<UiControlInner>,
}

impl UiControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(UiControlInner {
                visible: true,
                close_requested: false,
                tx: None,
            }),
        })
    }

    /// Binds the UI subscription sender so incoming D-Bus `hide()` / `toggle()` calls
    /// wake the UI immediately. Checking `close_requested` and storing `tx` happen
    /// atomically under the same mutex so no close signal can be lost.
    pub fn bind_sender(&self, tx: UnboundedSender<Message>) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.close_requested {
                let _ = tx.unbounded_send(Message::RemoteClose);
            }
            inner.tx = Some(tx);
        }
    }

    pub fn request_close(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.visible = false;
            inner.close_requested = true;
            if let Some(tx) = inner.tx.as_ref() {
                let _ = tx.unbounded_send(Message::RemoteClose);
            }
        }
    }

    #[cfg(test)]
    pub fn close_requested(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.close_requested)
    }

    pub fn is_visible(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.visible)
    }
}

impl UiBackend for UiControl {
    fn show(&self) {
        // Never re-mark visible once a close has already been requested.
        if let Ok(mut inner) = self.inner.lock()
            && !inner.close_requested
        {
            inner.visible = true;
        }
    }

    fn hide(&self) {
        self.request_close();
    }

    fn toggle(&self) {
        self.request_close();
    }

    fn visible(&self) -> bool {
        self.is_visible()
    }
}

/// Outcome of the startup single-instance check against the session D-Bus.
pub enum AcquireOutcome {
    /// This process owns `io.github.glasskey.UI1` (keep `_connection` alive until exit).
    Primary { _connection: Connection },
    /// No session bus was reachable; proceed in standalone mode (best effort).
    Standalone,
    /// Either notified a running instance or `--hide` ran with no running instance; exit 0.
    ExitEarly,
}

enum AcquireError {
    /// Session bus itself could not be reached.
    BusUnavailable(zbus::Error),
    /// Session bus was reachable, but handoff to an existing owner failed.
    Handoff(zbus::Error),
    /// Existing owner stayed in a closing state across the retry window.
    OwnerBusy,
}

enum NotifyOutcome {
    Notified,
    OwnerGoneOrClosing,
    Error(zbus::Error),
}

/// Performs the single-instance session D-Bus handshake for `mode`.
pub fn acquire(mode: LaunchMode, control: Arc<UiControl>) -> AcquireOutcome {
    match zbus::block_on(acquire_async(mode, control)) {
        Ok(outcome) => outcome,
        Err(AcquireError::BusUnavailable(err)) => {
            if mode == LaunchMode::Hide {
                return AcquireOutcome::ExitEarly;
            }
            eprintln!("glasskey-ui: session D-Bus unavailable ({err}); running standalone");
            AcquireOutcome::Standalone
        }
        Err(AcquireError::Handoff(err)) => {
            if mode != LaunchMode::Hide {
                eprintln!("glasskey-ui: single-instance handoff failed ({err}); exiting");
            }
            AcquireOutcome::ExitEarly
        }
        Err(AcquireError::OwnerBusy) => {
            if mode != LaunchMode::Hide {
                eprintln!(
                    "glasskey-ui: previous instance did not release {UI_BUS_NAME} in time; exiting"
                );
            }
            AcquireOutcome::ExitEarly
        }
    }
}

async fn acquire_async(
    mode: LaunchMode,
    control: Arc<UiControl>,
) -> Result<AcquireOutcome, AcquireError> {
    let conn = Connection::session()
        .await
        .map_err(AcquireError::BusUnavailable)?;
    let dbus = DBusProxy::new(&conn).await.map_err(AcquireError::Handoff)?;
    let bus_name = zbus::names::BusName::try_from(UI_BUS_NAME)
        .expect("UI_BUS_NAME must be a valid well-known D-Bus name");
    let well_known = zbus::names::WellKnownName::try_from(UI_BUS_NAME)
        .expect("UI_BUS_NAME must be a valid well-known D-Bus name");

    let mut registered = false;
    for attempt in 0..=HANDOFF_MAX_RETRIES {
        if dbus
            .name_has_owner(bus_name.clone())
            .await
            .map_err(|err| AcquireError::Handoff(err.into()))?
        {
            match notify_existing(&conn, mode).await {
                NotifyOutcome::Notified => return Ok(AcquireOutcome::ExitEarly),
                NotifyOutcome::OwnerGoneOrClosing => {
                    if mode == LaunchMode::Hide {
                        return Ok(AcquireOutcome::ExitEarly);
                    }
                    if attempt < HANDOFF_MAX_RETRIES {
                        thread::sleep(HANDOFF_RETRY_DELAY);
                        continue;
                    }
                    return Err(AcquireError::OwnerBusy);
                }
                NotifyOutcome::Error(err) => return Err(AcquireError::Handoff(err)),
            }
        }

        if mode == LaunchMode::Hide {
            return Ok(AcquireOutcome::ExitEarly);
        }

        if !registered {
            let iface = UiInterface::new(control.clone());
            let _ = conn
                .object_server()
                .at(UI_OBJECT_PATH, iface)
                .await
                .map_err(AcquireError::Handoff)?;
            registered = true;
        }

        let reply = dbus
            .request_name(well_known.clone(), RequestNameFlags::DO_NOT_QUEUE)
            .await
            .map_err(|err| AcquireError::Handoff(err.into()))?;

        match reply {
            RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => {
                return Ok(AcquireOutcome::Primary { _connection: conn });
            }
            RequestNameReply::Exists | RequestNameReply::InQueue => {
                match notify_existing(&conn, mode).await {
                    NotifyOutcome::Notified => return Ok(AcquireOutcome::ExitEarly),
                    NotifyOutcome::OwnerGoneOrClosing => {
                        if attempt < HANDOFF_MAX_RETRIES {
                            thread::sleep(HANDOFF_RETRY_DELAY);
                            continue;
                        }
                        return Err(AcquireError::OwnerBusy);
                    }
                    NotifyOutcome::Error(err) => return Err(AcquireError::Handoff(err)),
                }
            }
        }
    }

    Err(AcquireError::OwnerBusy)
}

async fn notify_existing(conn: &Connection, mode: LaunchMode) -> NotifyOutcome {
    let proxy = match UiProxy::new(conn).await {
        Ok(proxy) => proxy,
        Err(err) => return NotifyOutcome::Error(err),
    };

    if matches!(mode, LaunchMode::Toggle | LaunchMode::Show) {
        match proxy.visible().await {
            Ok(false) => return NotifyOutcome::OwnerGoneOrClosing,
            Ok(true) => {}
            Err(err) if is_owner_vanished_error(&err) => return NotifyOutcome::OwnerGoneOrClosing,
            Err(err) => return NotifyOutcome::Error(err),
        }
    }

    let result = match mode {
        LaunchMode::Toggle | LaunchMode::Hide => proxy.hide().await,
        LaunchMode::Show => proxy.show().await,
    };
    match result {
        Ok(()) => NotifyOutcome::Notified,
        Err(err) if is_owner_vanished_error(&err) => NotifyOutcome::OwnerGoneOrClosing,
        Err(err) => NotifyOutcome::Error(err),
    }
}

fn is_owner_vanished_error(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::FDO(fdo) => matches!(
            fdo.as_ref(),
            zbus::fdo::Error::NameHasNoOwner(_)
                | zbus::fdo::Error::ServiceUnknown(_)
                | zbus::fdo::Error::NoReply(_)
                | zbus::fdo::Error::UnknownObject(_)
        ),
        zbus::Error::MethodError(name, _, _) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.NameHasNoOwner"
                | "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NoReply"
                | "org.freedesktop.DBus.Error.UnknownObject"
                | "org.freedesktop.DBus.Error.Disconnected"
        ),
        zbus::Error::InputOutput(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_control_transitions_visibility_and_delivers_remote_close() {
        let control = UiControl::new();
        assert!(control.is_visible());
        assert!(!control.close_requested());

        control.show();
        assert!(control.is_visible());
        assert!(!control.close_requested());

        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        control.bind_sender(tx);
        assert!(rx.try_recv().is_err());

        control.hide();
        assert!(!control.is_visible());
        assert!(control.close_requested());
        assert!(matches!(rx.try_recv(), Ok(Message::RemoteClose)));
    }

    #[test]
    fn ui_control_delivers_close_that_arrived_before_bind() {
        let control = UiControl::new();
        control.toggle();
        assert!(!control.is_visible());
        assert!(control.close_requested());

        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        control.bind_sender(tx);
        assert!(matches!(rx.try_recv(), Ok(Message::RemoteClose)));
    }

    #[test]
    fn ui_control_show_after_request_close_stays_hidden() {
        let control = UiControl::new();
        control.request_close();
        assert!(!control.is_visible());
        assert!(control.close_requested());

        control.show();
        assert!(!control.is_visible());
        assert!(control.close_requested());
    }

    #[test]
    fn ui_control_bind_and_request_close_never_lose_wakeup_under_concurrency() {
        for _ in 0..200 {
            let control = UiControl::new();
            let (tx, mut rx) = futures_channel::mpsc::unbounded();
            let c1 = control.clone();
            let c2 = control.clone();
            let t1 = thread::spawn(move || c1.bind_sender(tx));
            let t2 = thread::spawn(move || c2.request_close());
            t1.join().unwrap();
            t2.join().unwrap();

            assert!(control.close_requested());
            assert!(!control.is_visible());
            assert!(
                matches!(rx.try_recv(), Ok(Message::RemoteClose)),
                "RemoteClose wakeup was lost during concurrent bind_sender/request_close"
            );
        }
    }

    #[test]
    fn classifies_owner_vanished_dbus_errors() {
        let name_gone = zbus::Error::FDO(Box::new(zbus::fdo::Error::NameHasNoOwner(
            "gone".to_owned(),
        )));
        let service_unknown = zbus::Error::FDO(Box::new(zbus::fdo::Error::ServiceUnknown(
            "unknown".to_owned(),
        )));
        let io_err = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broken pipe",
        )));
        let access_denied = zbus::Error::FDO(Box::new(zbus::fdo::Error::AccessDenied(
            "denied".to_owned(),
        )));

        assert!(is_owner_vanished_error(&name_gone));
        assert!(is_owner_vanished_error(&service_unknown));
        assert!(is_owner_vanished_error(&io_err));
        assert!(!is_owner_vanished_error(&access_denied));
    }
}
