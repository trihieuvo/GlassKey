//! Single-instance session D-Bus controller (`io.github.glasskey.UI1`).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::UnboundedSender;
use glasskey_ipc::{UI_BUS_NAME, UI_OBJECT_PATH, UiBackend, UiInterface, UiProxy};
use zbus::{
    Connection,
    fdo::{DBusProxy, RequestNameFlags, RequestNameReply},
};

use crate::{cli::LaunchMode, message::Message};

/// Shared visibility and close-signal state exposed through `io.github.glasskey.UI1`.
pub struct UiControl {
    visible: AtomicBool,
    close_requested: AtomicBool,
    tx: Mutex<Option<UnboundedSender<Message>>>,
}

impl UiControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            visible: AtomicBool::new(true),
            close_requested: AtomicBool::new(false),
            tx: Mutex::new(None),
        })
    }

    /// Binds the UI subscription sender so incoming D-Bus `hide()` / `toggle()` calls
    /// wake the UI immediately. If a close arrived before binding, sends it right away.
    pub fn bind_sender(&self, tx: UnboundedSender<Message>) {
        let should_close = self.close_requested.load(Ordering::Acquire);
        if should_close {
            let _ = tx.unbounded_send(Message::RemoteClose);
        }
        if let Ok(mut slot) = self.tx.lock() {
            *slot = Some(tx);
        }
    }

    pub fn request_close(&self) {
        self.visible.store(false, Ordering::Release);
        self.close_requested.store(true, Ordering::Release);
        if let Ok(slot) = self.tx.lock()
            && let Some(tx) = slot.as_ref()
        {
            let _ = tx.unbounded_send(Message::RemoteClose);
        }
    }

    #[cfg(test)]
    pub fn close_requested(&self) -> bool {
        self.close_requested.load(Ordering::Acquire)
    }

    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }
}

impl UiBackend for UiControl {
    fn show(&self) {
        // Already visible while the process runs; no-op.
        self.visible.store(true, Ordering::Release);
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

/// Performs the single-instance session D-Bus handshake for `mode`.
pub fn acquire(mode: LaunchMode, control: Arc<UiControl>) -> AcquireOutcome {
    match zbus::block_on(acquire_async(mode, control)) {
        Ok(outcome) => outcome,
        Err(err) => {
            if mode == LaunchMode::Hide {
                return AcquireOutcome::ExitEarly;
            }
            eprintln!("glasskey-ui: session D-Bus unavailable ({err}); running standalone");
            AcquireOutcome::Standalone
        }
    }
}

async fn acquire_async(mode: LaunchMode, control: Arc<UiControl>) -> zbus::Result<AcquireOutcome> {
    let conn = Connection::session().await?;
    let dbus = DBusProxy::new(&conn).await?;
    let bus_name = zbus::names::BusName::try_from(UI_BUS_NAME)
        .expect("UI_BUS_NAME must be a valid well-known D-Bus name");

    if dbus.name_has_owner(bus_name.clone()).await? {
        notify_existing(&conn, mode).await?;
        return Ok(AcquireOutcome::ExitEarly);
    }

    if mode == LaunchMode::Hide {
        return Ok(AcquireOutcome::ExitEarly);
    }

    let iface = UiInterface::new(control);
    let _ = conn.object_server().at(UI_OBJECT_PATH, iface).await?;

    let well_known = zbus::names::WellKnownName::try_from(UI_BUS_NAME)
        .expect("UI_BUS_NAME must be a valid well-known D-Bus name");
    let reply = dbus
        .request_name(well_known, RequestNameFlags::DO_NOT_QUEUE)
        .await?;

    match reply {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => {
            Ok(AcquireOutcome::Primary { _connection: conn })
        }
        RequestNameReply::Exists | RequestNameReply::InQueue => {
            notify_existing(&conn, mode).await?;
            Ok(AcquireOutcome::ExitEarly)
        }
    }
}

async fn notify_existing(conn: &Connection, mode: LaunchMode) -> zbus::Result<()> {
    let proxy = UiProxy::new(conn).await?;
    match mode {
        LaunchMode::Toggle | LaunchMode::Hide => proxy.hide().await,
        LaunchMode::Show => proxy.show().await,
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
}
