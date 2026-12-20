//! Pure Vietnamese Telex/VNI shadow renderer used by GlassKey's preview bar.
//!
//! This is intentionally side-effect free: it converts a raw key sequence typed
//! into the current word into the visible preedit string. The exact Fcitx5
//! bridge takes priority when available; this engine is the offline fallback.

/// Supported Vietnamese typing methods for the shadow preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViInputMode {
    #[default]
    Telex,
    Vni,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VowelBase {
    A,
    E,
    I,
    O,
    U,
    Y,
}

impl VowelBase {
    fn from_ascii(lower: char) -> Option<Self> {
        match lower {
            'a' => Some(Self::A),
            'e' => Some(Self::E),
            'i' => Some(Self::I),
            'o' => Some(Self::O),
            'u' => Some(Self::U),
            'y' => Some(Self::Y),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VowelMod {
    None,
    Circumflex,
    Breve,
    Horn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    None,
    Acute,
    Grave,
    Hook,
    Tilde,
    Dot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Vowel {
    base: VowelBase,
    upper: bool,
    modifier: VowelMod,
    tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Vowel(Vowel),
    Consonant { ch: char, upper: bool },
    Raw(char),
}

impl Unit {
    fn vowel_mut(&mut self) -> Option<&mut Vowel> {
        match self {
            Self::Vowel(v) => Some(v),
            _ => None,
        }
    }
}

fn is_vietnamese_letter(ch: char) -> bool {
    ch.is_alphabetic() || ch.is_ascii_digit()
}

/// Returns `true` for characters that continue the current word/preedit.
pub fn is_word_char(ch: char, mode: ViInputMode) -> bool {
    if ch.is_ascii_alphanumeric() {
        return true;
    }
    match mode {
        ViInputMode::Telex => ch.is_ascii_alphabetic(),
        ViInputMode::Vni => ch.is_ascii_alphanumeric() || ch.is_alphabetic(),
    }
}

/// Renders a raw key sequence into its visible preedit string.
pub fn render_preedit(raw: &str, mode: ViInputMode) -> String {
    let mut units: Vec<Unit> = Vec::new();
    for raw_ch in raw.chars() {
        if !raw_ch.is_ascii() {
            units.push(Unit::Raw(raw_ch));
            continue;
        }
        let lower = raw_ch.to_ascii_lowercase();
        let upper = raw_ch.is_ascii_uppercase();
        match mode {
            ViInputMode::Telex => process_telex(&mut units, raw_ch, lower, upper),
            ViInputMode::Vni => process_vni(&mut units, lower, upper),
        }
    }
    units.iter().map(render_unit).collect()
}

fn process_telex(units: &mut Vec<Unit>, raw_ch: char, lower: char, upper: bool) {
    if let Some(base) = VowelBase::from_ascii(lower) {
        if matches!(lower, 'a' | 'e' | 'o')
            && let Some(Unit::Vowel(last)) = units.last_mut()
            && last.base == base
            && last.modifier == VowelMod::None
        {
            last.modifier = VowelMod::Circumflex;
            last.upper |= upper;
            return;
        }
        units.push(Unit::Vowel(Vowel {
            base,
            upper,
            modifier: VowelMod::None,
            tone: Tone::None,
        }));
        return;
    }

    if lower == 'd' {
        if let Some(Unit::Consonant { ch, upper: prev_upper }) = units.last_mut()
            && *ch == 'd'
        {
            *ch = 'đ';
            *prev_upper = *prev_upper || upper;
            return;
        }
        units.push(Unit::Consonant { ch: 'd', upper });
        return;
    }

    if matches!(lower, 's' | 'f' | 'r' | 'x' | 'j') {
        let tone = match lower {
            's' => Tone::Acute,
            'f' => Tone::Grave,
            'r' => Tone::Hook,
            'x' => Tone::Tilde,
            _ => Tone::Dot,
        };
        if apply_tone(units, tone) {
            return;
        }
        units.push(Unit::Consonant { ch: lower, upper });
        return;
    }

    if lower == 'z' {
        if clear_marks(units) {
            return;
        }
        units.push(Unit::Consonant { ch: lower, upper });
        return;
    }

    if lower == 'w' {
        if apply_telex_w(units) {
            return;
        }
        units.push(Unit::Consonant { ch: lower, upper });
        return;
    }

    if raw_ch.is_ascii_alphabetic() {
        units.push(Unit::Consonant { ch: lower, upper });
    } else {
        units.push(Unit::Raw(raw_ch));
    }
}

fn process_vni(units: &mut Vec<Unit>, lower: char, upper: bool) {
    if let Some(base) = VowelBase::from_ascii(lower) {
        if matches!(lower, 'a' | 'e' | 'o')
            && let Some(Unit::Vowel(last)) = units.last_mut()
            && last.base == base
            && last.modifier == VowelMod::None
        {
            last.modifier = VowelMod::Circumflex;
            last.upper |= upper;
            return;
        }
        units.push(Unit::Vowel(Vowel {
            base,
            upper,
            modifier: VowelMod::None,
            tone: Tone::None,
        }));
        return;
    }

    if lower.is_ascii_digit() {
        let has_vowel = units.iter().any(|u| matches!(u, Unit::Vowel(_)));
        match lower {
            '1' | '2' | '3' | '4' | '5' if has_vowel => {
                let tone = match lower {
                    '1' => Tone::Acute,
                    '2' => Tone::Grave,
                    '3' => Tone::Hook,
                    '4' => Tone::Tilde,
                    _ => Tone::Dot,
                };
                let _ = apply_tone(units, tone);
                return;
            }
            '6' if has_vowel => {
                if let Some(v) = last_matching_vowel(units, |v| {
                    matches!(v.base, VowelBase::A | VowelBase::E | VowelBase::O)
                }) {
                    v.modifier = VowelMod::Circumflex;
                } else {
                    units.push(Unit::Raw(lower));
                }
                return;
            }
            '7' if has_vowel => {
                let len = units.len();
                let pair = len >= 2
                    && matches!(
                        (&units[len - 2], &units[len - 1]),
                        (
                            Unit::Vowel(Vowel { base: VowelBase::U, modifier: VowelMod::None, .. }),
                            Unit::Vowel(Vowel { base: VowelBase::O, .. })
                        )
                    );
                if pair {
                    if let Unit::Vowel(v) = &mut units[len - 2] {
                        v.modifier = VowelMod::Horn;
                    }
                    if let Unit::Vowel(v) = &mut units[len - 1] {
                        v.modifier = VowelMod::Horn;
                    }
                } else if let Some(v) = last_matching_vowel(units, |v| {
                    matches!(v.base, VowelBase::O | VowelBase::U)
                }) {
                    v.modifier = VowelMod::Horn;
                } else {
                    units.push(Unit::Raw(lower));
                }
                return;
            }
            '8' if has_vowel => {
                if let Some(v) =
                    last_matching_vowel(units, |v| matches!(v.base, VowelBase::A))
                {
                    v.modifier = VowelMod::Breve;
                } else {
                    units.push(Unit::Raw(lower));
                }
                return;
            }
            '9' => {
                if let Some(Unit::Consonant { ch, .. }) = units.last_mut()
                    && *ch == 'd'
                {
                    *ch = 'đ';
                    return;
                }
                units.push(Unit::Raw(lower));
                return;
            }
            '0' if has_vowel => {
                if clear_marks(units) {
                    return;
                }
                units.push(Unit::Raw(lower));
                return;
            }
            _ => {
                units.push(Unit::Raw(lower));
                return;
            }
        }
    }

    if lower.is_ascii_alphabetic() {
        units.push(Unit::Consonant { ch: lower, upper });
    } else {
        units.push(Unit::Raw(lower));
    }
}

fn apply_telex_w(units: &mut [Unit]) -> bool {
    let len = units.len();
    if len >= 2
        && matches!(
            (&units[len - 2], &units[len - 1]),
            (
                Unit::Vowel(Vowel { base: VowelBase::U, .. }),
                Unit::Vowel(Vowel { base: VowelBase::O, .. })
            )
        )
    {
        if let Unit::Vowel(v) = &mut units[len - 2] {
            v.modifier = VowelMod::Horn;
        }
        if let Unit::Vowel(v) = &mut units[len - 1] {
            v.modifier = VowelMod::Horn;
        }
        return true;
    }
    if let Some(v) = last_matching_vowel(units, |v| v.modifier == VowelMod::None) {
        match v.base {
            VowelBase::A => {
                v.modifier = VowelMod::Breve;
                return true;
            }
            VowelBase::O | VowelBase::U => {
                v.modifier = VowelMod::Horn;
                return true;
            }
            _ => {}
        }
    }
    false
}

fn last_matching_vowel(
    units: &mut [Unit],
    predicate: impl Fn(&Vowel) -> bool,
) -> Option<&mut Vowel> {
    for unit in units.iter_mut().rev() {
        if let Unit::Vowel(v) = unit {
            if predicate(v) {
                return Some(v);
            }
        } else {
            // Only modify vowels in the final contiguous vowel cluster.
            break;
        }
    }
    None
}

fn apply_tone(units: &mut [Unit], tone: Tone) -> bool {
    let Some(idx) = choose_tone_index(units) else {
        return false;
    };
    let previous = match &units[idx] {
        Unit::Vowel(v) => v.tone,
        _ => Tone::None,
    };
    for unit in units.iter_mut() {
        if let Some(v) = unit.vowel_mut() {
            v.tone = Tone::None;
        }
    }
    if previous != tone
        && let Unit::Vowel(v) = &mut units[idx]
    {
        v.tone = tone;
    }
    true
}

fn choose_tone_index(units: &[Unit]) -> Option<usize> {
    let last_vowel = units.iter().rposition(|u| matches!(u, Unit::Vowel(_)))?;
    let mut start = last_vowel;
    while start > 0 && matches!(units[start - 1], Unit::Vowel(_)) {
        start -= 1;
    }
    let mut cluster: Vec<usize> = (start..=last_vowel).collect();

    let modified: Vec<usize> = cluster
        .iter()
        .copied()
        .filter(|&i| matches!(units[i], Unit::Vowel(v) if v.modifier != VowelMod::None))
        .collect();
    if let Some(&last) = modified.last() {
        return Some(last);
    }

    // `qu` and `gi` start with a consonant glide: the first u/i is not the
    // tone-bearing vowel (e.g. quá -> tone on a, già -> tone on a).
    if cluster.len() >= 2 {
        let first = cluster[0];
        let skip = matches!(
            (&units[first], first.checked_sub(1).and_then(|i| units.get(i))),
            (
                Unit::Vowel(Vowel { base: VowelBase::U, .. }),
                Some(Unit::Consonant { ch: 'q', .. }),
            ) | (
                Unit::Vowel(Vowel { base: VowelBase::I, .. }),
                Some(Unit::Consonant { ch: 'g', .. }),
            )
        );
        if skip {
            cluster.remove(0);
        }
    }

    match cluster.len() {
        0 => None,
        1 => Some(cluster[0]),
        2 => Some(cluster[0]),
        len => Some(cluster[len / 2]),
    }
}

fn clear_marks(units: &mut [Unit]) -> bool {
    let has_tone = units
        .iter()
        .any(|u| matches!(u, Unit::Vowel(v) if v.tone != Tone::None));
    if has_tone {
        for unit in units.iter_mut() {
            if let Some(v) = unit.vowel_mut() {
                v.tone = Tone::None;
            }
        }
        return true;
    }
    let has_mod = units
        .iter()
        .any(|u| matches!(u, Unit::Vowel(v) if v.modifier != VowelMod::None));
    if has_mod {
        for unit in units.iter_mut() {
            if let Some(v) = unit.vowel_mut() {
                v.modifier = VowelMod::None;
            }
        }
        return true;
    }
    false
}

fn render_unit(unit: &Unit) -> String {
    match unit {
        Unit::Vowel(v) => {
            let ch = compose_vowel(*v);
            if v.upper {
                ch.to_uppercase().collect()
            } else {
                ch.to_string()
            }
        }
        Unit::Consonant { ch, upper } => {
            if *upper {
                ch.to_uppercase().collect()
            } else {
                ch.to_string()
            }
        }
        Unit::Raw(ch) => ch.to_string(),
    }
}

fn compose_vowel(v: Vowel) -> char {
    match (v.base, v.modifier, v.tone) {
        (VowelBase::A, VowelMod::None, Tone::None) => 'a',
        (VowelBase::A, VowelMod::None, Tone::Acute) => 'á',
        (VowelBase::A, VowelMod::None, Tone::Grave) => 'à',
        (VowelBase::A, VowelMod::None, Tone::Hook) => 'ả',
        (VowelBase::A, VowelMod::None, Tone::Tilde) => 'ã',
        (VowelBase::A, VowelMod::None, Tone::Dot) => 'ạ',
        (VowelBase::A, VowelMod::Circumflex, Tone::None) => 'â',
        (VowelBase::A, VowelMod::Circumflex, Tone::Acute) => 'ấ',
        (VowelBase::A, VowelMod::Circumflex, Tone::Grave) => 'ầ',
        (VowelBase::A, VowelMod::Circumflex, Tone::Hook) => 'ẩ',
        (VowelBase::A, VowelMod::Circumflex, Tone::Tilde) => 'ẫ',
        (VowelBase::A, VowelMod::Circumflex, Tone::Dot) => 'ậ',
        (VowelBase::A, VowelMod::Breve, Tone::None) => 'ă',
        (VowelBase::A, VowelMod::Breve, Tone::Acute) => 'ắ',
        (VowelBase::A, VowelMod::Breve, Tone::Grave) => 'ằ',
        (VowelBase::A, VowelMod::Breve, Tone::Hook) => 'ẳ',
        (VowelBase::A, VowelMod::Breve, Tone::Tilde) => 'ẵ',
        (VowelBase::A, VowelMod::Breve, Tone::Dot) => 'ặ',

        (VowelBase::E, VowelMod::None, Tone::None) => 'e',
        (VowelBase::E, VowelMod::None, Tone::Acute) => 'é',
        (VowelBase::E, VowelMod::None, Tone::Grave) => 'è',
        (VowelBase::E, VowelMod::None, Tone::Hook) => 'ẻ',
        (VowelBase::E, VowelMod::None, Tone::Tilde) => 'ẽ',
        (VowelBase::E, VowelMod::None, Tone::Dot) => 'ẹ',
        (VowelBase::E, VowelMod::Circumflex, Tone::None) => 'ê',
        (VowelBase::E, VowelMod::Circumflex, Tone::Acute) => 'ế',
        (VowelBase::E, VowelMod::Circumflex, Tone::Grave) => 'ề',
        (VowelBase::E, VowelMod::Circumflex, Tone::Hook) => 'ể',
        (VowelBase::E, VowelMod::Circumflex, Tone::Tilde) => 'ễ',
        (VowelBase::E, VowelMod::Circumflex, Tone::Dot) => 'ệ',

        (VowelBase::I, VowelMod::None, Tone::None) => 'i',
        (VowelBase::I, VowelMod::None, Tone::Acute) => 'í',
        (VowelBase::I, VowelMod::None, Tone::Grave) => 'ì',
        (VowelBase::I, VowelMod::None, Tone::Hook) => 'ỉ',
        (VowelBase::I, VowelMod::None, Tone::Tilde) => 'ĩ',
        (VowelBase::I, VowelMod::None, Tone::Dot) => 'ị',

        (VowelBase::O, VowelMod::None, Tone::None) => 'o',
        (VowelBase::O, VowelMod::None, Tone::Acute) => 'ó',
        (VowelBase::O, VowelMod::None, Tone::Grave) => 'ò',
        (VowelBase::O, VowelMod::None, Tone::Hook) => 'ỏ',
        (VowelBase::O, VowelMod::None, Tone::Tilde) => 'õ',
        (VowelBase::O, VowelMod::None, Tone::Dot) => 'ọ',
        (VowelBase::O, VowelMod::Circumflex, Tone::None) => 'ô',
        (VowelBase::O, VowelMod::Circumflex, Tone::Acute) => 'ố',
        (VowelBase::O, VowelMod::Circumflex, Tone::Grave) => 'ồ',
        (VowelBase::O, VowelMod::Circumflex, Tone::Hook) => 'ổ',
        (VowelBase::O, VowelMod::Circumflex, Tone::Tilde) => 'ỗ',
        (VowelBase::O, VowelMod::Circumflex, Tone::Dot) => 'ộ',
        (VowelBase::O, VowelMod::Horn, Tone::None) => 'ơ',
        (VowelBase::O, VowelMod::Horn, Tone::Acute) => 'ớ',
        (VowelBase::O, VowelMod::Horn, Tone::Grave) => 'ờ',
        (VowelBase::O, VowelMod::Horn, Tone::Hook) => 'ở',
        (VowelBase::O, VowelMod::Horn, Tone::Tilde) => 'ỡ',
        (VowelBase::O, VowelMod::Horn, Tone::Dot) => 'ợ',

        (VowelBase::U, VowelMod::None, Tone::None) => 'u',
        (VowelBase::U, VowelMod::None, Tone::Acute) => 'ú',
        (VowelBase::U, VowelMod::None, Tone::Grave) => 'ù',
        (VowelBase::U, VowelMod::None, Tone::Hook) => 'ủ',
        (VowelBase::U, VowelMod::None, Tone::Tilde) => 'ũ',
        (VowelBase::U, VowelMod::None, Tone::Dot) => 'ụ',
        (VowelBase::U, VowelMod::Horn, Tone::None) => 'ư',
        (VowelBase::U, VowelMod::Horn, Tone::Acute) => 'ứ',
        (VowelBase::U, VowelMod::Horn, Tone::Grave) => 'ừ',
        (VowelBase::U, VowelMod::Horn, Tone::Hook) => 'ử',
        (VowelBase::U, VowelMod::Horn, Tone::Tilde) => 'ữ',
        (VowelBase::U, VowelMod::Horn, Tone::Dot) => 'ự',

        (VowelBase::Y, VowelMod::None, Tone::None) => 'y',
        (VowelBase::Y, VowelMod::None, Tone::Acute) => 'ý',
        (VowelBase::Y, VowelMod::None, Tone::Grave) => 'ỳ',
        (VowelBase::Y, VowelMod::None, Tone::Hook) => 'ỷ',
        (VowelBase::Y, VowelMod::None, Tone::Tilde) => 'ỹ',
        (VowelBase::Y, VowelMod::None, Tone::Dot) => 'ỵ',

        // Invalid modifier combinations fall back to the unmodified base vowel.
        (base, _, _) => match base {
            VowelBase::A => 'a',
            VowelBase::E => 'e',
            VowelBase::I => 'i',
            VowelBase::O => 'o',
            VowelBase::U => 'u',
            VowelBase::Y => 'y',
        },
    }
}

/// Legacy helper exported for callers that only need to know whether a character
/// can be part of a session document without committing a word.
pub fn is_session_text_char(ch: char) -> bool {
    is_vietnamese_letter(ch) || ch.is_ascii_punctuation() || ch == ' '
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telex_common_vietnamese_words() {
        let cases = [
            ("tieengs", "tiếng"),
            ("vieetj", "việt"),
            ("nguowif", "người"),
            ("dduowngf", "đường"),
            ("muoons", "muốn"),
            ("hoas", "hóa"),
            ("quas", "quá"),
            ("gias", "giá"),
            ("tooi", "tôi"),
            ("dduowngf", "đường"),
            ("nawm", "năm"),
            ("cowm", "cơm"),
        ];
        for (raw, expected) in cases {
            assert_eq!(render_preedit(raw, ViInputMode::Telex), expected, "{raw}");
        }
    }

    #[test]
    fn telex_preserves_uppercase_and_d_stroke() {
        assert_eq!(render_preedit("VIEETJ", ViInputMode::Telex), "VIỆT");
        assert_eq!(render_preedit("DDuowngf", ViInputMode::Telex), "Đường");
        assert_eq!(render_preedit("Tieengs", ViInputMode::Telex), "Tiếng");
    }

    #[test]
    fn telex_handles_tone_toggle_and_z_reset() {
        assert_eq!(render_preedit("as", ViInputMode::Telex), "á");
        assert_eq!(render_preedit("ass", ViInputMode::Telex), "a");
        assert_eq!(render_preedit("tieengsz", ViInputMode::Telex), "tiêng");
        assert_eq!(render_preedit("tieengs", ViInputMode::Telex), "tiếng");
    }

    #[test]
    fn telex_initial_consonant_modifier_letters_stay_literal_before_vowels() {
        assert_eq!(render_preedit("sach", ViInputMode::Telex), "sach");
        assert_eq!(render_preedit("sachs", ViInputMode::Telex), "sách");
        assert_eq!(render_preedit("xin", ViInputMode::Telex), "xin");
        assert_eq!(render_preedit("rau", ViInputMode::Telex), "rau");
        assert_eq!(render_preedit("wow", ViInputMode::Telex), "wơ");
    }

    #[test]
    fn vni_common_words() {
        assert_eq!(render_preedit("tie6ng1", ViInputMode::Vni), "tiếng");
        assert_eq!(render_preedit("vie6t5", ViInputMode::Vni), "việt");
        assert_eq!(render_preedit("d9u7o7ng2", ViInputMode::Vni), "đường");
        assert_eq!(render_preedit("a8n1", ViInputMode::Vni), "ắn");
    }

    #[test]
    fn word_character_classification() {
        assert!(is_word_char('a', ViInputMode::Telex));
        assert!(is_session_text_char('ư'));
        assert!(is_word_char('6', ViInputMode::Vni));
        assert!(!is_word_char(' ', ViInputMode::Telex));
        assert!(!is_word_char('.', ViInputMode::Vni));
    }
}
