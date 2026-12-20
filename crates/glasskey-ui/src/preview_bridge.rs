//! Unix-datagram listener for the optional Fcitx5 GlassKey bridge addon.
//!
//! Protocol: 1-byte kind (`P` preedit, `C` commit, `R` reset) followed by a
//! big-endian `u32` byte length and that many UTF-8 bytes.

use std::{
    path::PathBuf,
    sync::Arc,
    thread,
    time::Duration,
};

use futures_channel::mpsc::UnboundedSender;

use crate::{
    gamepad::StopSignal,
    message::{BridgeEvent, Message},
};

const MAX_PACKET: usize = 32 * 1024;

pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("glasskey-preview.sock");
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/run/user/{uid}")).join("glasskey-preview.sock")
}

/// Decodes a datagram packet from the Fcitx5 bridge addon.
pub fn decode_packet(bytes: &[u8]) -> Option<BridgeEvent> {
    if bytes.len() < 5 || bytes.len() > MAX_PACKET {
        return None;
    }
    let kind = bytes[0];
    let len = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize;
    if bytes.len() != 5 + len {
        return None;
    }
    let text = std::str::from_utf8(&bytes[5..]).ok()?.to_owned();
    match kind {
        b'P' => Some(BridgeEvent::Preedit(text)),
        b'C' => Some(BridgeEvent::Commit(text)),
        b'R' => Some(BridgeEvent::Reset),
        _ => None,
    }
}

pub fn spawn(ui_tx: UnboundedSender<Message>, stop: Arc<StopSignal>) {
    let _ = thread::Builder::new()
        .name("glasskey-preview-bridge".to_owned())
        .spawn(move || {
            let path = socket_path();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::remove_file(&path);
            let socket = match std::os::unix::net::UnixDatagram::bind(&path) {
                Ok(socket) => socket,
                Err(error) => {
                    eprintln!(
                        "glasskey-ui: preview bridge socket {} unavailable: {error}",
                        path.display()
                    );
                    return;
                }
            };
            let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; MAX_PACKET];
            while !stop.is_stopped() {
                match socket.recv(&mut buf) {
                    Ok(n) => {
                        if let Some(event) = decode_packet(&buf[..n])
                            && ui_tx.unbounded_send(Message::PreviewBridge(event)).is_err()
                        {
                            break;
                        }
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
            let _ = std::fs::remove_file(&path);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(kind: u8, text: &str) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend_from_slice(&(text.len() as u32).to_be_bytes());
        out.extend_from_slice(text.as_bytes());
        out
    }

    #[test]
    fn decodes_all_bridge_packet_kinds() {
        assert_eq!(
            decode_packet(&encode(b'P', "tiếng")),
            Some(BridgeEvent::Preedit("tiếng".into()))
        );
        assert_eq!(
            decode_packet(&encode(b'C', "chào ")),
            Some(BridgeEvent::Commit("chào ".into()))
        );
        assert_eq!(
            decode_packet(&encode(b'R', "")),
            Some(BridgeEvent::Reset)
        );
    }

    #[test]
    fn rejects_malformed_and_truncated_packets() {
        assert_eq!(decode_packet(&[]), None);
        assert_eq!(decode_packet(&[b'P', 0, 0]), None);
        assert_eq!(decode_packet(&encode(b'X', "abc")), None);
        let mut bad = encode(b'P', "abc");
        bad.pop();
        assert_eq!(decode_packet(&bad), None);
    }
}
