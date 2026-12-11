//! User-facing messages in English and French. `T::new(lang).t(key, vars)` substitutes `{placeholder}`s.
//! The catalogs are in `i18n_catalog.rs` (generated from the former src/i18n.js).

use crate::i18n_catalog::{EN, FR};

pub const LANGS: [&str; 2] = ["en", "fr"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct T {
    lang: &'static str,
}

fn lookup(cat: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    cat.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| cat[i].1)
}

/// The catalog text of `key` (English when the language lacks it, the key itself when nobody has it).
fn template(lang: &str, key: &str) -> String {
    let cat = if lang == "fr" { FR } else { EN };
    lookup(cat, key).or_else(|| lookup(EN, key)).unwrap_or(key).to_string()
}

/// Replaces each `{name}` found in `vars`; an unknown placeholder is left as it is.
fn format(template: &str, vars: &[(&str, &str)]) -> String {
    if vars.is_empty() {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if !after[..close].is_empty() && after[..close].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
                match vars.iter().find(|(k, _)| *k == &after[..close]) {
                    Some((_, v)) => out.push_str(v),
                    None => out.push_str(&rest[open..open + close + 2]),
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

impl T {
    /// An unknown language falls back to English.
    pub fn new(lang: &str) -> T {
        T { lang: if lang == "fr" { "fr" } else { "en" } }
    }

    pub fn lang(&self) -> &'static str {
        self.lang
    }

    pub fn t(&self, key: &str, vars: &[(&str, &str)]) -> String {
        format(&template(self.lang, key), vars)
    }
}

/// The user's locale name on Windows ("fr-FR"), where the LANG variables are usually not set.
#[cfg(windows)]
fn windows_locale() -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }
    let mut name = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    // SAFETY: the buffer is writable for the length given, and the call writes at most that
    let written = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if written > 1 { String::from_utf16_lossy(&name[..written as usize - 1]) } else { String::new() }
}

#[cfg(not(windows))]
fn windows_locale() -> String {
    String::new()
}

/// 'fr' when the locale starts with "fr" (case-insensitive), else 'en'. `env` is the first of
/// MAPSCRAPER_LANG, LC_ALL, LANG that is set; the system locale is used when it does not start with two letters.
pub fn detect_from(env: &str, system_locale: impl FnOnce() -> String) -> &'static str {
    let mut locale = env.to_string();
    if !locale.chars().take(2).all(|c| c.is_ascii_alphabetic()) || locale.chars().count() < 2 {
        locale = system_locale();
    }
    if locale.to_ascii_lowercase().starts_with("fr") { "fr" } else { "en" }
}

pub fn detect_lang() -> &'static str {
    let env = ["MAPSCRAPER_LANG", "LC_ALL", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default();
    detect_from(&env, windows_locale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_are_sorted_and_complete() {
        for cat in [EN, FR] {
            assert!(cat.windows(2).all(|w| w[0].0 < w[1].0), "sorted by key");
        }
        assert_eq!(EN.len(), FR.len());
        assert!(EN.iter().zip(FR).all(|(a, b)| a.0 == b.0));
    }

    #[test]
    fn placeholders_and_fallbacks() {
        let t = T::new("en");
        assert_eq!(t.t("error.vmfNotFound", &[("file", "a.vmf")]), "VMF not found: a.vmf");
        assert_eq!(t.t("error.vmfNotFound", &[]), "VMF not found: {file}");
        assert_eq!(t.t("no.such.key", &[]), "no.such.key");
        assert_eq!(T::new("fr").t("phase.vmf", &[]), "Lecture du VMF");
        assert_eq!(T::new("de").lang(), "en");
    }

    #[test]
    fn language_detection() {
        assert_eq!(detect_from("fr_FR.UTF-8", String::new), "fr");
        assert_eq!(detect_from("C", || "fr-FR".into()), "fr");
        assert_eq!(detect_from("", || "en-US".into()), "en");
        assert_eq!(detect_from("EN_us", || "fr".into()), "en");
    }
}
