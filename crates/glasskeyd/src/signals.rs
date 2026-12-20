//! Shutdown signal handling and D-Bus `NameOwnerChanged` watcher.

use std::{io, sync::Arc, time::Duration};

use futures_channel::oneshot;
use futures_util::stream::StreamExt;
use zbus::{Connection, MatchRule, MessageStream, message::Type as MessageType};

use crate::service::Service;

/// Blocks `SIGTERM` and `SIGINT` on the calling thread before runtime threads spawn.
pub fn block_shutdown_signals() -> io::Result<()> {
    let set = shutdown_signal_set();
    let rc = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    Ok(())
}

fn shutdown_signal_set() -> libc::sigset_t {
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
    }
    set
}

/// Resolves when `SIGTERM` or `SIGINT` is received.
pub fn shutdown_signal() -> impl std::future::Future<Output = ()> + Send + 'static {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let set = shutdown_signal_set();
        unsafe {
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        }
        loop {
            let mut sig: libc::c_int = 0;
            let rc = unsafe { libc::sigwait(&set, &mut sig) };
            if rc != 0 {
                break;
            }
            if sig == libc::SIGTERM || sig == libc::SIGINT {
                let _ = tx.send(());
                break;
            }
        }
    });
    async move {
        let _ = rx.await;
    }
}

/// Watches `org.freedesktop.DBus.NameOwnerChanged` and releases any keys held by
/// disconnected callers, retrying with bounded backoff on transient errors.
pub async fn watch_name_owner_changed(service: Arc<Service>, conn: Connection) {
    const INITIAL_BACKOFF: Duration = Duration::from_millis(500);
    const MAX_BACKOFF: Duration = Duration::from_secs(2);

    let mut backoff = INITIAL_BACKOFF;
    loop {
        match watch_name_owner_changed_once(&service, &conn).await {
            Ok(()) => {
                eprintln!("glasskeyd: NameOwnerChanged stream ended; restarting watcher");
                backoff = INITIAL_BACKOFF;
            }
            Err(err) => {
                eprintln!(
                    "glasskeyd: NameOwnerChanged watcher: {err}; retrying in {} ms",
                    backoff.as_millis()
                );
            }
        }
        async_sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn async_sleep(duration: Duration) {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(duration);
        let _ = tx.send(());
    });
    let _ = rx.await;
}

async fn watch_name_owner_changed_once(service: &Service, conn: &Connection) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .build()?;
    let mut stream = MessageStream::for_match_rule(rule, conn, None).await?;
    while let Some(message) = stream.next().await {
        let message = message?;
        let Ok((name, _old_owner, new_owner)) =
            message.body().deserialize::<(String, String, String)>()
        else {
            continue;
        };
        if new_owner.is_empty() {
            if let Err(err) = service.on_sender_disconnected(&name) {
                eprintln!(
                    "glasskeyd: releasing keys for disconnected client {name} failed: {err}"
                );
            }
            match service.release_intercept_owner(&name).await {
                Ok(true) => {}
                Ok(false) => {}
                Err(err) => eprintln!(
                    "glasskeyd: restoring intercept mode for disconnected client {name} failed: {err}"
                ),
            }
        }
    }
    Ok(())
}
