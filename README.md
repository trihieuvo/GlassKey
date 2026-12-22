# GlassKey

**A native, Optical Liquid Glass virtual keyboard for Linux handhelds and desktops, written in Rust.**

[![Rust](https://img.shields.io/badge/Rust-Edition%202024-orange.svg)](https://www.rust-lang.org/)
[![Wayland](https://img.shields.io/badge/Wayland-wlr--layer--shell-blue.svg)](https://wayland.app/protocols/wlr-layer-shell-unstable-v1)
[![UI](https://img.shields.io/badge/UI-Iced%200.14%20%2B%20Optical%20Liquid%20Glass-white.svg)](https://iced.rs/)
[![Arch Linux](https://img.shields.io/badge/Arch%20Linux-PKGBUILD%20included-1793d1.svg)](packaging/arch/PKGBUILD)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

GlassKey is an on-demand on-screen keyboard designed for handheld PCs (such as the ASUS ROG Ally) and touch-enabled Linux desktops. It renders a pure achromatic **Optical Liquid Glass** overlay (`KeyboardInteractivity::None`, so it never steals focus from your active app or game) and injects real Linux kernel input events through a privilege-separated `/dev/uinput` daemon—working seamlessly across Wayland apps, XWayland, full-screen games, terminals, shortcuts, and input method frameworks like **`fcitx5`** (including Vietnamese Telex/VNI via `fcitx5-lotus`).

<p align="center">
  <img src="docs/screenshots/glasskey-handheld.png" alt="GlassKey Optical Liquid Glass virtual keyboard with live Vietnamese preview bar on ROG Ally eDP-1" width="760" />
</p>

---

## Highlights

- **Pure Achromatic Optical Liquid Glass UI**
  - Matches the visual language of companion project **[DeckPanel](https://github.com/trihieuvo/DeckPanel)**: crisp concentric radii, directional `1.25 px` pure-white specular bevel rims, zero neon/blue color bias, and real compositor blur via standard Wayland `ext_background_effect_manager_v1`.
  - **Portable across DEs, WMs, and VMs:** Renders via `wgpu` (Vulkan/GL) with automatic `tiny-skia` CPU fallback and high-contrast obsidian glass tint when blur is unavailable. Uses `wlr-layer-shell` on KDE Plasma / wlroots / Hyprland / Sway / Niri and automatically falls back to a floating window on GNOME, X11, or VMs.
- **True Full-Width Responsive 5-Row Layout**
  - Every row in both **`ABC`** and **`SYM & Fn`** layers sums to an exact 150-unit proportional grid (`Length::FillPortion`), spanning edge-to-edge cleanly at any resolution or DPI scaling factor.
  - **Main (`ABC`) layer:** full number row (`~` through `Backspace`), QWERTY + brackets, `Tab`, `Caps`, `Shift`, `Ctrl`, `Super`, `Alt`, `Esc`, `Space`, arrow cluster, and top-right secondary shift hints.
  - **Symbol & Function (`SYM & Fn`) layer:** `F1`–`F12`, direct shifted symbols (`! @ # $ % ^ & * ( ) _ + { } | : " < > ?`), navigation keys (`Home`, `End`, `PgUp`, `PgDn`, `Del`, `Ins`, `PrtSc`), and one-tap desktop chords (`Copy`, `Paste`, `Cut`, `Undo`, `Sel All`, `Alt+Tab`).
- **Real Kernel `/dev/uinput` Input + `fcitx5` Integration**
  - Keys are injected at the Linux evdev layer (`GlassKey Virtual Keyboard`, `ID_INPUT_KEYBOARD=1`), so input flows naturally into Wayland clients, XWayland, terminals, keyboard shortcuts, games, and **`fcitx5`**.
  - Built-in **`fcitx5` indicator & switcher pill** (`EN · US` / `VI · lotus`, etc.) over `org.fcitx.Fcitx.Controller1`—gracefully hidden when `fcitx5` is not installed.
- **SteamOS-Style Gamepad Typing & Touch Ergonomics**
  - **Full controller support (`A / B / X / Y / LB / RB / LT / RT / Start / Select / D-Pad / Left Stick`):** Pure achromatic **Focus Mode C** cursor starts centered on `g`, glides smoothly with hold-to-repeat navigation (`320 ms` / `95 ms`), hides automatically on touch input, and snaps back on any controller press.
  - **Zero input bleed into games:** Automatically acquires InputPlumber `InterceptMode = 2` (sharing ownership cleanly with `deckpaneld`, or via `glasskeyd`'s built-in fallback) and restores `InterceptMode` on close or crash. Automatically falls back to standard Linux `/dev/input/js*` on desktops and VMs without InputPlumber.
  - **Press-and-hold auto-repeat** (`380 ms` initial delay, `55 ms` repeat interval, multi-touch safe) on `Backspace`, `Delete`, `Space`, arrows, and gamepad `X`/`Y`/`A`.
  - **Sticky modifiers** (`Shift`, `Ctrl`, `Alt`, `Super`): single tap for one-shot modifier, double-tap within `450 ms` to lock, slow second tap to cancel.
  - **Smart handheld monitor targeting (`--output handheld`):** automatically targets the built-in handheld panel (`eDP-*`, `DSI-*`, `LVDS-*`) even when an external monitor is connected, and falls back silently to the active output on desktops and VMs.
- **Live Input Preview Bar (40 px, Vietnamese preedit aware)**
  - A frosted glass strip above the toolbar shows the last part of the focused field, including text covered by the keyboard, with a live caret and underlined composing **preedit** (e.g. `tiếng`, `người`).
  - Three-layer text source with graceful fallback:
    1. **Exact Fcitx5 bridge** (`glasskey-bridge`, thin C++ ABI shim for Fcitx5 → Unix datagram socket) streams the real `UpdatePreedit` / `CommitString` events from `fcitx5` + `lotus`.
    2. **AT-SPI reader (pure Rust)** reads the focused editable field's existing text and caret (including text that was already in the input box); password fields are masked as `•`.
    3. **Local shadow IME** reproduces Telex/VNI (including Vietnamese diacritics and tone placement) from GlassKey key presses whenever neither source is available.
  - Preview updates stay completely local in RAM and exit with the UI process.
- **Zero-RAM-When-Closed Lifecycle**
  - Single-instance toggle over session D-Bus (`io.github.glasskey.UI1`): calling `glasskey-ui --toggle` shows the keyboard if hidden, or cleanly releases all held keys and exits the UI process back to **0 MB RAM** when closed.
- **Privilege Separation & Safety**
  - Only the tiny `glasskeyd` daemon holds `/dev/uinput` access, validating every D-Bus request through **Polkit** (`io.github.glasskey.inject`) and a strict 82-key allowlist.
  - Tracks pressed keys per D-Bus client and automatically releases orphaned keys on `NameOwnerChanged` if a UI process crashes or disconnects.


### Optical Liquid Glass Shader (`wgpu` WGSL)

On the GPU (`wgpu`) layer-shell backend every glass surface is painted by one fragment shader ([`crates/glasskey-ui/src/glass.rs`](crates/glasskey-ui/src/glass.rs)), with optics adapted from the MIT-licensed [bilalgursen/liquid-glass](https://github.com/bilalgursen/liquid-glass). `glass.rs`, `surface.rs` and `backdrop.rs` are identical in GlassKey and DeckPanel.

- **Clear but readable:** instead of laying a milky tint over the backdrop, each material remaps its brightness into a narrow range and keeps (boosts) its colour. The tone follows what is behind: bright wallpaper gives light glass with dark ink, dark wallpaper gives dark glass with white ink.
- **Edge optics:** rounded bezel refraction with a little dispersion, a rim lit from the upper left, frost that sharpens towards the edge, and a soft shadow.
- **Press and focus motion:** keys type and light up the moment they are touched and stay lit while held; the gamepad cursor glides to the next key in about 0.15 s; the keyboard slides in from the bottom edge once the picture behind it is ready, and back out when closed ([`surface.rs`](crates/glasskey-ui/src/surface.rs)). Frames are only drawn while something moves.
- **Real backdrop capture on KDE Plasma/KWin:** once per open, the screen hosting the overlay is captured through `org.kde.KWin.ScreenShot2` (async, off the UI thread; KWin hides the caller's own windows). The picture is not live: what changes behind an open overlay is not reflected.
- **Automatic fallback:** without capture (GNOME, X11, VMs, gamescope, `GLASSKEY_NO_CAPTURE=1`) the glass is a translucent tint over the compositor's blur. On CPU `tiny-skia` the plain Iced theme is used.
- Tuning: `GLASS_TONE=light|dark` forces the tone; `GLASS_SLOWMO=8` slows every glass animation down 8×; `GLASS_MOTION=0|1` turns motion off or on (by default it is off when Plasma's animation speed is set to instant).

---

## Architecture

```mermaid
flowchart LR
    Trigger["Armoury Crate Long-Press (DeckPanel) / Shortcut / CLI"] -->|"glasskey-ui --toggle"| UI["glasskey-ui (User • Iced 0.14 • wlr-layer-shell)"]
    UI <-->|"Session D-Bus\nio.github.glasskey.UI1"| Single["Single-Instance Toggle"]
    UI <-->|"Session D-Bus\norg.fcitx.Fcitx.Controller1"| Fcitx["fcitx5 (IM Pill & Switcher)"]
    Fcitx -->|"glasskey-bridge addon\nUnix datagram preedit/commit"| UI
    A11y["AT-SPI focused editable field"] -->|"D-Bus text + caret (fallback)"| UI
    UI -->|"System D-Bus (Polkit)\nio.github.glasskey.Daemon1"| Daemon["glasskeyd (Root • ~3.9 MB RSS)"]
    Daemon -->|"evdev allowlist (82 keys)"| Uinput["/dev/uinput\nGlassKey Virtual Keyboard"]
    Uinput -->|"Native Linux input"| Compositor["Wayland / X11 Compositor → fcitx5 → Active App / Game"]
```

GlassKey is organized as a 4-crate Rust 2024 workspace:

| Crate | Binary / Role | Privilege |
|---|---|---|
| `crates/glasskey-core` | Zero-dependency Linux `evdev` allowlist (82 keys), 150-unit 5-row layouts (`Main` / `SymFn`), sticky modifier & chord state machine, 2D grid navigation. | Library |
| `crates/glasskey-ipc` | Shared D-Bus contracts (`io.github.glasskey.Daemon1`, `io.github.glasskey.UI1`) and typed `KeyStep` payloads via `zbus`. | Library |
| `crates/glasskeyd` | Root systemd daemon owning `/dev/uinput`, Polkit authorization (`io.github.glasskey.inject`), and per-sender stuck-key cleanup. | `root` (systemd system service) |
| `crates/glasskey-ui` | Floating Optical Liquid Glass keyboard UI (`iced 0.14` + `layershellev` + `wgpu`/`tiny-skia`), 40 px live preview bar (Fcitx5 bridge + AT-SPI + Telex/VNI shadow IME), hold-to-repeat widget, `fcitx5` pill, and `--output` selector. | User (on-demand) |
| `packaging/fcitx5` | Thin C++20 ABI shim (`glasskey-bridge`) forwarding Fcitx5 preedit/commit events to GlassKey's Rust listener. | Fcitx5 addon |

---

## Resource Footprint

Measured directly on an ASUS ROG Ally (1280×720, KDE Plasma 6 Wayland, AMD RADV Vulkan, `glasskey 0.1.0-1`):

| State / Process | Resident RAM (RSS) | Proportional RAM (PSS) | Private RAM (`Private_Dirty`) | Idle CPU | Notes |
|---|---:|---:|---:|---:|---|
| **`glasskeyd`** *(background)* | **~3.9 MB** | — | — | **0.0%** | Persistent `/dev/uinput` D-Bus daemon |
| **`glasskey-ui`** *(keyboard closed)* | **0 MB** | **0 MB** | **0 MB** | **0.0%** | Process exits completely on hide/close |
| **`glasskey-ui`** *(keyboard open, GPU)* | ~93.6 MB | ~51.0 MB | **~14.7 MB** | ~0.0% *(idle)* | Most RSS is shared AMD Mesa/Vulkan/LLVM libraries already mapped by the compositor/game |

---

## Requirements

- **Core runtime:** `wayland`, `libxkbcommon`, `systemd`, `polkit`, `dbus`, kernel `uinput` module.
- **Optional (gracefully degraded if absent):**
  - `vulkan-icd-loader` / `mesa` — GPU rendering via `wgpu` for true transparency and compositor blur (falls back automatically to CPU `tiny-skia`).
  - `fcitx5` — Input method indicator pill, one-tap switcher, and exact preedit/commit stream via the bundled `glasskey-bridge` addon (`fcitx5` headers needed only at build time; build dependencies `gcc` and `pkgconf`).
  - **[DeckPanel](https://github.com/trihieuvo/DeckPanel)** — Hardware long-press trigger on ASUS ROG Ally's Armoury Crate button (`QuickAccess2` → `ui_osk`).

---

## Installation

### Arch Linux / SteamOS / CachyOS (`PKGBUILD`)

Build and install locally using the included Arch package definition:

```bash
git clone https://github.com/trihieuvo/GlassKey.git
cd GlassKey/packaging/arch
makepkg -f
sudo pacman -U glasskey-*.pkg.tar.zst
```

This installs `/usr/bin/glasskeyd`, `/usr/bin/glasskey-ui`, the Fcitx5 bridge addon (`/usr/lib/fcitx5/libglasskey_bridge.so` + `/usr/share/fcitx5/addon/glasskey-bridge.conf`), the desktop entry, D-Bus and Polkit policies, and automatically enables and starts `glasskeyd.service`. Restart `fcitx5` (or log out/in on KDE Plasma so KWin relaunches it) once after installing the bridge addon.

**Uninstall:**

```bash
sudo pacman -Rns glasskey
```

### From Source (`install.sh`)

```bash
cargo build --release --locked
sudo packaging/install.sh
```

To uninstall:

```bash
sudo packaging/install.sh --uninstall
```

---

## Usage

### CLI Options

```bash
glasskey-ui [--toggle|--show|--hide] [--backend auto|layer-shell|floating] [--output handheld|active|<connector>] [--no-daemon]
```

| Flag | Description |
|---|---|
| `--toggle` *(default)* | Show the keyboard if hidden; hide and exit cleanly if already visible. |
| `--show` | Show the keyboard (no-op if already visible). |
| `--hide` | Close the running keyboard instance if visible. |
| `--backend auto\|layer-shell\|floating` | `auto` *(default)* uses `wlr-layer-shell` on Wayland compositors except GNOME, and `floating` on GNOME, X11, or VMs. |
| `--output handheld\|active\|<connector>` | `handheld` *(default)* targets built-in panels (`eDP-*`, `DSI-*`, `LVDS-*`) and falls back silently to `active` on desktops/VMs. Pass a Wayland connector name (e.g. `DP-2`) to override. |
| `--no-daemon` | Preview UI without connecting to `glasskeyd`. |

### Gamepad Controls (SteamOS-Style)

| Button | Action | Hold-to-Repeat |
|---|---|---|
| **D-Pad / Left Stick** | Navigate 2D key grid (smooth horizontal & vertical wrap, center-X preservation) | Yes (`320 ms` / `95 ms`) |
| **`A`** *(South)* | Type / activate focused key | Yes *(on repeatable keys)* |
| **`X`** | Direct **Backspace (`⌫`)** | Yes (`380 ms` / `55 ms`) |
| **`Y`** | Direct **Space (`␣`)** | Yes (`380 ms` / `55 ms`) |
| **`RT` / `Start`** | Direct **Enter (`↵`)** | No |
| **`LT`** | Toggle **Shift** *(1 tap = one-shot, double-tap = lock)* | No |
| **`LB` / `RB`** | Switch layer **`ABC` ↔ `SYM & Fn`** | No |
| **`Select`** *(View)* | Cycle **`fcitx5`** input method (`EN` ↔ `VI · lotus`) | No |
| **`B`** *(East)* | Close GlassKey (exits to 0 MB RAM) | No |

### Triggering GlassKey

- **ROG Ally + DeckPanel:** **Long-press the Armoury Crate button** (or open DeckPanel → **Quick → Keyboard**) to toggle GlassKey open/closed.
- **Any Linux desktop / WM:** Bind `glasskey-ui --toggle` to any global shortcut in KDE Plasma, Hyprland, Sway, GNOME, etc.
- **D-Bus control:**
  ```bash
  busctl --user call io.github.glasskey.UI1 /io/github/glasskey/UI io.github.glasskey.UI1 Toggle
  ```

---

## Development & Testing

```bash
# Run full workspace unit test suite (98 tests)
cargo test --workspace

# Strict Clippy lint check across all targets
cargo clippy --workspace --all-targets -- -D warnings

# Preview the UI without root daemon (safe in VMs / CI / dev machines)
cargo run -p glasskey-ui -- --no-daemon --backend floating
```

---

## License

GlassKey is licensed under the [MIT License](LICENSE).
