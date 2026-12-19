//! Full-width responsive keyboard layouts (`Layer::Main` and `Layer::SymFn`).
//!
//! Every row in both layers sums to [`ROW_WIDTH_UNITS`] (150) so keys span 100%
//! of the keyboard width with zero ragged gaps.

use crate::keymap::*;

/// Exact horizontal unit sum for every row across all layers.
pub const ROW_WIDTH_UNITS: u16 = 150;

/// Available keyboard layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Layer {
    #[default]
    Main,
    SymFn,
}

/// Sticky modifier keys tracked by [`crate::OskState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
    Super,
}

impl Modifier {
    /// Modifiers in canonical press order (released in reverse).
    pub const ALL: [Self; 4] = [Self::Ctrl, Self::Alt, Self::Super, Self::Shift];

    /// Primary Linux `evdev` keycode emitted for this modifier.
    pub const fn evdev_code(self) -> u16 {
        match self {
            Self::Shift => KEY_LEFTSHIFT,
            Self::Ctrl => KEY_LEFTCTRL,
            Self::Alt => KEY_LEFTALT,
            Self::Super => KEY_LEFTMETA,
        }
    }
}

/// Behavior triggered when a key is activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// Emits a plain key tap wrapped in any active modifiers.
    Key(u16),
    /// Emits `KEY_LEFTSHIFT + code` cleanly without duplicating an active Shift.
    ShiftedKey(u16),
    /// Emits a multi-key chord (pressed in order, released in reverse).
    Chord(&'static [u16]),
    /// Toggles a sticky modifier state (`Off -> OneShot -> Locked -> Off`).
    Modifier(Modifier),
    /// Emits a `KEY_CAPSLOCK` tap and toggles tracked Caps Lock state.
    CapsLock,
    /// Switches the active keyboard layer without emitting evdev events.
    SwitchLayer(Layer),
}

/// Definition of a single keycap in a layout row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDef {
    pub id: &'static str,
    pub label: &'static str,
    pub shift_label: Option<&'static str>,
    pub width_units: u16,
    pub kind: KeyKind,
}

const fn key(id: &'static str, label: &'static str, width_units: u16, code: u16) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::Key(code),
    }
}

const fn key_s(
    id: &'static str,
    label: &'static str,
    shift_label: &'static str,
    width_units: u16,
    code: u16,
) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: Some(shift_label),
        width_units,
        kind: KeyKind::Key(code),
    }
}

const fn shifted(id: &'static str, label: &'static str, width_units: u16, code: u16) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::ShiftedKey(code),
    }
}

const fn chord(
    id: &'static str,
    label: &'static str,
    width_units: u16,
    codes: &'static [u16],
) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::Chord(codes),
    }
}

const fn modifier(id: &'static str, label: &'static str, width_units: u16, m: Modifier) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::Modifier(m),
    }
}

const fn capslock(id: &'static str, label: &'static str, width_units: u16) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::CapsLock,
    }
}

const fn switch_layer(
    id: &'static str,
    label: &'static str,
    width_units: u16,
    layer: Layer,
) -> KeyDef {
    KeyDef {
        id,
        label,
        shift_label: None,
        width_units,
        kind: KeyKind::SwitchLayer(layer),
    }
}

const CHORD_COPY: &[u16] = &[KEY_LEFTCTRL, KEY_C];
const CHORD_PASTE: &[u16] = &[KEY_LEFTCTRL, KEY_V];
const CHORD_CUT: &[u16] = &[KEY_LEFTCTRL, KEY_X];
const CHORD_UNDO: &[u16] = &[KEY_LEFTCTRL, KEY_Z];
const CHORD_SEL_ALL: &[u16] = &[KEY_LEFTCTRL, KEY_A];
const CHORD_ALT_TAB: &[u16] = &[KEY_LEFTALT, KEY_TAB];

const MAIN_ROW_0: &[KeyDef] = &[
    key_s("grave", "`", "~", 10, KEY_GRAVE),
    key_s("1", "1", "!", 10, KEY_1),
    key_s("2", "2", "@", 10, KEY_2),
    key_s("3", "3", "#", 10, KEY_3),
    key_s("4", "4", "$", 10, KEY_4),
    key_s("5", "5", "%", 10, KEY_5),
    key_s("6", "6", "^", 10, KEY_6),
    key_s("7", "7", "&", 10, KEY_7),
    key_s("8", "8", "*", 10, KEY_8),
    key_s("9", "9", "(", 10, KEY_9),
    key_s("0", "0", ")", 10, KEY_0),
    key_s("minus", "-", "_", 10, KEY_MINUS),
    key_s("equal", "=", "+", 10, KEY_EQUAL),
    key("backspace", "⌫", 20, KEY_BACKSPACE),
];

const MAIN_ROW_1: &[KeyDef] = &[
    key("tab", "Tab", 15, KEY_TAB),
    key("q", "Q", 10, KEY_Q),
    key("w", "W", 10, KEY_W),
    key("e", "E", 10, KEY_E),
    key("r", "R", 10, KEY_R),
    key("t", "T", 10, KEY_T),
    key("y", "Y", 10, KEY_Y),
    key("u", "U", 10, KEY_U),
    key("i", "I", 10, KEY_I),
    key("o", "O", 10, KEY_O),
    key("p", "P", 10, KEY_P),
    key_s("leftbrace", "[", "{", 10, KEY_LEFTBRACE),
    key_s("rightbrace", "]", "}", 10, KEY_RIGHTBRACE),
    key_s("backslash", "\\", "|", 15, KEY_BACKSLASH),
];

const MAIN_ROW_2: &[KeyDef] = &[
    capslock("capslock", "Caps", 18),
    key("a", "A", 10, KEY_A),
    key("s", "S", 10, KEY_S),
    key("d", "D", 10, KEY_D),
    key("f", "F", 10, KEY_F),
    key("g", "G", 10, KEY_G),
    key("h", "H", 10, KEY_H),
    key("j", "J", 10, KEY_J),
    key("k", "K", 10, KEY_K),
    key("l", "L", 10, KEY_L),
    key_s("semicolon", ";", ":", 10, KEY_SEMICOLON),
    key_s("apostrophe", "'", "\"", 10, KEY_APOSTROPHE),
    key("enter", "↵", 22, KEY_ENTER),
];

const MAIN_ROW_3: &[KeyDef] = &[
    modifier("shift_l", "Shift", 22, Modifier::Shift),
    key("z", "Z", 10, KEY_Z),
    key("x", "X", 10, KEY_X),
    key("c", "C", 10, KEY_C),
    key("v", "V", 10, KEY_V),
    key("b", "B", 10, KEY_B),
    key("n", "N", 10, KEY_N),
    key("m", "M", 10, KEY_M),
    key_s("comma", ",", "<", 10, KEY_COMMA),
    key_s("dot", ".", ">", 10, KEY_DOT),
    key_s("slash", "/", "?", 10, KEY_SLASH),
    modifier("shift_r", "Shift", 18, Modifier::Shift),
    key("up", "↑", 10, KEY_UP),
];

const MAIN_ROW_4: &[KeyDef] = &[
    key("esc", "Esc", 12, KEY_ESC),
    modifier("ctrl", "Ctrl", 13, Modifier::Ctrl),
    modifier("super", "Super", 13, Modifier::Super),
    modifier("alt_l", "Alt", 12, Modifier::Alt),
    key("space", "Space", 46, KEY_SPACE),
    modifier("alt_r", "Alt", 12, Modifier::Alt),
    switch_layer("sym", "SYM", 12, Layer::SymFn),
    key("left", "←", 10, KEY_LEFT),
    key("down", "↓", 10, KEY_DOWN),
    key("right", "→", 10, KEY_RIGHT),
];

const MAIN_ROWS: &[&[KeyDef]] = &[MAIN_ROW_0, MAIN_ROW_1, MAIN_ROW_2, MAIN_ROW_3, MAIN_ROW_4];

const SYM_ROW_0: &[KeyDef] = &[
    key("sym_esc", "Esc", 14, KEY_ESC),
    key("f1", "F1", 10, KEY_F1),
    key("f2", "F2", 10, KEY_F2),
    key("f3", "F3", 10, KEY_F3),
    key("f4", "F4", 10, KEY_F4),
    key("f5", "F5", 10, KEY_F5),
    key("f6", "F6", 10, KEY_F6),
    key("f7", "F7", 10, KEY_F7),
    key("f8", "F8", 10, KEY_F8),
    key("f9", "F9", 10, KEY_F9),
    key("f10", "F10", 10, KEY_F10),
    key("f11", "F11", 10, KEY_F11),
    key("f12", "F12", 10, KEY_F12),
    key("del", "Del", 16, KEY_DELETE),
];

const SYM_ROW_1: &[KeyDef] = &[
    key("sym_tab", "Tab", 12, KEY_TAB),
    shifted("bang", "!", 10, KEY_1),
    shifted("at", "@", 10, KEY_2),
    shifted("hash", "#", 10, KEY_3),
    shifted("dollar", "$", 10, KEY_4),
    shifted("percent", "%", 10, KEY_5),
    shifted("caret", "^", 10, KEY_6),
    shifted("amp", "&", 10, KEY_7),
    shifted("star", "*", 10, KEY_8),
    shifted("lparen", "(", 10, KEY_9),
    shifted("rparen", ")", 10, KEY_0),
    shifted("underscore", "_", 10, KEY_MINUS),
    shifted("plus", "+", 10, KEY_EQUAL),
    key("sym_backspace", "⌫", 18, KEY_BACKSPACE),
];

const SYM_ROW_2: &[KeyDef] = &[
    shifted("lbrace", "{", 10, KEY_LEFTBRACE),
    shifted("rbrace", "}", 10, KEY_RIGHTBRACE),
    key("sym_lbracket", "[", 10, KEY_LEFTBRACE),
    key("sym_rbracket", "]", 10, KEY_RIGHTBRACE),
    shifted("pipe", "|", 10, KEY_BACKSLASH),
    shifted("colon", ":", 10, KEY_SEMICOLON),
    shifted("dquote", "\"", 10, KEY_APOSTROPHE),
    shifted("lt", "<", 10, KEY_COMMA),
    shifted("gt", ">", 10, KEY_DOT),
    shifted("question", "?", 10, KEY_SLASH),
    shifted("tilde", "~", 10, KEY_GRAVE),
    key("home", "Home", 12, KEY_HOME),
    key("end", "End", 12, KEY_END),
    key("sym_enter", "↵", 16, KEY_ENTER),
];

const SYM_ROW_3: &[KeyDef] = &[
    chord("copy", "Copy", 14, CHORD_COPY),
    chord("paste", "Paste", 14, CHORD_PASTE),
    chord("cut", "Cut", 12, CHORD_CUT),
    chord("undo", "Undo", 12, CHORD_UNDO),
    chord("alt_tab", "Alt+Tab", 16, CHORD_ALT_TAB),
    key("sym_minus", "-", 10, KEY_MINUS),
    key("sym_equal", "=", 10, KEY_EQUAL),
    key("sym_comma", ",", 10, KEY_COMMA),
    key("sym_dot", ".", 10, KEY_DOT),
    key("sym_slash", "/", 10, KEY_SLASH),
    key("pgup", "PgUp", 11, KEY_PAGEUP),
    key("pgdn", "PgDn", 11, KEY_PAGEDOWN),
    key("sym_up", "↑", 10, KEY_UP),
];

const SYM_ROW_4: &[KeyDef] = &[
    switch_layer("abc", "ABC", 18, Layer::Main),
    chord("sel_all", "SelAll", 16, CHORD_SEL_ALL),
    key("ins", "Ins", 13, KEY_INSERT),
    key("prtsc", "PrtSc", 15, KEY_SYSRQ),
    key("sym_space", "Space", 52, KEY_SPACE),
    key("sym_left", "←", 12, KEY_LEFT),
    key("sym_down", "↓", 12, KEY_DOWN),
    key("sym_right", "→", 12, KEY_RIGHT),
];

const SYM_ROWS: &[&[KeyDef]] = &[SYM_ROW_0, SYM_ROW_1, SYM_ROW_2, SYM_ROW_3, SYM_ROW_4];

/// Returns all rows for the requested layout layer.
pub fn rows(layer: Layer) -> &'static [&'static [KeyDef]] {
    match layer {
        Layer::Main => MAIN_ROWS,
        Layer::SymFn => SYM_ROWS,
    }
}

/// Returns the horizontal center position of `row[col]` in layout units (`0.0..=150.0`).
///
/// Returns `None` if `col` is out of bounds.
pub fn center_units(row: &[KeyDef], col: usize) -> Option<f32> {
    let key = row.get(col)?;
    let start: u16 = row[..col].iter().map(|k| k.width_units).sum();
    Some(f32::from(start) + f32::from(key.width_units) * 0.5)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_row_in_both_layers_sums_to_150() {
        for layer in [Layer::Main, Layer::SymFn] {
            let layer_rows = rows(layer);
            assert_eq!(layer_rows.len(), 5, "{layer:?} should have 5 rows");
            for (r, row) in layer_rows.iter().enumerate() {
                let sum: u16 = row.iter().map(|k| k.width_units).sum();
                assert_eq!(
                    sum, ROW_WIDTH_UNITS,
                    "{layer:?} row {r} summed to {sum}, expected {ROW_WIDTH_UNITS}"
                );
            }
        }
    }

    #[test]
    fn all_layout_keycodes_are_supported() {
        for layer in [Layer::Main, Layer::SymFn] {
            for row in rows(layer) {
                for key in *row {
                    match key.kind {
                        KeyKind::Key(code) | KeyKind::ShiftedKey(code) => {
                            assert!(
                                is_supported_keycode(code),
                                "unsupported keycode {code} on key '{}'",
                                key.id
                            );
                        }
                        KeyKind::Chord(codes) => {
                            assert!(!codes.is_empty(), "empty chord on key '{}'", key.id);
                            for &code in codes {
                                assert!(
                                    is_supported_keycode(code),
                                    "unsupported chord keycode {code} on key '{}'",
                                    key.id
                                );
                            }
                        }
                        KeyKind::Modifier(m) => {
                            assert!(
                                is_supported_keycode(m.evdev_code()),
                                "unsupported modifier keycode for {m:?}"
                            );
                        }
                        KeyKind::CapsLock => {
                            assert!(is_supported_keycode(KEY_CAPSLOCK));
                        }
                        KeyKind::SwitchLayer(_) => {}
                    }
                }
            }
        }
    }

    #[test]
    fn key_ids_are_unique_within_each_layer() {
        for layer in [Layer::Main, Layer::SymFn] {
            let mut seen = HashSet::new();
            for row in rows(layer) {
                for key in *row {
                    assert!(
                        seen.insert(key.id),
                        "duplicate key id '{}' in {layer:?}",
                        key.id
                    );
                }
            }
        }
    }

    #[test]
    fn center_units_computes_exact_midpoints() {
        assert_eq!(center_units(MAIN_ROW_0, 0), Some(5.0));
        assert_eq!(center_units(MAIN_ROW_0, 13), Some(140.0));
        assert_eq!(center_units(MAIN_ROW_1, 0), Some(7.5));
        assert_eq!(center_units(MAIN_ROW_0, 99), None);
    }

    #[test]
    fn sym_layer_includes_tab_enter_and_url_punctuation() {
        let ids: HashSet<&str> = rows(Layer::SymFn)
            .iter()
            .flat_map(|row| row.iter())
            .map(|k| k.id)
            .collect();
        for required in [
            "sym_esc",
            "sym_tab",
            "sym_enter",
            "sym_backspace",
            "sym_minus",
            "sym_equal",
            "sym_lbracket",
            "sym_rbracket",
            "sym_slash",
            "sym_dot",
            "sym_comma",
            "del",
            "copy",
            "paste",
            "cut",
            "undo",
            "alt_tab",
            "abc",
            "sym_space",
        ] {
            assert!(ids.contains(required), "SymFn missing '{required}'");
        }
    }
}
