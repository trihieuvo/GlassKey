//! Small traits separating authorization and `/dev/uinput` I/O for unit testing.

use std::{future::Future, io, pin::Pin};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Checks whether a D-Bus caller may inject virtual keyboard events.
pub trait AuthBackend: Send + Sync {
    fn authorize<'a>(&'a self, sender: &'a str) -> BoxFuture<'a, bool>;
}

/// Low-level virtual keyboard sink emitting `(evdev_keycode, pressed)` events.
pub trait KeyDevice: Send + Sync {
    fn emit_events(&self, events: &[(u16, bool)]) -> io::Result<()>;
}
