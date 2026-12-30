//! The saved choice is independent of the UI language currently shared by the
//! dashboard and the tray thread. Following the system never pins a locale.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "zh")]
    Chinese,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "ko")]
    Korean,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageChoice {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(untagged)]
    Fixed(Language),
}

use Language::*;

impl LanguageChoice {
    pub const OPTIONS: [Self; 5] = [
        Self::System,
        Self::Fixed(Chinese),
        Self::Fixed(English),
        Self::Fixed(Japanese),
        Self::Fixed(Korean),
    ];

    pub fn resolve(self) -> Language {
        match self {
            Self::System => system_language(),
            Self::Fixed(language) => language,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => tr(
                "跟随系统",
                "Use system language",
                "システム設定に従う",
                "시스템 설정 따르기",
            ),
            Self::Fixed(Chinese) => "简体中文",
            Self::Fixed(English) => "English",
            Self::Fixed(Japanese) => "日本語",
            Self::Fixed(Korean) => "한국어",
        }
    }
}

impl Language {
    pub fn font(self) -> &'static str {
        match (cfg!(windows), self) {
            (true, Japanese) => "Yu Gothic UI",
            (true, Korean) => "Malgun Gothic",
            (true, _) => "Microsoft YaHei UI",
            (false, Japanese) => "Noto Sans CJK JP",
            (false, Korean) => "Noto Sans CJK KR",
            (false, _) => "Noto Sans CJK SC",
        }
    }
}

#[cfg(windows)]
fn system_language() -> Language {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    // PRIMARYLANGID drops the regional sublanguage from the user's UI language.
    match unsafe { GetUserDefaultUILanguage() } & 0x3ff {
        0x04 => Chinese,
        0x11 => Japanese,
        0x12 => Korean,
        _ => English,
    }
}

#[cfg(target_os = "linux")]
fn system_language() -> Language {
    let get = |key| std::env::var(key).ok().filter(|s| !s.is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(get);
    linux_language(locale.as_deref(), get("LANGUAGE").as_deref())
}

#[cfg(any(target_os = "linux", test))]
fn linux_language(locale: Option<&str>, preferred: Option<&str>) -> Language {
    if matches!(locale, Some("C" | "POSIX")) {
        return English;
    }
    preferred
        .into_iter()
        .flat_map(|list| list.split(':'))
        .chain(locale)
        .find_map(|tag| {
            let code = tag.split(['-', '_', '.', '@']).next()?;
            match code.to_ascii_lowercase().as_str() {
                "zh" => Some(Chinese),
                "en" | "c" | "posix" => Some(English),
                "ja" => Some(Japanese),
                "ko" => Some(Korean),
                _ => None,
            }
        })
        .unwrap_or(English)
}

static ACTIVE: AtomicUsize = AtomicUsize::new(English as usize);

pub fn apply(choice: LanguageChoice) {
    let language = choice.resolve();
    ACTIVE.store(language as usize, Ordering::Relaxed);
    gpui_kit::component::set_locale(match language {
        Chinese => "zh-CN",
        English => "en",
        Japanese => "ja",
        Korean => "ko",
    });
}

pub fn current() -> Language {
    [Chinese, English, Japanese, Korean][ACTIVE.load(Ordering::Relaxed)]
}

pub fn tr<'a>(cn: &'a str, en: &'a str, ja: &'a str, ko: &'a str) -> &'a str {
    match current() {
        Chinese => cn,
        English => en,
        Japanese => ja,
        Korean => ko,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_round_trips_independently_of_the_host() {
        for (choice, tag) in LanguageChoice::OPTIONS
            .into_iter()
            .zip(["system", "zh", "en", "ja", "ko"])
        {
            assert_eq!(serde_json::to_value(choice).unwrap(), tag);
            assert_eq!(
                serde_json::from_value::<LanguageChoice>(tag.into()).unwrap(),
                choice
            );
            if let LanguageChoice::Fixed(language) = choice {
                assert_eq!(choice.resolve(), language);
            }
        }
        assert_eq!(LanguageChoice::default(), LanguageChoice::System);
    }

    #[test]
    fn locale_variants_and_preference_order() {
        assert_eq!(linux_language(Some("zh_CN.UTF-8"), None), Chinese);
        assert_eq!(linux_language(Some("JA-jp"), None), Japanese);
        assert_eq!(linux_language(Some("ko_KR.utf8"), None), Korean);
        assert_eq!(linux_language(Some("en_GB"), Some("de:ja:ko")), Japanese);
        assert_eq!(linux_language(Some("C"), Some("zh")), English);
        assert_eq!(linux_language(Some("fr_FR"), None), English);
    }
}
