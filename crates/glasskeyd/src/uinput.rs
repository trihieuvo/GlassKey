//! Persistent Linux `/dev/uinput` virtual keyboard using direct kernel ioctls.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    sync::Mutex,
    thread,
    time::Duration,
};

use glasskey_core::all_supported_keycodes;

use crate::traits::KeyDevice;

const UINPUT_PATH: &str = "/dev/uinput";

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_REPORT: u16 = 0;

const BUS_VIRTUAL: u16 = 0x06;
const UINPUT_MAX_NAME_SIZE: usize = 80;
const DEVICE_NAME: &[u8] = b"GlassKey Virtual Keyboard";

/// Delay after lazy creation so udev/libinput finishes registering the keyboard.
const LAZY_SETTLE: Duration = Duration::from_millis(150);
/// Brief pause between an immediate press and release of the same key.
const SAME_KEY_HOLD: Duration = Duration::from_millis(4);

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; UINPUT_MAX_NAME_SIZE],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputEvent {
    time: libc::timeval,
    type_: u16,
    code: u16,
    value: i32,
}

struct UinputKeyboard {
    file: File,
}

impl UinputKeyboard {
    fn open() -> io::Result<Self> {
        let file = OpenOptions::new().write(true).open(UINPUT_PATH)?;
        let fd = file.as_raw_fd();

        ioctl_int(fd, UI_SET_EVBIT, libc::c_int::from(EV_KEY))?;
        // Register all supported GlassKey keycodes so systemd-udevd tags this
        // device with ID_INPUT_KEYBOARD=1 and Wayland/X11 compositors accept it.
        for &code in all_supported_keycodes() {
            ioctl_int(fd, UI_SET_KEYBIT, libc::c_int::from(code))?;
        }

        let mut name = [0u8; UINPUT_MAX_NAME_SIZE];
        name[..DEVICE_NAME.len()].copy_from_slice(DEVICE_NAME);
        let setup = UinputSetup {
            id: InputId {
                bustype: BUS_VIRTUAL,
                vendor: 0x1234,
                product: 0x474b,
                version: 1,
            },
            name,
            ff_effects_max: 0,
        };
        ioctl_ptr(fd, UI_DEV_SETUP, &setup)?;
        ioctl_none(fd, UI_DEV_CREATE)?;

        Ok(Self { file })
    }

    fn emit(&mut self, type_: u16, code: u16, value: i32) -> io::Result<()> {
        let event = InputEvent {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_,
            code,
            value,
        };
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&event as *const InputEvent).cast::<u8>(),
                std::mem::size_of::<InputEvent>(),
            )
        };
        self.file.write_all(bytes)
    }

    fn emit_sequence(&mut self, events: &[(u16, bool)]) -> io::Result<()> {
        let mut prev: Option<(u16, bool)> = None;
        for &(code, pressed) in events {
            if let Some((prev_code, true)) = prev
                && prev_code == code
                && !pressed
            {
                thread::sleep(SAME_KEY_HOLD);
            }
            self.emit(EV_KEY, code, i32::from(pressed))?;
            self.emit(EV_SYN, SYN_REPORT, 0)?;
            prev = Some((code, pressed));
        }
        Ok(())
    }
}

impl Drop for UinputKeyboard {
    fn drop(&mut self) {
        let _ = ioctl_none(self.file.as_raw_fd(), UI_DEV_DESTROY);
    }
}

fn ioctl_int(fd: libc::c_int, request: libc::c_ulong, value: libc::c_int) -> io::Result<()> {
    let rc = unsafe { libc::ioctl(fd, request, value) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ioctl_ptr<T>(fd: libc::c_int, request: libc::c_ulong, value: &T) -> io::Result<()> {
    let rc = unsafe { libc::ioctl(fd, request, value as *const T) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ioctl_none(fd: libc::c_int, request: libc::c_ulong) -> io::Result<()> {
    let rc = unsafe { libc::ioctl(fd, request) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Persistent virtual keyboard kept open for the daemon lifetime so key events
/// have no udev/libinput enumeration lag.
pub struct UinputKeyDevice {
    device: Mutex<Option<UinputKeyboard>>,
}

impl UinputKeyDevice {
    pub fn new() -> Self {
        let device = match UinputKeyboard::open() {
            Ok(device) => Some(device),
            Err(err) => {
                eprintln!("glasskeyd: /dev/uinput unavailable at startup: {err}");
                None
            }
        };
        Self {
            device: Mutex::new(device),
        }
    }
}

impl KeyDevice for UinputKeyDevice {
    fn emit_events(&self, events: &[(u16, bool)]) -> io::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut guard = self
            .device
            .lock()
            .map_err(|_| io::Error::other("uinput lock poisoned"))?;
        if guard.is_none() {
            let device = UinputKeyboard::open()?;
            *guard = Some(device);
            thread::sleep(LAZY_SETTLE);
        }
        let result = guard
            .as_mut()
            .expect("device initialized above")
            .emit_sequence(events);
        if result.is_err() {
            // Drop and reopen on next call if the fd went bad.
            *guard = None;
        }
        result
    }
}

/// No-op device used in `--session-bus` runs.
pub struct FakeKeyDevice;

impl KeyDevice for FakeKeyDevice {
    fn emit_events(&self, _events: &[(u16, bool)]) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uinput_structs_match_linux_abi() {
        assert_eq!(std::mem::size_of::<UinputSetup>(), 92);
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
        const { assert!(DEVICE_NAME.len() < UINPUT_MAX_NAME_SIZE) };
    }
}
