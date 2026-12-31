//! 面向用户的文案语言（中文 / 英文 / 法文）。
//!
//! 进程级全局设置，默认 [`Lang::Zh`]：桌面端和 MCP server 不调用 [`set_lang`]，
//! 看到的库内错误文案保持原样；只有 CLI 会在启动时按用户语言切换。
//!
//! 中文原文写在代码里，译文在 `locales/*.po`，用法见 `locales/README.md`。

use std::sync::atomic::{AtomicU8, Ordering};

/// 文案语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// 中文（默认）。
    Zh,
    /// 英文。
    En,
    /// 法文。
    Fr,
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::Zh as u8);

impl Lang {
    /// 解析语言标记，大小写不敏感，只看主语言：`fr`、`fr-FR`、`zh_CN.UTF-8` 都可以。
    /// 不支持的语言返回 `None`。
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag.trim().split(['-', '_', '.']).next()?;
        match primary.to_ascii_lowercase().as_str() {
            "zh" => Some(Self::Zh),
            "en" => Some(Self::En),
            "fr" => Some(Self::Fr),
            _ => None,
        }
    }

    /// 系统界面语言；不是中文或法文时一律用英文。
    pub fn detect_system() -> Self {
        system_lang().unwrap_or(Self::En)
    }
}

#[cfg(windows)]
fn system_lang() -> Option<Lang> {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;

    // LANGID 低 10 位是主语言：0x04 中文，0x0c 法文。
    match unsafe { GetUserDefaultUILanguage() } & 0x3ff {
        0x04 => Some(Lang::Zh),
        0x0c => Some(Lang::Fr),
        _ => None,
    }
}

#[cfg(not(windows))]
fn system_lang() -> Option<Lang> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .and_then(|tag| Lang::from_tag(&tag))
}

/// 当前文案语言。
pub fn lang() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        x if x == Lang::En as u8 => Lang::En,
        x if x == Lang::Fr as u8 => Lang::Fr,
        _ => Lang::Zh,
    }
}

/// 设置整个进程的文案语言。
pub fn set_lang(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// `(原文, [英文, 法文])`，由 `build.rs` 从 `locales/*.po` 生成，按原文排序。
static TEXTS: &[(&str, [&str; 2])] = include!(concat!(env!("OUT_DIR"), "/tr_table.rs"));

/// 按当前语言给出不带参数的文案，没有译文时返回原文。带参数的用 `tr!`。
#[doc(hidden)]
pub fn tr_str(zh: &'static str) -> &'static str {
    translation(zh, lang()).unwrap_or(zh)
}

/// 原文在指定语言下的译文；中文没有译文。
#[doc(hidden)]
pub fn translation(zh: &str, lang: Lang) -> Option<&'static str> {
    let column = match lang {
        Lang::Zh => return None,
        Lang::En => 0,
        Lang::Fr => 1,
    };
    let row = TEXTS.binary_search_by(|(id, _)| (*id).cmp(zh)).ok()?;
    Some(TEXTS[row].1[column])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_tag_reads_the_primary_language_only() {
        assert_eq!(Lang::from_tag("fr"), Some(Lang::Fr));
        assert_eq!(Lang::from_tag(" FR-ca "), Some(Lang::Fr));
        assert_eq!(Lang::from_tag("zh_CN.UTF-8"), Some(Lang::Zh));
        assert_eq!(Lang::from_tag("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_tag("de"), None);
        assert_eq!(Lang::from_tag("french"), None);
        assert_eq!(Lang::from_tag(""), None);
    }
}
