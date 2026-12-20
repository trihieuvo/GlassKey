//! Fcitx5 session D-Bus client and concise input-method pill formatting.

use zbus::Connection;

use crate::message::ImInfo;

/// Session D-Bus proxy for `org.fcitx.Fcitx5` controller interface.
#[zbus::proxy(
    interface = "org.fcitx.Fcitx.Controller1",
    default_service = "org.fcitx.Fcitx5",
    default_path = "/controller"
)]
pub trait FcitxController {
    #[zbus(name = "CurrentInputMethod")]
    fn current_input_method(&self) -> zbus::Result<String>;

    #[zbus(name = "CurrentInputMethodGroup")]
    fn current_input_method_group(&self) -> zbus::Result<String>;

    #[zbus(name = "InputMethodGroupInfo")]
    fn input_method_group_info(
        &self,
        group_name: &str,
    ) -> zbus::Result<(String, Vec<(String, String)>)>;

    #[zbus(name = "SetCurrentIM")]
    fn set_current_im(&self, im_name: &str) -> zbus::Result<()>;

    #[zbus(name = "Toggle")]
    fn toggle(&self) -> zbus::Result<()>;
}

/// Formats a raw Fcitx5 input method name into a short, readable pill label.
///
/// Examples:
/// - `"lotus"` -> `"VI · lotus"`
/// - `"keyboard-us"` -> `"EN · US"`
/// - `"keyboard-gb"` -> `"EN · GB"`
/// - `"unikey"` -> `"VI · unikey"`
/// - `"bamboo"` -> `"VI · bamboo"`
/// - `"keyboard-fr"` -> `"FR · FR"`
pub fn format_im_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "IM".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();

    if let Some(layout) = lower.strip_prefix("keyboard-") {
        let code = layout.split('-').next().unwrap_or(layout);
        let upper = code.to_ascii_uppercase();
        let lang = match code {
            "us" | "gb" | "uk" | "au" | "ca" | "ie" | "nz" => "EN",
            "vn" => "VI",
            _ => upper.as_str(),
        };
        return format!("{lang} · {upper}");
    }

    if lower.contains("lotus")
        || lower.contains("unikey")
        || lower.contains("bamboo")
        || lower.contains("telex")
        || lower.contains("vni")
    {
        let short = trimmed
            .strip_prefix("ibus-")
            .unwrap_or(trimmed)
            .split('/')
            .next_back()
            .unwrap_or(trimmed);
        return format!("VI · {short}");
    }

    if lower.contains("pinyin") || lower.contains("rime") || lower.contains("libpinyin") {
        return format!("ZH · {trimmed}");
    }
    if lower.contains("mozc") || lower.contains("anthy") || lower.contains("kkc") {
        return format!("JA · {trimmed}");
    }
    if lower.contains("hangul") {
        return format!("KO · {trimmed}");
    }

    trimmed.to_owned()
}

/// Computes the next input method name in the group cycle after `current`.
pub fn next_im_name(current: &str, group_ims: &[(String, String)]) -> Option<String> {
    if group_ims.len() < 2 {
        return None;
    }
    let idx = group_ims.iter().position(|(name, _)| name == current)?;
    let next_idx = (idx + 1) % group_ims.len();
    let next_name = &group_ims[next_idx].0;
    if next_name == current {
        None
    } else {
        Some(next_name.clone())
    }
}

/// Returns `true` when the raw Fcitx5 input method name composes Vietnamese.
pub fn is_vietnamese_im(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("lotus")
        || lower.contains("unikey")
        || lower.contains("bamboo")
        || lower.contains("telex")
        || lower.contains("vni")
        || lower == "keyboard-vn"
        || lower.starts_with("keyboard-vn-")
}

/// Queries the active Fcitx5 IM via the session bus. Returns `None` if Fcitx5 is absent.
pub async fn fetch_current_im(conn: &Connection) -> Option<ImInfo> {
    let proxy = FcitxControllerProxy::new(conn).await.ok()?;
    let raw = proxy.current_input_method().await.ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    Some(ImInfo {
        label: format_im_label(&raw),
        raw_name: raw,
    })
}

/// Cycles or toggles Fcitx5's input method and returns the refreshed IM pill info.
pub async fn cycle_input_method(conn: &Connection) -> Option<ImInfo> {
    let proxy = FcitxControllerProxy::new(conn).await.ok()?;
    let current = proxy.current_input_method().await.ok()?;
    let group_name = proxy
        .current_input_method_group()
        .await
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Default".to_owned());

    let group_ims = proxy
        .input_method_group_info(&group_name)
        .await
        .ok()
        .map(|(_, list)| list)
        .unwrap_or_default();

    let next_candidate = next_im_name(&current, &group_ims);

    if group_ims.len() > 2
        && let Some(ref target) = next_candidate
    {
        let _ = proxy.set_current_im(target).await;
    } else {
        let _ = proxy.toggle().await;
        // If Toggle() left the IM unchanged (e.g. inactive state or single-mode engine),
        // switch directly to the next IM in the group.
        if let Ok(after) = proxy.current_input_method().await
            && after == current
            && let Some(ref target) = next_candidate
        {
            let _ = proxy.set_current_im(target).await;
        }
    }

    let refreshed = proxy.current_input_method().await.ok()?;
    Some(ImInfo {
        label: format_im_label(&refreshed),
        raw_name: refreshed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_vietnamese_input_methods() {
        assert!(is_vietnamese_im("lotus"));
        assert!(is_vietnamese_im("unikey"));
        assert!(is_vietnamese_im("ibus-bamboo"));
        assert!(is_vietnamese_im("keyboard-vn"));
        assert!(!is_vietnamese_im("keyboard-us"));
        assert!(!is_vietnamese_im("pinyin"));
    }

    #[test]
    fn formats_known_input_methods() {
        assert_eq!(format_im_label("lotus"), "VI · lotus");
        assert_eq!(format_im_label("unikey"), "VI · unikey");
        assert_eq!(format_im_label("ibus-bamboo"), "VI · bamboo");
        assert_eq!(format_im_label("keyboard-us"), "EN · US");
        assert_eq!(format_im_label("keyboard-gb"), "EN · GB");
        assert_eq!(format_im_label("keyboard-fr"), "FR · FR");
        assert_eq!(format_im_label("keyboard-vn"), "VI · VN");
        assert_eq!(format_im_label("keyboard-us-intl"), "EN · US");
        assert_eq!(format_im_label("mozc"), "JA · mozc");
        assert_eq!(format_im_label("pinyin"), "ZH · pinyin");
        assert_eq!(format_im_label("hangul"), "KO · hangul");
        assert_eq!(format_im_label("custom-im"), "custom-im");
        assert_eq!(format_im_label("   "), "IM");
    }

    #[test]
    fn next_im_cycles_across_group_list() {
        let two = vec![
            ("keyboard-us".to_owned(), String::new()),
            ("lotus".to_owned(), String::new()),
        ];
        assert_eq!(next_im_name("lotus", &two), Some("keyboard-us".to_owned()));
        assert_eq!(next_im_name("keyboard-us", &two), Some("lotus".to_owned()));
        assert_eq!(next_im_name("missing", &two), None);

        let three = vec![
            ("keyboard-us".to_owned(), String::new()),
            ("lotus".to_owned(), String::new()),
            ("mozc".to_owned(), String::new()),
        ];
        assert_eq!(next_im_name("lotus", &three), Some("mozc".to_owned()));
        assert_eq!(next_im_name("mozc", &three), Some("keyboard-us".to_owned()));

        let one = vec![("keyboard-us".to_owned(), String::new())];
        assert_eq!(next_im_name("keyboard-us", &one), None);
    }
}
