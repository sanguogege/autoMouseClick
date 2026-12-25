use cpui::Locale;
use cpui::i18n::Translations;

pub const ZH_CN: &str = "zh-CN";
pub const EN_US: &str = "en-US";

/// The embedded message catalogs. The first language is the source language and the fallback.
pub fn translations() -> Translations {
    Translations::new()
        .add(ZH_CN, include_str!("../locales/zh-CN.ftl"))
        .add(EN_US, include_str!("../locales/en-US.ftl"))
        // The built-in Chinese locale uses a 24-hour clock. Keep the app's 12-hour clock with
        // its morning/afternoon labels when the language is Chinese.
        .locale(ZH_CN, chinese_locale())
}

fn chinese_locale() -> Locale {
    let mut locale = Locale::zh_cn();
    locale.twelve_hour_clock = true;
    locale
}

/// The name of the language the switch button will activate. Language names are always shown
/// in their own language.
pub fn switch_label() -> &'static str {
    if is_chinese() { "English" } else { "中文" }
}

pub fn other_language() -> &'static str {
    if is_chinese() { EN_US } else { ZH_CN }
}

pub(crate) fn is_chinese() -> bool {
    cpui::i18n::language().is_some_and(|tag| tag.starts_with("zh"))
}

#[cfg(test)]
#[path = "i18n_tests.rs"]
mod tests;
