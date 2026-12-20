//! Live text preview model for the 40 px bar above GlassKey's toolbar.
//!
//! Source priority for display:
//! 1. Focused editable field read through AT-SPI (existing text + caret).
//! 2. Exact Fcitx5 preedit/commit stream from the optional bridge addon.
//! 3. Local Telex/VNI shadow buffer maintained from GlassKey key events.

use std::time::{Duration, Instant};

use glasskey_core::{
    ime::{ViInputMode, is_word_char, render_preedit},
    keymap::*,
};

use crate::message::{AtspiSnapshot, BridgeEvent};

/// How long after the last bridge event the exact Fcitx5 stream is trusted.
const BRIDGE_FRESH: Duration = Duration::from_secs(8);
const MAX_DOC_CHARS: usize = 4096;
const MAX_DISPLAY_BEFORE: usize = 112;
const MAX_DISPLAY_AFTER: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSource {
    Atspi,
    Fcitx,
    Shadow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLine {
    /// Text before the caret / composing region.
    pub before: String,
    /// Composing preedit text (rendered underlined in the UI).
    pub preedit: String,
    /// Text after the caret.
    pub after: String,
    /// True when the preview has nothing to show yet.
    pub placeholder: bool,
    pub source: PreviewSource,
}

pub struct PreviewState {
    vi_mode: bool,
    input_mode: ViInputMode,
    caps_lock: bool,
    /// Shadow document typed on GlassKey during this session.
    text: Vec<char>,
    cursor: usize,
    raw: String,
    /// Exact Fcitx5 bridge state.
    bridge_committed: Vec<char>,
    bridge_preedit: String,
    bridge_last: Option<Instant>,
    /// Latest AT-SPI focused field snapshot (None when unavailable).
    atspi: Option<AtspiSnapshot>,
    /// Last key observed from GlassKey (keeps shadow feedback instant while
    /// AT-SPI/empty-field polling catches up).
    last_local_key: Option<Instant>,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewState {
    pub fn new() -> Self {
        Self {
            vi_mode: true,
            input_mode: ViInputMode::Telex,
            caps_lock: false,
            text: Vec::new(),
            cursor: 0,
            raw: String::new(),
            bridge_committed: Vec::new(),
            bridge_preedit: String::new(),
            bridge_last: None,
            atspi: None,
            last_local_key: None,
        }
    }

    /// Updates whether the active Fcitx5 input method composes Vietnamese.
    pub fn set_vietnamese(&mut self, vi: bool) {
        if vi != self.vi_mode {
            self.commit_preedit();
            self.vi_mode = vi;
        }
    }

    fn commit_preedit(&mut self) {
        if self.raw.is_empty() {
            return;
        }
        let rendered = if self.vi_mode {
            render_preedit(&self.raw, self.input_mode)
        } else {
            self.raw.clone()
        };
        self.raw.clear();
        self.insert_str(&rendered);
    }

    fn insert_str(&mut self, s: &str) {
        for ch in s.chars() {
            self.insert_char_raw(ch);
        }
    }

    fn insert_char_raw(&mut self, ch: char) {
        if self.cursor > self.text.len() {
            self.cursor = self.text.len();
        }
        self.text.insert(self.cursor, ch);
        self.cursor += 1;
        if self.text.len() > MAX_DOC_CHARS {
            let drop = self.text.len() - MAX_DOC_CHARS;
            self.text.drain(..drop);
            self.cursor = self.cursor.saturating_sub(drop);
        }
    }

    fn on_char(&mut self, ch: char) {
        if self.vi_mode && is_word_char(ch, self.input_mode) {
            self.raw.push(ch);
            if self.raw.len() > 64 {
                // Keep pathological input bounded; commit the oldest prefix.
                let trimmed: String = self.raw.drain(..32).collect();
                let rendered = render_preedit(&trimmed, self.input_mode);
                self.insert_str(&rendered);
            }
        } else {
            self.commit_preedit();
            self.insert_char_raw(ch);
        }
    }

    fn on_backspace(&mut self) {
        if !self.raw.is_empty() {
            self.raw.pop();
            return;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            self.text.remove(self.cursor);
        }
    }

    fn on_delete(&mut self) {
        if !self.raw.is_empty() {
            self.raw.pop();
            return;
        }
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    fn on_move_left(&mut self) {
        self.commit_preedit();
        self.cursor = self.cursor.saturating_sub(1);
    }

    fn on_move_right(&mut self) {
        self.commit_preedit();
        if self.cursor < self.text.len() {
            self.cursor += 1;
        }
    }

    fn on_home(&mut self) {
        self.commit_preedit();
        self.cursor = 0;
    }

    fn on_end(&mut self) {
        self.commit_preedit();
        self.cursor = self.text.len();
    }

    /// Consumes the evdev sequence emitted by GlassKey to update the shadow buffer.
    pub fn observe_events(&mut self, events: &[(u16, bool)]) {
        let mut ctrl = false;
        let mut alt = false;
        let mut meta = false;
        let mut shift = false;
        let mut caps_toggle = false;
        let mut mains = Vec::new();
        for &(code, pressed) in events {
            if !pressed {
                continue;
            }
            match code {
                KEY_LEFTSHIFT | KEY_RIGHTSHIFT => shift = true,
                KEY_LEFTCTRL => ctrl = true,
                KEY_LEFTALT | KEY_RIGHTALT => alt = true,
                KEY_LEFTMETA => meta = true,
                KEY_CAPSLOCK => caps_toggle = true,
                _ => mains.push(code),
            }
        }
        if caps_toggle {
            self.caps_lock = !self.caps_lock;
        }
        self.last_local_key = Some(Instant::now());
        let shortcut = ctrl || alt || meta;
        for code in mains {
            if shortcut {
                match code {
                    KEY_BACKSPACE => self.on_backspace(),
                    KEY_DELETE => self.on_delete(),
                    _ => {}
                }
                continue;
            }
            match code {
                KEY_BACKSPACE => self.on_backspace(),
                KEY_DELETE => self.on_delete(),
                KEY_ENTER => {
                    self.commit_preedit();
                    self.insert_char_raw('\n');
                }
                KEY_TAB if !shift => {
                    self.commit_preedit();
                    self.insert_char_raw('\t');
                }
                KEY_TAB => {}
                KEY_SPACE => self.on_char(' '),
                KEY_LEFT => self.on_move_left(),
                KEY_RIGHT => self.on_move_right(),
                KEY_HOME => self.on_home(),
                KEY_END => self.on_end(),
                KEY_ESC => {
                    self.raw.clear();
                }
                _ => {
                    if let Some(ch) = keycode_to_char(code, shift, self.caps_lock) {
                        self.on_char(ch);
                    }
                }
            }
        }
    }

    pub fn observe_bridge(&mut self, event: BridgeEvent, now: Instant) {
        self.bridge_last = Some(now);
        match event {
            BridgeEvent::Preedit(text) => {
                self.bridge_preedit = text;
            }
            BridgeEvent::Commit(text) => {
                self.bridge_preedit.clear();
                self.bridge_committed.extend(text.chars());
                if self.bridge_committed.len() > MAX_DOC_CHARS {
                    let drop = self.bridge_committed.len() - MAX_DOC_CHARS;
                    self.bridge_committed.drain(..drop);
                }
            }
            BridgeEvent::Reset => {
                self.bridge_committed.clear();
                self.bridge_preedit.clear();
            }
        }
    }

    pub fn observe_atspi(&mut self, snapshot: Option<AtspiSnapshot>) {
        let now = Instant::now();
        if let Some(snap) = snapshot.as_ref()
            && snap.text.is_empty()
        {
            let recent_local = self
                .last_local_key
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(700));
            let recent_bridge = self.bridge_fresh(now);
            if !recent_local && !recent_bridge {
                // The focused field is truly empty; drop stale shadow text
                // from a previously focused field.
                self.text.clear();
                self.cursor = 0;
                self.raw.clear();
            }
        }
        self.atspi = snapshot;
    }

    fn bridge_fresh(&self, now: Instant) -> bool {
        self.bridge_last
            .is_some_and(|t| now.saturating_duration_since(t) <= BRIDGE_FRESH)
            && (!self.bridge_committed.is_empty() || !self.bridge_preedit.is_empty())
    }

    /// Builds the single-line preview with caret-aware left truncation.
    pub fn line(&self, now: Instant) -> PreviewLine {
        if let Some(atspi) = &self.atspi
            && !atspi.text.is_empty()
        {
            let chars: Vec<char> = atspi.text.chars().collect();
            let caret = atspi.caret.min(chars.len());
            if self.bridge_fresh(now) && !self.bridge_preedit.is_empty() {
                let pre: Vec<char> = self.bridge_preedit.chars().collect();
                let already_before = caret >= pre.len() && chars[caret - pre.len()..caret] == pre[..];
                let already_after = caret + pre.len() <= chars.len()
                    && chars[caret..caret + pre.len()] == pre[..];
                if already_before {
                    return build_line(
                        &chars[..caret - pre.len()],
                        &self.bridge_preedit,
                        &chars[caret..],
                        atspi.password,
                        PreviewSource::Fcitx,
                        now,
                    );
                }
                if already_after {
                    return build_line(
                        &chars[..caret],
                        &self.bridge_preedit,
                        &chars[caret + pre.len()..],
                        atspi.password,
                        PreviewSource::Fcitx,
                        now,
                    );
                }
                return build_line(
                    &chars[..caret],
                    &self.bridge_preedit,
                    &chars[caret..],
                    atspi.password,
                    PreviewSource::Fcitx,
                    now,
                );
            }
            return build_line(
                &chars[..caret],
                "",
                &chars[caret..],
                atspi.password,
                PreviewSource::Atspi,
                now,
            );
        }

        if self.bridge_fresh(now) {
            return build_line(
                &self.bridge_committed,
                &self.bridge_preedit,
                &[],
                false,
                PreviewSource::Fcitx,
                now,
            );
        }

        let preedit = if self.vi_mode {
            render_preedit(&self.raw, self.input_mode)
        } else {
            String::new()
        };
        let cursor = self.cursor.min(self.text.len());
        build_line(
            &self.text[..cursor],
            &preedit,
            &self.text[cursor..],
            false,
            PreviewSource::Shadow,
            now,
        )
    }
}

fn build_line(
    before: &[char],
    preedit: &str,
    after: &[char],
    password: bool,
    source: PreviewSource,
    _now: Instant,
) -> PreviewLine {
    let before_clean: String;
    let after_clean: String;
    let preedit_clean: String;

    if password {
        before_clean = "•".repeat(before.len().min(MAX_DISPLAY_BEFORE));
        after_clean = "•".repeat(after.len().min(MAX_DISPLAY_AFTER));
        preedit_clean = "•".repeat(preedit.chars().count());
    } else {
        let mut b = String::new();
        if before.len() > MAX_DISPLAY_BEFORE {
            b.push('…');
            for &ch in &before[before.len() - MAX_DISPLAY_BEFORE..] {
                b.push(sanitize_char(ch));
            }
        } else {
            for &ch in before {
                b.push(sanitize_char(ch));
            }
        }
        before_clean = b;

        let mut a = String::new();
        let take_after = after.len().min(MAX_DISPLAY_AFTER);
        for &ch in &after[..take_after] {
            a.push(sanitize_char(ch));
        }
        if after.len() > take_after {
            a.push('…');
        }
        after_clean = a;

        preedit_clean = preedit.chars().map(sanitize_char).collect();
    }

    let placeholder =
        before_clean.is_empty() && after_clean.is_empty() && preedit_clean.is_empty();
    PreviewLine {
        before: before_clean,
        preedit: preedit_clean,
        after: after_clean,
        placeholder,
        source,
    }
}

fn sanitize_char(ch: char) -> char {
    match ch {
        '\n' | '\r' => '↵',
        '\t' => ' ',
        c if c.is_control() => ' ',
        c => c,
    }
}

/// Maps an evdev keycode under a US QWERTY layout to a printable character.
fn keycode_to_char(code: u16, shift: bool, caps_lock: bool) -> Option<char> {
    let letter = |c: char| {
        let upper = shift ^ caps_lock;
        Some(if upper { c.to_ascii_uppercase() } else { c })
    };
    let sym = |plain: char, shifted: char| Some(if shift { shifted } else { plain });

    match code {
        KEY_Q => letter('q'),
        KEY_W => letter('w'),
        KEY_E => letter('e'),
        KEY_R => letter('r'),
        KEY_T => letter('t'),
        KEY_Y => letter('y'),
        KEY_U => letter('u'),
        KEY_I => letter('i'),
        KEY_O => letter('o'),
        KEY_P => letter('p'),
        KEY_A => letter('a'),
        KEY_S => letter('s'),
        KEY_D => letter('d'),
        KEY_F => letter('f'),
        KEY_G => letter('g'),
        KEY_H => letter('h'),
        KEY_J => letter('j'),
        KEY_K => letter('k'),
        KEY_L => letter('l'),
        KEY_Z => letter('z'),
        KEY_X => letter('x'),
        KEY_C => letter('c'),
        KEY_V => letter('v'),
        KEY_B => letter('b'),
        KEY_N => letter('n'),
        KEY_M => letter('m'),
        KEY_1 => sym('1', '!'),
        KEY_2 => sym('2', '@'),
        KEY_3 => sym('3', '#'),
        KEY_4 => sym('4', '$'),
        KEY_5 => sym('5', '%'),
        KEY_6 => sym('6', '^'),
        KEY_7 => sym('7', '&'),
        KEY_8 => sym('8', '*'),
        KEY_9 => sym('9', '('),
        KEY_0 => sym('0', ')'),
        KEY_MINUS => sym('-', '_'),
        KEY_EQUAL => sym('=', '+'),
        KEY_LEFTBRACE => sym('[', '{'),
        KEY_RIGHTBRACE => sym(']', '}'),
        KEY_BACKSLASH => sym('\\', '|'),
        KEY_SEMICOLON => sym(';', ':'),
        KEY_APOSTROPHE => sym('\'', '"'),
        KEY_GRAVE => sym('`', '~'),
        KEY_COMMA => sym(',', '<'),
        KEY_DOT => sym('.', '>'),
        KEY_SLASH => sym('/', '?'),
        _ => None,
    }
}

impl PreviewLine {
    pub fn is_placeholder(&self) -> bool {
        self.placeholder
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: u16) -> Vec<(u16, bool)> {
        vec![(code, true), (code, false)]
    }

    #[test]
    fn shadow_buffer_builds_and_commits_vietnamese_preedit() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        for ch in ['t', 'i', 'e', 'e'] {
            let code = match ch {
                't' => KEY_T,
                'i' => KEY_I,
                'e' => KEY_E,
                _ => unreachable!(),
            };
            p.observe_events(&press(code));
        }
        let line = p.line(now);
        assert_eq!(line.preedit, "tiê");
        assert!(line.before.is_empty());
        assert_eq!(line.source, PreviewSource::Shadow);

        // Complete "tiếng" then split the word with Space.
        p.observe_events(&press(KEY_N));
        p.observe_events(&press(KEY_G));
        p.observe_events(&press(KEY_S));
        p.observe_events(&press(KEY_SPACE));
        let line = p.line(now);
        assert_eq!(line.before, "tiếng ");
        assert!(line.preedit.is_empty());
        assert!(!line.is_placeholder());
    }

    #[test]
    fn shadow_backspace_edits_preedit_then_committed_text() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.observe_events(&press(KEY_A));
        p.observe_events(&press(KEY_S));
        assert_eq!(p.line(now).preedit, "á");
        p.observe_events(&press(KEY_BACKSPACE));
        assert_eq!(p.line(now).preedit, "a");
        p.observe_events(&press(KEY_BACKSPACE));
        assert_eq!(p.line(now).preedit, "");
        assert!(p.line(now).is_placeholder());

        p.observe_events(&press(KEY_H));
        p.observe_events(&press(KEY_SPACE));
        p.observe_events(&press(KEY_BACKSPACE));
        assert_eq!(p.line(now).before, "h");
        p.observe_events(&press(KEY_BACKSPACE));
        let line = p.line(now);
        assert_eq!(line.before, "");
        assert!(line.is_placeholder());
    }

    #[test]
    fn english_mode_types_directly_without_composition() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.set_vietnamese(false);
        p.observe_events(&press(KEY_T));
        p.observe_events(&press(KEY_I));
        p.observe_events(&press(KEY_E));
        let line = p.line(now);
        assert_eq!(line.before, "tie");
        assert!(line.preedit.is_empty());
    }

    #[test]
    fn cursor_movement_and_delete_operate_on_shadow_document() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.set_vietnamese(false);
        for code in [KEY_A, KEY_B, KEY_C] {
            p.observe_events(&press(code));
        }
        p.observe_events(&press(KEY_LEFT));
        let line = p.line(now);
        assert_eq!(line.before, "ab");
        assert_eq!(line.after, "c");
        p.observe_events(&press(KEY_BACKSPACE));
        let line = p.line(now);
        assert_eq!(line.before, "a");
        assert_eq!(line.after, "c");
        p.observe_events(&press(KEY_DELETE));
        let line = p.line(now);
        assert_eq!(line.before, "a");
        assert!(line.after.is_empty());
    }

    #[test]
    fn bridge_exact_preedit_and_commit_take_priority_over_shadow() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.observe_bridge(BridgeEvent::Commit("Xin ".into()), now);
        p.observe_bridge(BridgeEvent::Preedit("chào".into()), now);
        let line = p.line(now);
        assert_eq!(line.source, PreviewSource::Fcitx);
        assert_eq!(line.before, "Xin ");
        assert_eq!(line.preedit, "chào");
    }

    #[test]
    fn atspi_snapshot_shows_existing_field_and_caret() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.observe_atspi(Some(AtspiSnapshot {
            text: "hello world".into(),
            caret: 5,
            password: false,
        }));
        let line = p.line(now);
        assert_eq!(line.source, PreviewSource::Atspi);
        assert_eq!(line.before, "hello");
        assert_eq!(line.after, " world");
    }

    #[test]
    fn atspi_password_field_is_masked() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.observe_atspi(Some(AtspiSnapshot {
            text: "secret".into(),
            caret: 6,
            password: true,
        }));
        let line = p.line(now);
        assert_eq!(line.before, "••••••");
        assert!(!line.before.contains("secret"));
    }

    #[test]
    fn empty_atspi_field_does_not_hide_instant_shadow_feedback() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.set_vietnamese(false);
        p.observe_atspi(Some(AtspiSnapshot {
            text: String::new(),
            caret: 0,
            password: false,
        }));
        p.observe_events(&press(KEY_A));
        let line = p.line(now);
        assert_eq!(line.before, "a");
        assert!(!line.is_placeholder());
    }

    #[test]
    fn atspi_overlay_does_not_duplicate_existing_preedit() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.observe_bridge(BridgeEvent::Preedit("tiếng".into()), now);
        p.observe_atspi(Some(AtspiSnapshot {
            text: "gõ tiếng".into(),
            caret: 8,
            password: false,
        }));
        let line = p.line(now);
        assert_eq!(line.source, PreviewSource::Fcitx);
        assert_eq!(line.before, "gõ ");
        assert_eq!(line.preedit, "tiếng");
    }

    #[test]
    fn display_truncates_long_before_from_left_and_keeps_caret_tail() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.set_vietnamese(false);
        for _ in 0..200 {
            p.observe_events(&press(KEY_A));
        }
        let line = p.line(now);
        assert!(line.before.starts_with('…'));
        assert_eq!(line.before.chars().count(), MAX_DISPLAY_BEFORE + 1);
    }

    #[test]
    fn shifted_and_caps_keys_map_like_us_keyboard() {
        let mut p = PreviewState::new();
        let now = Instant::now();
        p.set_vietnamese(false);
        // ShiftedKey emits shift wrapper around KEY_1 -> '!'
        p.observe_events(&[(KEY_LEFTSHIFT, true), (KEY_1, true), (KEY_1, false), (KEY_LEFTSHIFT, false)]);
        let line = p.line(now);
        assert_eq!(line.before, "!");
    }
}
