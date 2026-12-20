//! Best-effort AT-SPI focused editable text reader (Rust/D-Bus, no C deps).
//!
//! Runs on a dedicated background thread, polls the focused editable node's
//! text and caret, and falls back silently whenever accessibility is disabled,
//! an app does not expose its web/Electron tree, or a call times out.

use std::{
    collections::VecDeque,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use futures_channel::mpsc::UnboundedSender;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Proxy};

use crate::{
    gamepad::StopSignal,
    message::{AtspiSnapshot, Message},
};

const A11Y_BUS_SERVICE: &str = "org.a11y.Bus";
const A11Y_BUS_PATH: &str = "/org/a11y/bus";
const REGISTRY_SERVICE: &str = "org.a11y.atspi.Registry";
const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const TEXT_IFACE: &str = "org.a11y.atspi.Text";

const STATE_EDITABLE: u32 = 7;
const STATE_FOCUSED: u32 = 12;

const MAX_NODES_PER_SCAN: usize = 500;
const SCAN_BUDGET: Duration = Duration::from_millis(900);
const MAX_CHILDREN_PER_NODE: i32 = 256;
const MAX_TEXT_CHARS: usize = 600;

#[inline]
fn state_bit(states: &[u32], bit: u32) -> bool {
    let word = (bit / 32) as usize;
    let offset = bit % 32;
    states
        .get(word)
        .is_some_and(|value| (value & (1u32 << offset)) != 0)
}

fn trim_around_caret(text: &str, caret: usize) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_TEXT_CHARS {
        return (text.to_owned(), caret.min(chars.len()));
    }
    let caret = caret.min(chars.len());
    let before = 360.min(caret);
    let after = 240.min(chars.len().saturating_sub(caret));
    let start = caret - before;
    let end = caret + after;
    let slice: String = chars[start..end].iter().collect();
    (slice, caret - start)
}

struct Poller {
    conn: Option<Connection>,
    known: Option<(String, String)>,
    preferred_app: Option<(String, String)>,
    last_sent: Option<Option<AtspiSnapshot>>,
}

impl Poller {
    fn new() -> Self {
        Self {
            conn: None,
            known: None,
            preferred_app: None,
            last_sent: None,
        }
    }

    async fn ensure_connection(&mut self) -> Option<Connection> {
        if let Some(conn) = self.conn.as_ref()
            && !conn.is_closed()
        {
            return Some(conn.clone());
        }
        self.conn = None;
        let session = Connection::session().await.ok()?;
        let bus = Proxy::new_owned(
            session,
            A11Y_BUS_SERVICE.to_owned(),
            A11Y_BUS_PATH.to_owned(),
            A11Y_BUS_SERVICE.to_owned(),
        )
        .await
        .ok()?;
        let address: String = bus.call("GetAddress", &()).await.ok()?;
        let conn = zbus::connection::Builder::address(address.as_str())
            .method_timeout(Duration::from_millis(250))
            .build()
            .await
            .ok()?;
        self.conn = Some(conn.clone());
        Some(conn)
    }

    async fn accessible_call<R>(
        conn: &Connection,
        dest: &str,
        path: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::DynamicType),
    ) -> Option<R>
    where
        R: serde::de::DeserializeOwned + zbus::Type,
    {
        let proxy = Proxy::new_owned(
            conn.clone(),
            dest.to_owned(),
            path.to_owned(),
            ACCESSIBLE_IFACE.to_owned(),
        )
        .await
        .ok()?;
        proxy.call(method, body).await.ok()
    }

    async fn state(conn: &Connection, dest: &str, path: &str) -> Option<Vec<u32>> {
        Self::accessible_call(conn, dest, path, "GetState", &()).await
    }

    async fn child_count(conn: &Connection, dest: &str, path: &str) -> Option<i32> {
        let proxy = Proxy::new_owned(
            conn.clone(),
            dest.to_owned(),
            path.to_owned(),
            "org.freedesktop.DBus.Properties".to_owned(),
        )
        .await
        .ok()?;
        let value: OwnedVariant = proxy
            .call(
                "Get",
                &(ACCESSIBLE_IFACE, "ChildCount"),
            )
            .await
            .ok()?;
        i32::try_from(value).ok()
    }

    async fn children(
        conn: &Connection,
        dest: &str,
        path: &str,
    ) -> Option<Vec<(String, OwnedObjectPath)>> {
        Self::accessible_call(conn, dest, path, "GetChildren", &()).await
    }

    async fn role_name(conn: &Connection, dest: &str, path: &str) -> Option<String> {
        Self::accessible_call(conn, dest, path, "GetRoleName", &()).await
    }

    async fn read_focused_text(
        conn: &Connection,
        dest: &str,
        path: &str,
    ) -> Option<AtspiSnapshot> {
        let text_proxy = Proxy::new_owned(
            conn.clone(),
            dest.to_owned(),
            path.to_owned(),
            TEXT_IFACE.to_owned(),
        )
        .await
        .ok()?;
        let full_text: String = text_proxy
            .call("GetText", &(0i32, -1i32))
            .await
            .ok()?;
        let caret_raw: i32 = text_proxy.call("GetCaretOffset", &()).await.ok()?;
        let caret = caret_raw.max(0) as usize;
        let role = Self::role_name(conn, dest, path).await.unwrap_or_default();
        let password = role.to_ascii_lowercase().contains("password");
        if full_text.is_empty() {
            return Some(AtspiSnapshot {
                text: full_text,
                caret: 0,
                password,
            });
        }
        let char_len = full_text.chars().count();
        let caret = caret.min(char_len);
        let (text, caret) = trim_around_caret(&full_text, caret);
        Some(AtspiSnapshot {
            text,
            caret,
            password,
        })
    }

    async fn poll_once(&mut self) -> Option<AtspiSnapshot> {
        let conn = self.ensure_connection().await?;

        // Fast path: re-check the previously focused editable node.
        if let Some((dest, path)) = self.known.clone() {
            if let Some(states) = Self::state(&conn, &dest, &path).await
                && state_bit(&states, STATE_FOCUSED)
                && state_bit(&states, STATE_EDITABLE)
                && let Some(snap) = Self::read_focused_text(&conn, &dest, &path).await
            {
                return Some(snap);
            }
            self.known = None;
        }

        let root_proxy = Proxy::new_owned(
            conn.clone(),
            REGISTRY_SERVICE.to_owned(),
            ROOT_PATH.to_owned(),
            ACCESSIBLE_IFACE.to_owned(),
        )
        .await
        .ok()?;
        let apps: Vec<(String, OwnedObjectPath)> =
            root_proxy.call("GetChildren", &()).await.ok()?;
        let mut ordered: Vec<(String, String)> = apps
            .into_iter()
            .map(|(dest, path)| (dest, path.to_string()))
            .collect();
        if let Some(preferred) = self.preferred_app.clone()
            && let Some(pos) = ordered.iter().position(|item| item == &preferred)
        {
            let app = ordered.remove(pos);
            ordered.insert(0, app);
        }

        let started = Instant::now();
        let mut budget = MAX_NODES_PER_SCAN;
        for (dest, root_path) in ordered {
            if budget == 0 || started.elapsed() >= SCAN_BUDGET {
                break;
            }
            if let Some((node, snap)) =
                scan_app_pairs(&conn, &dest, &root_path, &mut budget, started).await
            {
                self.known = Some(node.clone());
                self.preferred_app = Some((dest, root_path));
                return Some(snap);
            }
        }
        None
    }

    fn poll_blocking(&mut self) -> Option<AtspiSnapshot> {
        zbus::block_on(self.poll_once())
    }
}

async fn scan_app_pairs(
    conn: &Connection,
    dest: &str,
    root_path: &str,
    budget: &mut usize,
    started: Instant,
) -> Option<((String, String), AtspiSnapshot)> {
    let mut queue: VecDeque<(String, String)> = VecDeque::new();
    queue.push_back((dest.to_owned(), root_path.to_owned()));
    while let Some((node_dest, path)) = queue.pop_front() {
        if *budget == 0 || started.elapsed() >= SCAN_BUDGET {
            break;
        }
        *budget = budget.saturating_sub(1);
        let Some(states) = Poller::state(conn, &node_dest, &path).await else {
            continue;
        };
        let focused = state_bit(&states, STATE_FOCUSED);
        let editable = state_bit(&states, STATE_EDITABLE);
        if focused
            && editable
            && let Some(snap) = Poller::read_focused_text(conn, &node_dest, &path).await
        {
            return Some(((node_dest, path), snap));
        }
        let Some(count) = Poller::child_count(conn, &node_dest, &path).await else {
            continue;
        };
        if count <= 0 || count > MAX_CHILDREN_PER_NODE {
            continue;
        }
        let Some(children) = Poller::children(conn, &node_dest, &path).await else {
            continue;
        };
        for (child_dest, child_path) in children.into_iter().take(MAX_CHILDREN_PER_NODE as usize) {
            let child_dest = if child_dest.is_empty() {
                node_dest.clone()
            } else {
                child_dest
            };
            queue.push_back((child_dest, child_path.to_string()));
        }
    }
    None
}

pub fn spawn(ui_tx: UnboundedSender<Message>, stop: Arc<StopSignal>) {
    let _ = thread::Builder::new()
        .name("glasskey-atspi".to_owned())
        .spawn(move || {
            let mut poller = Poller::new();
            let mut idle_rounds: u32 = 0;
            while !stop.is_stopped() {
                let snap = poller.poll_blocking();
                let delay_ms = match &snap {
                    Some(_) => {
                        idle_rounds = 0;
                        250
                    }
                    None => {
                        idle_rounds = (idle_rounds + 1).min(10);
                        300 + 250 * idle_rounds
                    }
                };
                if poller.last_sent.as_ref() != Some(&snap) {
                    poller.last_sent = Some(snap.clone());
                    if ui_tx.unbounded_send(Message::AtspiPreview(snap)).is_err() {
                        break;
                    }
                }
                let mut slept = 0;
                while slept < delay_ms {
                    if stop.is_stopped() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(50));
                    slept += 50;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_atspi_state_bits() {
        let states = [1u32 << 7 | 1u32 << 12];
        assert!(state_bit(&states, STATE_EDITABLE));
        assert!(state_bit(&states, STATE_FOCUSED));
        assert!(!state_bit(&states, 13));
        assert!(!state_bit(&[], STATE_FOCUSED));
    }

    #[test]
    fn trims_long_text_around_caret() {
        let text: String = ('a'..='z').cycle().take(2000).collect();
        let (trimmed, caret) = trim_around_caret(&text, 1000);
        assert_eq!(trimmed.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(caret, 360);
        assert_eq!(
            trimmed.chars().nth(caret),
            Some(text.chars().nth(1000).unwrap())
        );
    }
}
