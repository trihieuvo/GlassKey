//! Dedicated background IPC worker for `glasskeyd` (system D-Bus) and Fcitx5 (session D-Bus).
//!
//! Keeps all D-Bus calls completely off the UI render thread so key taps never stall frames.

use std::{
    fmt,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::StreamExt;
use glasskey_ipc::DaemonProxy;
use zbus::Connection;

use crate::{
    atspi, fcitx,
    gamepad::{self, DECKPANEL_BUS, DECKPANEL_OBJECT_PATH, DeckPanelDaemonProxy, StopSignal},
    message::{DaemonStatus, Message},
    preview_bridge,
    single::UiControl,
};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub enum IoCommand {
    KeySequence(Vec<(u16, bool)>),
    AcquireIntercept,
    ReleaseIntercept,
    FcitxRefresh,
    FcitxCycle,
    Shutdown { done: mpsc::Sender<()> },
}

#[derive(Debug)]
enum InterceptOwner {
    None,
    DeckPanel {
        proxy: DeckPanelDaemonProxy<'static>,
        bus_owner: String,
    },
    GlassKeyd,
}

impl InterceptOwner {
    fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone)]
pub struct IoHandle {
    tx: UnboundedSender<IoCommand>,
}

impl IoHandle {
    pub fn send_keys(&self, events: Vec<(u16, bool)>) {
        if !events.is_empty() {
            let _ = self.tx.unbounded_send(IoCommand::KeySequence(events));
        }
    }

    pub fn cycle_im(&self) {
        let _ = self.tx.unbounded_send(IoCommand::FcitxCycle);
    }

    pub fn refresh_im(&self) {
        let _ = self.tx.unbounded_send(IoCommand::FcitxRefresh);
    }

    /// Requests `daemon.release_all()` and waits briefly before exiting so no modifier can stick.
    pub fn shutdown_sync(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if self
            .tx
            .unbounded_send(IoCommand::Shutdown { done: done_tx })
            .is_ok()
        {
            let _ = done_rx.recv_timeout(SHUTDOWN_TIMEOUT);
        }
    }
}

impl fmt::Debug for IoHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IoHandle").finish_non_exhaustive()
    }
}

struct SharedState {
    no_daemon: bool,
    control: Arc<UiControl>,
    ui_rx: Mutex<Option<UnboundedReceiver<Message>>>,
    ui_tx: UnboundedSender<Message>,
    handle: IoHandle,
    pad_stop: Arc<StopSignal>,
}

impl Drop for SharedState {
    fn drop(&mut self) {
        self.pad_stop.stop();
        self.handle.shutdown_sync();
    }
}

static SHARED: OnceLock<SharedState> = OnceLock::new();

/// Initializes the background IPC worker and gamepad listener once at startup.
pub fn init(no_daemon: bool, control: Arc<UiControl>) -> IoHandle {
    let state = SHARED.get_or_init(|| {
        let (ui_tx, ui_rx) = unbounded();
        let (cmd_tx, cmd_rx) = unbounded();
        let handle = IoHandle {
            tx: cmd_tx.clone(),
        };
        let pad_stop = Arc::new(StopSignal::new());

        let worker_ui_tx = ui_tx.clone();
        let worker_pad_stop = pad_stop.clone();
        let worker_no_daemon = no_daemon;
        let _ = thread::Builder::new()
            .name("glasskey-io".to_owned())
            .spawn(move || {
                zbus::block_on(worker_loop(
                    worker_no_daemon,
                    cmd_rx,
                    worker_ui_tx,
                    worker_pad_stop,
                ));
            });

        gamepad::spawn_listener(ui_tx.clone(), cmd_tx, pad_stop.clone());
        preview_bridge::spawn(ui_tx.clone(), pad_stop.clone());
        atspi::spawn(ui_tx.clone(), pad_stop.clone());

        SharedState {
            no_daemon,
            control,
            ui_rx: Mutex::new(Some(ui_rx)),
            ui_tx,
            handle,
            pad_stop,
        }
    });
    state.handle.clone()
}

pub fn handle() -> Option<IoHandle> {
    SHARED.get().map(|s| s.handle.clone())
}

pub fn is_no_daemon() -> bool {
    SHARED.get().is_some_and(|s| s.no_daemon)
}

pub fn shutdown_sync() {
    if let Some(state) = SHARED.get() {
        state.pad_stop.stop();
        state.handle.shutdown_sync();
    }
}

pub fn subscription() -> iced::Subscription<Message> {
    iced::Subscription::run(event_stream)
}

fn event_stream() -> impl futures_util::Stream<Item = Message> {
    let maybe_rx = SHARED.get().and_then(|state| {
        state.control.bind_sender(state.ui_tx.clone());
        state.handle.refresh_im();
        state.ui_rx.lock().ok()?.take()
    });
    futures_util::stream::unfold(maybe_rx, |mut maybe_rx| async move {
        let rx = maybe_rx.as_mut()?;
        let msg = rx.next().await?;
        Some((msg, maybe_rx))
    })
}

async fn worker_loop(
    no_daemon: bool,
    mut cmd_rx: UnboundedReceiver<IoCommand>,
    ui_tx: UnboundedSender<Message>,
    pad_stop: Arc<StopSignal>,
) {
    let mut daemon_conn: Option<DaemonProxy<'static>> = None;
    let mut last_status: Option<DaemonStatus> = None;
    let mut intercept_owner = InterceptOwner::None;

    if no_daemon {
        emit_status(&ui_tx, &mut last_status, DaemonStatus::Preview);
    } else {
        emit_status(&ui_tx, &mut last_status, DaemonStatus::Connecting);
        match connect_daemon().await {
            Ok(proxy) => {
                daemon_conn = Some(proxy);
                emit_status(&ui_tx, &mut last_status, DaemonStatus::Online);
            }
            Err(err) => {
                emit_status(&ui_tx, &mut last_status, DaemonStatus::Offline(err));
            }
        }
    }

    let mut session_conn: Option<Connection> = Connection::session().await.ok();
    let mut im_known = if let Some(conn) = session_conn.as_ref() {
        let info = fcitx::fetch_current_im(conn).await;
        let present = info.is_some();
        let _ = ui_tx.unbounded_send(Message::FcitxChanged(info));
        present
    } else {
        let _ = ui_tx.unbounded_send(Message::FcitxChanged(None));
        false
    };

    while let Some(cmd) = cmd_rx.next().await {
        match cmd {
            IoCommand::KeySequence(events) => {
                if !no_daemon {
                    if daemon_conn.is_none() {
                        match connect_daemon().await {
                            Ok(proxy) => {
                                daemon_conn = Some(proxy);
                                emit_status(&ui_tx, &mut last_status, DaemonStatus::Online);
                            }
                            Err(err) => {
                                emit_status(&ui_tx, &mut last_status, DaemonStatus::Offline(err));
                            }
                        }
                    }
                    if let Some(proxy) = daemon_conn.as_ref() {
                        match proxy.key_sequence(events).await {
                            Ok(()) => {
                                emit_status(&ui_tx, &mut last_status, DaemonStatus::Online);
                            }
                            Err(err) => {
                                let text = err.to_string();
                                daemon_conn = None;
                                emit_status(&ui_tx, &mut last_status, DaemonStatus::Offline(text));
                            }
                        }
                    }
                }
                if !im_known {
                    if session_conn.is_none() {
                        session_conn = Connection::session().await.ok();
                    }
                    if let Some(conn) = session_conn.as_ref()
                        && let Some(info) = fcitx::fetch_current_im(conn).await
                    {
                        im_known = true;
                        let _ = ui_tx.unbounded_send(Message::FcitxChanged(Some(info)));
                    }
                }
            }
            IoCommand::AcquireIntercept => {
                if no_daemon {
                    continue;
                }
                if intercept_owner.is_active() {
                    let existing = std::mem::replace(&mut intercept_owner, InterceptOwner::None);
                    intercept_owner = verify_or_reacquire_intercept(
                        existing,
                        &mut daemon_conn,
                        &ui_tx,
                        &mut last_status,
                    )
                    .await;
                } else {
                    intercept_owner =
                        acquire_intercept(&mut daemon_conn, &ui_tx, &mut last_status).await;
                }
            }
            IoCommand::ReleaseIntercept => {
                if !no_daemon && intercept_owner.is_active() {
                    let owner = std::mem::replace(&mut intercept_owner, InterceptOwner::None);
                    release_intercept(owner, &mut daemon_conn).await;
                }
            }
            IoCommand::FcitxRefresh => {
                if session_conn.is_none() {
                    session_conn = Connection::session().await.ok();
                }
                let info = if let Some(conn) = session_conn.as_ref() {
                    fcitx::fetch_current_im(conn).await
                } else {
                    None
                };
                im_known = info.is_some();
                let _ = ui_tx.unbounded_send(Message::FcitxChanged(info));
            }
            IoCommand::FcitxCycle => {
                if session_conn.is_none() {
                    session_conn = Connection::session().await.ok();
                }
                let info = if let Some(conn) = session_conn.as_ref() {
                    fcitx::cycle_input_method(conn).await
                } else {
                    None
                };
                im_known = info.is_some();
                let _ = ui_tx.unbounded_send(Message::FcitxChanged(info));
            }
            IoCommand::Shutdown { done } => {
                pad_stop.stop();
                if !no_daemon {
                    if intercept_owner.is_active() {
                        let owner = std::mem::replace(&mut intercept_owner, InterceptOwner::None);
                        release_intercept(owner, &mut daemon_conn).await;
                    }
                    if daemon_conn.is_none()
                        && let Ok(proxy) = connect_daemon().await
                    {
                        daemon_conn = Some(proxy);
                    }
                    if let Some(proxy) = daemon_conn.as_ref() {
                        let _ = proxy.release_all().await;
                    }
                }
                let _ = done.send(());
                break;
            }
        }
    }
}

async fn verify_or_reacquire_intercept(
    existing: InterceptOwner,
    daemon_conn: &mut Option<DaemonProxy<'static>>,
    ui_tx: &UnboundedSender<Message>,
    last_status: &mut Option<DaemonStatus>,
) -> InterceptOwner {
    match existing {
        InterceptOwner::None => acquire_intercept(daemon_conn, ui_tx, last_status).await,
        InterceptOwner::DeckPanel { proxy, bus_owner } => {
            let conn = proxy.inner().connection().clone();
            let current_owner = current_deckpanel_owner(&conn).await;
            if current_owner.as_deref() == Some(bus_owner.as_str()) {
                // Avoid dropping/re-acquiring (which would emit PropertiesChanged and loop)
                // when the same DeckPanel instance is already keeping InterceptMode == 2.
                if read_intercept_mode(&conn).await == Some(2) {
                    return InterceptOwner::DeckPanel { proxy, bus_owner };
                }
                let _ = proxy.set_input_intercept(false).await;
                if proxy.set_input_intercept(true).await.is_ok() {
                    return InterceptOwner::DeckPanel { proxy, bus_owner };
                }
            }
            // DeckPanel restarted or call failed: drop stale proxy and re-acquire cleanly.
            drop(proxy);
            acquire_intercept(daemon_conn, ui_tx, last_status).await
        }
        InterceptOwner::GlassKeyd => {
            let conn = match daemon_conn
                .as_ref()
                .map(|proxy| proxy.inner().connection().clone())
            {
                Some(conn) => Ok(conn),
                None => Connection::system().await,
            };
            if let Ok(conn) = conn {
                let deckpanel_present = current_deckpanel_owner(&conn).await.is_some();
                if !deckpanel_present && read_intercept_mode(&conn).await == Some(2) {
                    return InterceptOwner::GlassKeyd;
                }
            }
            if let Some(proxy) = daemon_conn.as_ref() {
                let _ = proxy.set_input_intercept(false).await;
            }
            acquire_intercept(daemon_conn, ui_tx, last_status).await
        }
    }
}

async fn read_intercept_mode(conn: &Connection) -> Option<u32> {
    let props = zbus::fdo::PropertiesProxy::builder(conn)
        .destination(gamepad::INPUTPLUMBER_BUS)
        .path(gamepad::INPUTPLUMBER_COMPOSITE_PATH)
        .build()
        .await
        .ok()?;
    let iface = zbus::names::InterfaceName::try_from(gamepad::INPUTPLUMBER_COMPOSITE_IFACE).ok()?;
    let val = props.get(iface, "InterceptMode").await.ok()?;
    u32::try_from(&val).ok()
}

async fn current_deckpanel_owner(conn: &Connection) -> Option<String> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let name = zbus::names::BusName::try_from(DECKPANEL_BUS).ok()?;
    dbus.get_name_owner(name)
        .await
        .ok()
        .map(|owner| owner.to_string())
}

async fn acquire_intercept(
    daemon_conn: &mut Option<DaemonProxy<'static>>,
    ui_tx: &UnboundedSender<Message>,
    last_status: &mut Option<DaemonStatus>,
) -> InterceptOwner {
    // 1. Prefer DeckPanel's daemon so intercept ownership is shared cleanly.
    // Reuse daemon_conn's system connection when available; either way, retain the
    // proxy in InterceptOwner::DeckPanel so its D-Bus unique sender name stays alive
    // until release_intercept() runs (avoiding NameOwnerChanged premature cleanup).
    let system_conn = match daemon_conn
        .as_ref()
        .map(|proxy| proxy.inner().connection().clone())
    {
        Some(conn) => Ok(conn),
        None => Connection::system().await,
    };
    if let Ok(conn) = system_conn
        && let Some(bus_owner) = current_deckpanel_owner(&conn).await
        && let Ok(proxy) = DeckPanelDaemonProxy::builder(&conn)
            .destination(DECKPANEL_BUS)
            .path(DECKPANEL_OBJECT_PATH)
            .build()
            .await
        && proxy.set_input_intercept(true).await.is_ok()
    {
        return InterceptOwner::DeckPanel { proxy, bus_owner };
    }

    // 2. Fall back to glasskeyd's own reference-counted InputPlumber intercept.
    if daemon_conn.is_none() {
        match connect_daemon().await {
            Ok(proxy) => {
                *daemon_conn = Some(proxy);
                emit_status(ui_tx, last_status, DaemonStatus::Online);
            }
            Err(err) => {
                emit_status(ui_tx, last_status, DaemonStatus::Offline(err));
                return InterceptOwner::None;
            }
        }
    }
    if let Some(proxy) = daemon_conn.as_ref()
        && proxy.set_input_intercept(true).await.is_ok()
    {
        return InterceptOwner::GlassKeyd;
    }
    InterceptOwner::None
}

async fn release_intercept(
    owner: InterceptOwner,
    daemon_conn: &mut Option<DaemonProxy<'static>>,
) {
    match owner {
        InterceptOwner::None => {}
        InterceptOwner::DeckPanel { proxy, .. } => {
            let _ = proxy.set_input_intercept(false).await;
            drop(proxy);
        }
        InterceptOwner::GlassKeyd => {
            if daemon_conn.is_none()
                && let Ok(proxy) = connect_daemon().await
            {
                *daemon_conn = Some(proxy);
            }
            if let Some(proxy) = daemon_conn.as_ref() {
                let _ = proxy.set_input_intercept(false).await;
            }
        }
    }
}

async fn connect_daemon() -> Result<DaemonProxy<'static>, String> {
    let conn = Connection::system()
        .await
        .map_err(|err| format!("system bus unavailable: {err}"))?;
    let proxy = DaemonProxy::new(&conn)
        .await
        .map_err(|err| format!("glasskeyd proxy error: {err}"))?;
    let dbus = zbus::fdo::DBusProxy::new(&conn)
        .await
        .map_err(|err| format!("dbus proxy error: {err}"))?;
    let name = zbus::names::BusName::try_from(glasskey_ipc::BUS_NAME)
        .expect("BUS_NAME must be a valid well-known D-Bus name");
    let running = dbus
        .name_has_owner(name)
        .await
        .map_err(|err| format!("cannot check glasskeyd status: {err}"))?;
    if !running {
        return Err("glasskeyd is offline".to_owned());
    }
    Ok(proxy)
}

fn emit_status(
    ui_tx: &UnboundedSender<Message>,
    last: &mut Option<DaemonStatus>,
    next: DaemonStatus,
) {
    if last.as_ref() != Some(&next) {
        *last = Some(next.clone());
        let _ = ui_tx.unbounded_send(Message::DaemonStatus(next));
    }
}
