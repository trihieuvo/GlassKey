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
    fcitx,
    message::{DaemonStatus, Message},
    single::UiControl,
};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub enum IoCommand {
    KeySequence(Vec<(u16, bool)>),
    FcitxRefresh,
    FcitxCycle,
    Shutdown { done: mpsc::Sender<()> },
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
}

static SHARED: OnceLock<SharedState> = OnceLock::new();

/// Initializes the background IPC worker once at startup.
pub fn init(no_daemon: bool, control: Arc<UiControl>) -> IoHandle {
    let state = SHARED.get_or_init(|| {
        let (ui_tx, ui_rx) = unbounded();
        let (cmd_tx, cmd_rx) = unbounded();
        let handle = IoHandle { tx: cmd_tx };

        let worker_ui_tx = ui_tx.clone();
        let worker_no_daemon = no_daemon;
        let _ = thread::Builder::new()
            .name("glasskey-io".to_owned())
            .spawn(move || {
                zbus::block_on(worker_loop(worker_no_daemon, cmd_rx, worker_ui_tx));
            });

        SharedState {
            no_daemon,
            control,
            ui_rx: Mutex::new(Some(ui_rx)),
            ui_tx,
            handle,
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
) {
    let mut daemon_conn: Option<DaemonProxy<'static>> = None;
    let mut last_status: Option<DaemonStatus> = None;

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
    if let Some(conn) = session_conn.as_ref() {
        let info = fcitx::fetch_current_im(conn).await;
        let _ = ui_tx.unbounded_send(Message::FcitxChanged(info));
    } else {
        let _ = ui_tx.unbounded_send(Message::FcitxChanged(None));
    }

    while let Some(cmd) = cmd_rx.next().await {
        match cmd {
            IoCommand::KeySequence(events) => {
                if no_daemon {
                    continue;
                }
                if daemon_conn.is_none() {
                    match connect_daemon().await {
                        Ok(proxy) => {
                            daemon_conn = Some(proxy);
                            emit_status(&ui_tx, &mut last_status, DaemonStatus::Online);
                        }
                        Err(err) => {
                            emit_status(&ui_tx, &mut last_status, DaemonStatus::Offline(err));
                            continue;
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
            IoCommand::FcitxRefresh => {
                if session_conn.is_none() {
                    session_conn = Connection::session().await.ok();
                }
                let info = if let Some(conn) = session_conn.as_ref() {
                    fcitx::fetch_current_im(conn).await
                } else {
                    None
                };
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
                let _ = ui_tx.unbounded_send(Message::FcitxChanged(info));
            }
            IoCommand::Shutdown { done } => {
                if !no_daemon {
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
