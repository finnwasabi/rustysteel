//! Offline UI locales, shared with the WebView. Display language is not the date/region locale.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};
use windows::{
    core::PWSTR,
    Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME},
};

#[derive(Debug, Deserialize, Serialize)]
pub struct Language {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub languages: Vec<Language>,
    pub messages: BTreeMap<String, BTreeMap<String, String>>,
}

const LOCALES: &str = include_str!("../../../apps/rustysteel-ui/web/locales.json");
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| serde_json::from_str(LOCALES).expect("the packaged locale catalog is valid"));

// The tray and background process need only a tiny fraction of the catalog.
// Serde skips the large WebView dictionary without allocating its strings.
#[derive(Deserialize)]
struct NativeCatalog {
    languages: Vec<Language>,
    #[serde(rename = "nativeMessages")]
    messages: BTreeMap<String, BTreeMap<String, String>>,
}
static NATIVE: LazyLock<NativeCatalog> = LazyLock::new(|| serde_json::from_str(LOCALES).expect("the packaged native locale catalog is valid"));

pub fn catalog() -> &'static Catalog {
    &CATALOG
}

/// Match the ordered, preferred Windows UI languages by exact language subtag.
/// E.g. vi-VN -> vi, but vix is not Vietnamese. Never uses region settings.
pub fn preferred<'a>(names: impl IntoIterator<Item = &'a str>) -> &'static str {
    for name in names {
        let primary = name.split('-').next().unwrap_or_default();
        if let Some(l) = NATIVE
            .languages
            .iter()
            .find(|l| l.id.eq_ignore_ascii_case(name))
            .or_else(|| NATIVE.languages.iter().find(|l| l.id.eq_ignore_ascii_case(primary)))
        {
            return l.id.as_str();
        }
    }
    "en"
}

fn windows_language() -> &'static str {
    let (mut count, mut len) = (0, 0);
    // SAFETY: first query asks for the required UTF-16 MULTI_SZ length; second
    // supplies a writable buffer of exactly that size.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut len) }.is_err() || !(2..=32768).contains(&len) {
        return "en";
    }
    let mut buffer = vec![0u16; len as usize];
    // SAFETY: buffer is writable for len UTF-16 code units; count and len are valid out parameters.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(PWSTR(buffer.as_mut_ptr())), &mut len) }.is_err() {
        return "en";
    }
    let names: Vec<String> = buffer
        .split(|c| *c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    preferred(names.iter().map(String::as_str))
}
static SYSTEM: LazyLock<&'static str> = LazyLock::new(windows_language);

pub fn system_language() -> &'static str {
    *SYSTEM
}

/// Old installations had English only, so do not silently switch them on update.
pub fn resolve(preference: &str, welcomed: bool, system: &str) -> &'static str {
    if preference.is_empty() {
        if welcomed {
            "en"
        } else {
            preferred([system])
        }
    } else {
        NATIVE.languages.iter().find(|l| l.id == preference).map_or("en", |l| l.id.as_str())
    }
}

pub fn configured(general: &crate::config::General) -> &'static str {
    resolve(&general.language, general.welcomed, system_language())
}

/// Substitute each named parameter once, without interpreting values again.
pub fn text(language: &str, key: &str, fallback: &str, args: &[(&str, &str)]) -> String {
    let template = NATIVE
        .messages
        .get(language)
        .and_then(|m| m.get(key))
        .or_else(|| NATIVE.messages.get("en").and_then(|m| m.get(key)))
        .map_or(fallback, String::as_str);
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, tail)) = rest.split_once('{') {
        out.push_str(before);
        if let Some((name, after)) = tail.split_once('}') {
            if let Some((_, value)) = args.iter().find(|(k, _)| *k == name) {
                out.push_str(value);
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = after;
        } else {
            out.push('{');
            rest = tail;
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Render in the currently configured language for back-end notifications.
pub fn message(general: &crate::config::General, key: &str, fallback: &str, args: &[(&str, &str)]) -> String {
    text(configured(general), key, fallback, args)
}

/// A semantic notification travels over IPC, so a running recorder uses the
/// currently selected UI language, even if it started before the user changed it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub key: String,
    pub fallback: String,
    pub args: BTreeMap<String, String>,
}
impl Message {
    pub fn new(key: &str, fallback: &str, args: &[(&str, &str)]) -> Self {
        Self {
            key: key.into(),
            fallback: fallback.into(),
            args: args.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(),
        }
    }
    pub fn render(&self, general: &crate::config::General) -> String {
        let args: Vec<_> = self.args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        message(general, &self.key, &self.fallback, &args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_run_uses_display_language_but_explicit_choice_and_existing_users_are_unchanged() {
        assert_eq!(preferred(["fr-FR", "vi-VN", "en-US"]), "vi");
        assert_eq!(preferred(["en-GB", "vi-VN"]), "en");
        assert_eq!(preferred(["vix", "fr-FR"]), "en");
        assert_eq!(preferred(["VI-vn"]), "vi");
        assert_eq!(preferred(["tr-TR", "en-US"]), "tr");
        assert_eq!(resolve("", false, "vi"), "vi");
        assert_eq!(resolve("", true, "vi"), "en");
        assert_eq!(resolve("en", false, "vi"), "en");
        assert_eq!(resolve("vi", true, "en"), "vi");
        assert_eq!(resolve("unknown", false, "vi"), "en");
        // Unknown locale fallback and user data are not translated as nested placeholders.
        assert_eq!(
            text("xx", "unknown.key", "A {name} B {next}", &[("name", "{next}"), ("next", "X")]),
            "A {next} B X"
        );
    }
    #[test]
    fn semantic_notification_uses_current_preference_and_survives_ipc() {
        let notice = Message::new("native.capture.hotkey", "{key} is taken", &[("key", "Alt+S")]);
        let encoded = serde_json::to_string(&notice).unwrap();
        let decoded: Message = serde_json::from_str(&encoded).unwrap();
        let mut general = crate::config::General {
            language: "en".into(),
            ..Default::default()
        };
        assert_eq!(decoded.render(&general), "Alt+S is taken");
        general.language = "vi".into();
        assert_eq!(decoded.render(&general), "Alt+S đã được dùng");
        general.language = "tr".into();
        assert_eq!(decoded.render(&general), "Alt+S kullanımda");
    }
    #[test]
    fn language_is_backwards_compatible_and_persisted() {
        let old: crate::config::Config = toml::from_str("[general]\nwelcomed = true\n").unwrap();
        assert_eq!(resolve(&old.general.language, old.general.welcomed, "vi"), "en");
        let mut new = old;
        new.general.language = "vi".into();
        let roundtrip: crate::config::Config = toml::from_str(&toml::to_string(&new).unwrap()).unwrap();
        assert_eq!(roundtrip.general.language, "vi");
        assert!(roundtrip.general.welcomed);
    }
}
