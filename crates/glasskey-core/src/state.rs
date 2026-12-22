//! Pure on-screen keyboard state machine: sticky modifiers, Caps Lock, layers,
//! evdev event sequence generation, and 2D center-X gamepad navigation.

use std::time::{Duration, Instant};

use crate::{
    keymap::{KEY_CAPSLOCK, KEY_LEFTSHIFT},
    layout::{KeyDef, KeyKind, Layer, Modifier, center_units, rows},
};

/// Maximum delay between two taps of the same modifier to lock it.
pub const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(450);

/// Sticky state of a modifier key (`Shift`, `Ctrl`, `Alt`, or `Super`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModState {
    #[default]
    Off,
    OneShot,
    Locked,
}

#[derive(Debug, Clone, Copy, Default)]
struct ModifierSlot {
    state: ModState,
    last_tap: Option<Instant>,
}

/// Pure OSK state machine independent of any UI toolkit or IPC transport.
#[derive(Debug, Clone)]
pub struct OskState {
    layer: Layer,
    caps_lock: bool,
    focus: (usize, usize),
    shift: ModifierSlot,
    ctrl: ModifierSlot,
    alt: ModifierSlot,
    super_key: ModifierSlot,
}

impl Default for OskState {
    fn default() -> Self {
        Self::new()
    }
}

impl OskState {
    pub fn new() -> Self {
        Self {
            layer: Layer::Main,
            caps_lock: false,
            focus: (2, 5), // home-row center 'g'
            shift: ModifierSlot::default(),
            ctrl: ModifierSlot::default(),
            alt: ModifierSlot::default(),
            super_key: ModifierSlot::default(),
        }
    }

    pub fn layer(&self) -> Layer {
        self.layer
    }

    pub fn set_layer(&mut self, layer: Layer) {
        let (row, col) = self.focus;
        let center = center_units(rows(self.layer)[row], col);
        self.layer = layer;
        self.clamp_focus();
        // Layers cut their rows differently: stay on the key at the same spot.
        if let Some(center) = center {
            self.focus.1 = closest_col_by_center(rows(layer)[self.focus.0], center);
        }
    }

    /// Toggles between `Layer::Main` and `Layer::SymFn`, keeping focus in place.
    pub fn toggle_layer(&mut self) {
        let next = match self.layer {
            Layer::Main => Layer::SymFn,
            Layer::SymFn => Layer::Main,
        };
        self.set_layer(next);
    }

    pub fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    pub fn focus(&self) -> (usize, usize) {
        self.focus
    }

    pub fn set_focus(&mut self, row: usize, col: usize) {
        self.focus = (row, col);
        self.clamp_focus();
    }

    pub fn focused_key(&self) -> &'static KeyDef {
        let layer_rows = rows(self.layer);
        let row = layer_rows[self.focus.0];
        &row[self.focus.1]
    }

    pub fn mod_state(&self, modifier: Modifier) -> ModState {
        self.slot(modifier).state
    }

    pub fn is_shift_active(&self) -> bool {
        self.shift.state != ModState::Off
    }

    pub fn active_modifiers(&self) -> Vec<Modifier> {
        Modifier::ALL
            .into_iter()
            .filter(|&m| self.mod_state(m) != ModState::Off)
            .collect()
    }

    /// Transitions a sticky modifier on tap:
    /// - `Off` -> `OneShot`
    /// - `OneShot` within [`DOUBLE_TAP_WINDOW`] (450 ms) -> `Locked`
    /// - `OneShot` after [`DOUBLE_TAP_WINDOW`] -> `Off`
    /// - `Locked` -> `Off`
    pub fn tap_modifier(&mut self, modifier: Modifier, now: Instant) {
        let slot = self.slot_mut(modifier);
        match slot.state {
            ModState::Off => {
                slot.state = ModState::OneShot;
                slot.last_tap = Some(now);
            }
            ModState::OneShot => {
                let within_window = slot
                    .last_tap
                    .is_some_and(|prev| now.saturating_duration_since(prev) <= DOUBLE_TAP_WINDOW);
                if within_window {
                    slot.state = ModState::Locked;
                } else {
                    slot.state = ModState::Off;
                }
                slot.last_tap = None;
            }
            ModState::Locked => {
                slot.state = ModState::Off;
                slot.last_tap = None;
            }
        }
    }

    /// Clears all `OneShot` modifiers while preserving `Locked` ones.
    pub fn clear_one_shot(&mut self) {
        for modifier in Modifier::ALL {
            let slot = self.slot_mut(modifier);
            if slot.state == ModState::OneShot {
                slot.state = ModState::Off;
                slot.last_tap = None;
            }
        }
    }

    /// Resets every modifier back to `Off`.
    pub fn reset_modifiers(&mut self) {
        for modifier in Modifier::ALL {
            *self.slot_mut(modifier) = ModifierSlot::default();
        }
    }

    /// Activates the key at `(row, col)` in the current layer and returns the
    /// exact `(evdev_code, pressed)` sequence to inject.
    pub fn press_key(&mut self, row: usize, col: usize, now: Instant) -> Vec<(u16, bool)> {
        let Some(key_def) = rows(self.layer).get(row).and_then(|r| r.get(col)) else {
            return Vec::new();
        };

        match key_def.kind {
            KeyKind::Modifier(modifier) => {
                self.tap_modifier(modifier, now);
                Vec::new()
            }
            KeyKind::SwitchLayer(target) => {
                self.set_layer(target);
                Vec::new()
            }
            KeyKind::CapsLock => {
                self.caps_lock = !self.caps_lock;
                vec![(KEY_CAPSLOCK, true), (KEY_CAPSLOCK, false)]
            }
            KeyKind::Key(code) => self.press_direct_key(code),
            KeyKind::ShiftedKey(code) => {
                let mut active_mods = self.active_modifier_codes(&[]);
                if !active_mods.contains(&KEY_LEFTSHIFT) {
                    active_mods.push(KEY_LEFTSHIFT);
                }
                let events = wrap_sequence(&active_mods, &[code]);
                self.clear_one_shot();
                events
            }
            KeyKind::Chord(codes) => {
                let active_mods = self.active_modifier_codes(codes);
                let events = wrap_sequence(&active_mods, codes);
                self.clear_one_shot();
                events
            }
        }
    }

    /// Emits `code` wrapped with all active sticky modifiers and clears `OneShot` modifiers.
    pub fn press_direct_key(&mut self, code: u16) -> Vec<(u16, bool)> {
        let active_mods = self.active_modifier_codes(&[]);
        let events = wrap_sequence(&active_mods, &[code]);
        self.clear_one_shot();
        events
    }

    /// Activates the currently focused key.
    pub fn press_focused(&mut self, now: Instant) -> Vec<(u16, bool)> {
        let (row, col) = self.focus;
        self.press_key(row, col, now)
    }

    /// Moves gamepad focus across the active layout grid with wrap-around.
    ///
    /// Horizontal movement steps by column and wraps within the active row. Vertical
    /// movement wraps across rows and picks the key in the destination row whose
    /// horizontal center (`center_units`) is closest to the current key's center.
    pub fn move_focus(&mut self, dx: i32, dy: i32) {
        let layer_rows = rows(self.layer);
        if layer_rows.is_empty() {
            return;
        }
        let (mut row, mut col) = self.focus;

        if dy != 0 {
            let row_count = layer_rows.len() as i32;
            let target_row = (row as i32 + dy).rem_euclid(row_count) as usize;
            if target_row != row {
                let cur_center = center_units(layer_rows[row], col).unwrap_or(0.0);
                col = closest_col_by_center(layer_rows[target_row], cur_center);
                row = target_row;
            }
        }

        if dx != 0 {
            let col_count = layer_rows[row].len() as i32;
            if col_count > 0 {
                col = (col as i32 + dx).rem_euclid(col_count) as usize;
            }
        }

        self.focus = (row, col);
    }

    fn active_modifier_codes(&self, exclude: &[u16]) -> Vec<u16> {
        Modifier::ALL
            .into_iter()
            .filter(|&m| self.mod_state(m) != ModState::Off)
            .map(Modifier::evdev_code)
            .filter(|code| !exclude.contains(code))
            .collect()
    }

    fn clamp_focus(&mut self) {
        let layer_rows = rows(self.layer);
        let max_row = layer_rows.len().saturating_sub(1);
        self.focus.0 = self.focus.0.min(max_row);
        let max_col = layer_rows[self.focus.0].len().saturating_sub(1);
        self.focus.1 = self.focus.1.min(max_col);
    }

    fn slot(&self, modifier: Modifier) -> &ModifierSlot {
        match modifier {
            Modifier::Shift => &self.shift,
            Modifier::Ctrl => &self.ctrl,
            Modifier::Alt => &self.alt,
            Modifier::Super => &self.super_key,
        }
    }

    fn slot_mut(&mut self, modifier: Modifier) -> &mut ModifierSlot {
        match modifier {
            Modifier::Shift => &mut self.shift,
            Modifier::Ctrl => &mut self.ctrl,
            Modifier::Alt => &mut self.alt,
            Modifier::Super => &mut self.super_key,
        }
    }
}

fn wrap_sequence(modifiers: &[u16], keys: &[u16]) -> Vec<(u16, bool)> {
    let total = (modifiers.len() + keys.len()) * 2;
    let mut events = Vec::with_capacity(total);
    for &code in modifiers {
        events.push((code, true));
    }
    for &code in keys {
        events.push((code, true));
    }
    for &code in keys.iter().rev() {
        events.push((code, false));
    }
    for &code in modifiers.iter().rev() {
        events.push((code, false));
    }
    events
}

fn closest_col_by_center(row: &[KeyDef], target_center: f32) -> usize {
    let mut best_col = 0;
    let mut best_dist = f32::INFINITY;
    for col in 0..row.len() {
        let Some(center) = center_units(row, col) else {
            continue;
        };
        let dist = (center - target_center).abs();
        if dist < best_dist {
            best_dist = dist;
            best_col = col;
        }
    }
    best_col
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::*;

    fn find_key(layer: Layer, id: &str) -> (usize, usize) {
        for (r, row) in rows(layer).iter().enumerate() {
            for (c, key) in row.iter().enumerate() {
                if key.id == id {
                    return (r, c);
                }
            }
        }
        panic!("key '{id}' not found in {layer:?}");
    }

    #[test]
    fn sticky_modifier_one_shot_and_double_tap_lock() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        let (shift_r, shift_c) = find_key(Layer::Main, "shift_l");
        let (a_r, a_c) = find_key(Layer::Main, "a");
        let (b_r, b_c) = find_key(Layer::Main, "b");

        // Single tap -> OneShot
        assert!(state.press_key(shift_r, shift_c, t0).is_empty());
        assert_eq!(state.mod_state(Modifier::Shift), ModState::OneShot);
        assert!(state.is_shift_active());

        // Non-modifier key consumes OneShot
        let seq = state.press_key(a_r, a_c, t0 + Duration::from_millis(100));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_A, true),
                (KEY_A, false),
                (KEY_LEFTSHIFT, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Off);

        // Next key is unshifted
        let seq = state.press_key(b_r, b_c, t0 + Duration::from_millis(200));
        assert_eq!(seq, vec![(KEY_B, true), (KEY_B, false)]);

        // Double tap within 450ms -> Locked
        let t1 = t0 + Duration::from_secs(1);
        assert!(state.press_key(shift_r, shift_c, t1).is_empty());
        assert_eq!(state.mod_state(Modifier::Shift), ModState::OneShot);
        assert!(
            state
                .press_key(shift_r, shift_c, t1 + Duration::from_millis(450))
                .is_empty()
        );
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Locked);

        // Locked persists across multiple keys
        for _ in 0..2 {
            let seq = state.press_key(a_r, a_c, t1 + Duration::from_millis(600));
            assert_eq!(
                seq,
                vec![
                    (KEY_LEFTSHIFT, true),
                    (KEY_A, true),
                    (KEY_A, false),
                    (KEY_LEFTSHIFT, false),
                ]
            );
            assert_eq!(state.mod_state(Modifier::Shift), ModState::Locked);
        }

        // Tapping again turns Locked off
        let (shift_r2, shift_c2) = find_key(Layer::Main, "shift_r");
        assert!(
            state
                .press_key(shift_r2, shift_c2, t1 + Duration::from_millis(800))
                .is_empty()
        );
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Off);
    }

    #[test]
    fn slow_second_tap_cancels_one_shot_instead_of_locking() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        let (ctrl_r, ctrl_c) = find_key(Layer::Main, "ctrl");

        state.press_key(ctrl_r, ctrl_c, t0);
        assert_eq!(state.mod_state(Modifier::Ctrl), ModState::OneShot);

        state.press_key(ctrl_r, ctrl_c, t0 + Duration::from_millis(451));
        assert_eq!(state.mod_state(Modifier::Ctrl), ModState::Off);
    }

    #[test]
    fn all_sticky_modifiers_work_together() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        let (ctrl_r, ctrl_c) = find_key(Layer::Main, "ctrl");
        let (alt_r, alt_c) = find_key(Layer::Main, "alt_l");
        let (super_r, super_c) = find_key(Layer::Main, "super");
        let (shift_r, shift_c) = find_key(Layer::Main, "shift_l");
        let (del_r, del_c) = find_key(Layer::Main, "p");

        state.press_key(ctrl_r, ctrl_c, t0);
        state.press_key(alt_r, alt_c, t0);
        state.press_key(super_r, super_c, t0);
        state.press_key(shift_r, shift_c, t0);

        let seq = state.press_key(del_r, del_c, t0 + Duration::from_millis(50));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTCTRL, true),
                (KEY_LEFTALT, true),
                (KEY_LEFTMETA, true),
                (KEY_LEFTSHIFT, true),
                (KEY_P, true),
                (KEY_P, false),
                (KEY_LEFTSHIFT, false),
                (KEY_LEFTMETA, false),
                (KEY_LEFTALT, false),
                (KEY_LEFTCTRL, false),
            ]
        );
        assert!(state.active_modifiers().is_empty());
    }

    #[test]
    fn shifted_key_handles_plain_and_active_shift_and_ctrl() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        let (sym_r, sym_c) = find_key(Layer::Main, "sym");
        let (bang_r, bang_c) = find_key(Layer::SymFn, "bang");

        // Switch to SymFn and tap '!'
        assert!(state.press_key(sym_r, sym_c, t0).is_empty());
        assert_eq!(state.layer(), Layer::SymFn);

        let seq = state.press_key(bang_r, bang_c, t0);
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_1, true),
                (KEY_1, false),
                (KEY_LEFTSHIFT, false),
            ]
        );

        // With locked Shift already active, '!' must NOT duplicate KEY_LEFTSHIFT
        state.tap_modifier(Modifier::Shift, t0);
        state.tap_modifier(Modifier::Shift, t0 + Duration::from_millis(100));
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Locked);

        let seq = state.press_key(bang_r, bang_c, t0 + Duration::from_millis(200));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_1, true),
                (KEY_1, false),
                (KEY_LEFTSHIFT, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Locked);

        // With Ctrl OneShot also active, emits Ctrl + Shift + 1 and clears only OneShot Ctrl
        state.tap_modifier(Modifier::Ctrl, t0 + Duration::from_millis(250));
        let seq = state.press_key(bang_r, bang_c, t0 + Duration::from_millis(300));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTCTRL, true),
                (KEY_LEFTSHIFT, true),
                (KEY_1, true),
                (KEY_1, false),
                (KEY_LEFTSHIFT, false),
                (KEY_LEFTCTRL, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Ctrl), ModState::Off);
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Locked);
    }

    #[test]
    fn chord_emits_press_and_reverse_release_without_duplicating_active_ctrl() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        state.set_layer(Layer::SymFn);
        let (copy_r, copy_c) = find_key(Layer::SymFn, "copy");
        let (alt_tab_r, alt_tab_c) = find_key(Layer::SymFn, "alt_tab");

        let seq = state.press_key(copy_r, copy_c, t0);
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTCTRL, true),
                (KEY_C, true),
                (KEY_C, false),
                (KEY_LEFTCTRL, false),
            ]
        );

        // Active Ctrl is not duplicated inside Copy chord, and OneShot is cleared
        state.tap_modifier(Modifier::Ctrl, t0);
        let seq = state.press_key(copy_r, copy_c, t0 + Duration::from_millis(50));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTCTRL, true),
                (KEY_C, true),
                (KEY_C, false),
                (KEY_LEFTCTRL, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Ctrl), ModState::Off);

        let seq = state.press_key(alt_tab_r, alt_tab_c, t0 + Duration::from_millis(100));
        assert_eq!(
            seq,
            vec![
                (KEY_LEFTALT, true),
                (KEY_TAB, true),
                (KEY_TAB, false),
                (KEY_LEFTALT, false),
            ]
        );
    }

    #[test]
    fn capslock_toggles_and_emits_tap() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        let (caps_r, caps_c) = find_key(Layer::Main, "capslock");

        assert!(!state.caps_lock());
        let seq = state.press_key(caps_r, caps_c, t0);
        assert_eq!(seq, vec![(KEY_CAPSLOCK, true), (KEY_CAPSLOCK, false)]);
        assert!(state.caps_lock());

        let seq = state.press_key(caps_r, caps_c, t0 + Duration::from_millis(50));
        assert_eq!(seq, vec![(KEY_CAPSLOCK, true), (KEY_CAPSLOCK, false)]);
        assert!(!state.caps_lock());
    }

    #[test]
    fn out_of_bounds_press_returns_empty() {
        let mut state = OskState::new();
        assert!(state.press_key(99, 99, Instant::now()).is_empty());
    }

    #[test]
    fn layer_switch_returns_to_main_and_clamps_focus() {
        let mut state = OskState::new();
        let t0 = Instant::now();
        state.set_layer(Layer::SymFn);
        state.set_focus(0, 13); // Del (14 keys in row 0)
        assert_eq!(state.focused_key().id, "del");

        let (abc_r, abc_c) = find_key(Layer::SymFn, "abc");
        assert!(state.press_key(abc_r, abc_c, t0).is_empty());
        assert_eq!(state.layer(), Layer::Main);
        assert!(state.focus().0 < rows(Layer::Main).len());
        assert!(state.focus().1 < rows(Layer::Main)[state.focus().0].len());
    }

    #[test]
    fn layer_switch_keeps_focus_at_the_same_spot() {
        for (row, keys) in rows(Layer::Main).iter().enumerate() {
            for col in 0..keys.len() {
                let mut state = OskState::new();
                state.set_focus(row, col);
                let before = center_units(keys, col).unwrap();
                state.set_layer(Layer::SymFn);
                let (r, c) = state.focus();
                let sym_row = rows(Layer::SymFn)[r];
                let after = center_units(sym_row, c).unwrap();
                assert_eq!(r, row);
                let reach = sym_row[c].width_units as f32 / 2.0 + 1.0;
                assert!((after - before).abs() <= reach, "{}", keys[col].id);
            }
        }
        // The home key survives a round trip.
        let mut state = OskState::new();
        state.set_layer(Layer::SymFn);
        state.set_layer(Layer::Main);
        assert_eq!(state.focused_key().id, "g");
    }

    #[test]
    fn move_focus_uses_horizontal_center_units_and_wraps() {
        let mut state = OskState::new();
        // Start on Space in row 4: center is 12+13+13+12 + 23 = 73.0
        let (space_r, space_c) = find_key(Layer::Main, "space");
        state.set_focus(space_r, space_c);
        assert_eq!(
            center_units(rows(Layer::Main)[space_r], space_c),
            Some(73.0)
        );

        // Moving up to row 3:
        // shift_l (0..22), z (22..32), x (32..42), c (42..52), v (52..62), b (62..72, center 67), n (72..82, center 77)
        // |77 - 73| = 4 < |67 - 73| = 6 -> lands on 'n'
        state.move_focus(0, -1);
        assert_eq!(state.focused_key().id, "n");

        // Moving up to row 2 from 'n' (center 77.0):
        // caps (0..18), a (18..28), s (28..38), d (38..48), f (48..58), g (58..68),
        // h (68..78, center 73.0, dist 4.0), j (78..88, center 83.0, dist 6.0) -> lands on 'h'
        state.move_focus(0, -1);
        assert_eq!(state.focused_key().id, "h");

        // Moving right wraps around row 2 cleanly
        let row2_len = rows(Layer::Main)[2].len();
        state.set_focus(2, row2_len - 1);
        assert_eq!(state.focused_key().id, "enter");
        state.move_focus(1, 0);
        assert_eq!(state.focused_key().id, "capslock");
        state.move_focus(-1, 0);
        assert_eq!(state.focused_key().id, "enter");

        // Moving down from enter (center 139) -> row 3: up is 140..150 (center 145, dist 6) vs shift_r 122..140 (center 131, dist 8) -> lands on 'up'
        state.move_focus(0, 1);
        assert_eq!(state.focused_key().id, "up");

        // Moving down from up (center 145) -> row 4: right is 140..150 (center 145) -> lands on 'right'
        state.move_focus(0, 1);
        assert_eq!(state.focused_key().id, "right");

        // Moving down from bottom row wraps to top row preserving center-X (145 -> backspace center 140)
        state.move_focus(0, 1);
        assert_eq!(state.focused_key().id, "backspace");

        // Moving up from top row wraps to bottom row preserving center-X:
        // backspace center is 140.0; 'down' (135.0) and 'right' (145.0) tie at dist 5.0 -> first ('down') wins.
        state.move_focus(0, -1);
        assert_eq!(state.focused_key().id, "down");

        // Moving right to 'right' and wrapping horizontally lands on 'esc'
        state.move_focus(1, 0);
        assert_eq!(state.focused_key().id, "right");
        state.move_focus(1, 0);
        assert_eq!(state.focused_key().id, "esc");
    }

    #[test]
    fn initial_focus_is_home_row_center_g() {
        let state = OskState::new();
        assert_eq!(state.focus(), (2, 5));
        assert_eq!(state.focused_key().id, "g");
    }

    #[test]
    fn press_direct_key_wraps_sticky_modifiers_and_clears_one_shot() {
        let mut state = OskState::new();
        let t0 = Instant::now();

        // Plain direct key
        assert_eq!(
            state.press_direct_key(KEY_SPACE),
            vec![(KEY_SPACE, true), (KEY_SPACE, false)]
        );

        // OneShot Shift wraps direct key and clears cleanly
        state.tap_modifier(Modifier::Shift, t0);
        assert_eq!(
            state.press_direct_key(KEY_BACKSPACE),
            vec![
                (KEY_LEFTSHIFT, true),
                (KEY_BACKSPACE, true),
                (KEY_BACKSPACE, false),
                (KEY_LEFTSHIFT, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Shift), ModState::Off);

        // Locked Ctrl persists across direct key press, while OneShot Alt clears
        state.tap_modifier(Modifier::Ctrl, t0);
        state.tap_modifier(Modifier::Ctrl, t0 + Duration::from_millis(100));
        state.tap_modifier(Modifier::Alt, t0 + Duration::from_millis(150));
        assert_eq!(
            state.press_direct_key(KEY_ENTER),
            vec![
                (KEY_LEFTCTRL, true),
                (KEY_LEFTALT, true),
                (KEY_ENTER, true),
                (KEY_ENTER, false),
                (KEY_LEFTALT, false),
                (KEY_LEFTCTRL, false),
            ]
        );
        assert_eq!(state.mod_state(Modifier::Ctrl), ModState::Locked);
        assert_eq!(state.mod_state(Modifier::Alt), ModState::Off);
    }

    #[test]
    fn toggle_layer_switches_and_clamps_focus() {
        let mut state = OskState::new();
        assert_eq!(state.layer(), Layer::Main);
        state.set_focus(3, 12); // up in Main row 3 (13 keys)
        state.toggle_layer();
        assert_eq!(state.layer(), Layer::SymFn);
        // SymFn row 3 has 8 keys -> clamped to index 7 ('sym_up')
        assert_eq!(state.focus().0, 3);
        assert_eq!(state.focus().1, rows(Layer::SymFn)[3].len() - 1);
        state.toggle_layer();
        assert_eq!(state.layer(), Layer::Main);
    }
}
