//! 检索用字符归一：小写 + 拉丁/希腊字母去变音符号（`é → e`、`ł → l`、`œ → oe`、`ς → σ`）。
//!
//! 索引侧分词器、查询侧解析与高亮必须共用这一份口径，否则会出现“搜得到但不高亮”
//! 或“索引折叠了、查询没折叠”的漏召回。
//!
//! 带变音符号的词在索引里同时保留原写法（小写 NFC）与归一写法，查询也两种都试。旧索引只有
//! 原写法，因此不必重建也照常可用，新写入的文件则自动支持不带符号的查询。
//!
//! 归一以“字形簇”（基字 + 其后的组合变音符号）为单位，使 NFD（macOS 常见的 `e` +
//! U+0301）与 NFC（`é`）结果一致。西里尔 `й`、`ё` 等的附加符号属于字母本身，去掉会
//! 变成另一个词，因此其他文字只把 NFD 合成回 NFC 再小写；合成不了的（如俄语重音符）
//! 不区分词义，直接丢弃。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::{compose, decompose_canonical};
use unicode_script::{Script, UnicodeScript};

/// 组合用变音符号。排除 U+0363..U+036F：它们是独立的中古拉丁字母，不是重音。
pub(crate) fn is_combining_accent(ch: char) -> bool {
    matches!(ch, '\u{300}'..='\u{362}')
}

/// 能构成词的字符。U+0345 虽算字母，但只能依附基字，不能独立起词。
pub(crate) fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() && !is_combining_accent(ch)
}

/// `text` 开头第一个字形簇的字节长度（空串为 0）。
pub(crate) fn cluster_len(text: &str) -> usize {
    text.char_indices()
        .skip(1)
        .find(|&(_, ch)| !is_combining_accent(ch))
        .map_or(text.len(), |(idx, _)| idx)
}

/// 没有规范分解的拉丁字母与希腊词尾 sigma 的归一；入参已小写。
fn emit_base(lower: char, emit: &mut impl FnMut(char)) {
    let mapped = match lower {
        'œ' => "oe",
        'æ' => "ae",
        'ß' => "ss",
        'þ' => "th",
        'ł' => "l",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ħ' => "h",
        'ŧ' => "t",
        'ı' => "i",
        'ſ' => "s",
        'ς' => "σ",
        _ => return emit(lower),
    };
    mapped.chars().for_each(emit);
}

/// 把单个字形簇归一后逐字符交给 `emit`；孤立的组合符号不产出任何字符。
pub(crate) fn fold_cluster(cluster: &str, mut emit: impl FnMut(char)) {
    let mut chars = cluster.chars();
    let Some(base) = chars.next() else {
        return;
    };
    if base.is_ascii() {
        emit(base.to_ascii_lowercase());
        return;
    }
    if is_combining_accent(base) {
        return;
    }
    if matches!(base.script(), Script::Latin | Script::Greek) {
        decompose_canonical(base, |part| {
            if !is_combining_accent(part) {
                part.to_lowercase().for_each(|lc| emit_base(lc, &mut emit));
            }
        });
        return;
    }
    let composed = chars.fold(base, |acc, mark| compose(acc, mark).unwrap_or(acc));
    composed.to_lowercase().for_each(emit);
}

/// 逐个字形簇回调 `(原文字节区间, 归一文本)`，供高亮维护归一前后的字节映射。
pub fn for_each_folded_cluster(text: &str, mut f: impl FnMut(Range<usize>, &str)) {
    let mut folded = String::new();
    let mut start = 0usize;
    while start < text.len() {
        let end = start + cluster_len(&text[start..]);
        folded.clear();
        fold_cluster(&text[start..end], |c| folded.push(c));
        f(start..end, &folded);
        start = end;
    }
}

/// 把 `text` 的检索归一形式追加到 `out`。
pub(crate) fn push_folded(text: &str, out: &mut String) {
    let mut start = 0usize;
    while start < text.len() {
        let end = start + cluster_len(&text[start..]);
        fold_cluster(&text[start..end], |c| out.push(c));
        start = end;
    }
}

/// 返回整串的检索归一形式（大小写与拉丁/希腊变音符号均不敏感）。
pub fn fold_for_search(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_folded(text, &mut out);
    out
}

/// 把 `text` 的小写形式追加到 `out`：保留变音符号，NFD 合成为 NFC。
pub(crate) fn push_lowercase(text: &str, out: &mut String) {
    if text.is_ascii() {
        out.extend(text.chars().map(|ch| ch.to_ascii_lowercase()));
    } else {
        out.extend(text.nfc().flat_map(char::to_lowercase));
    }
}

/// 归一结果恰为 `folded` 的全部拉丁/希腊字母（如 `"e"` → `eEéÉ…`、`"oe"` → `œŒ`），
/// 供只能匹配原文的正则字段展开成字符类。
pub(crate) fn letters_folding_to(folded: &str) -> Option<&'static str> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let mut table: HashMap<String, String> = HashMap::new();
            let letters = ('A'..='Z')
                .chain('a'..='z')
                .chain('\u{C0}'..='\u{24F}')
                .chain('\u{370}'..='\u{3FF}')
                .chain('\u{1E00}'..='\u{1FFF}')
                .chain(['\u{212A}', '\u{212B}'])
                .filter(|ch| ch.is_alphabetic());
            for ch in letters {
                let mut utf8 = [0u8; 4];
                let key = fold_for_search(ch.encode_utf8(&mut utf8));
                table.entry(key).or_default().push(ch);
            }
            table
        })
        .get(folded)
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_french_letters_and_ligatures() {
        assert_eq!(
            fold_for_search("ÀÂÄ ÇÉÈÊË ÎÏ ÔÖ ÙÛÜ Ÿ àâä çéèêë îï ôö ùûü ÿ"),
            "aaa ceeee ii oo uuu y aaa ceeee ii oo uuu y"
        );
        assert_eq!(
            fold_for_search("Œuvre cœur ex æquo ǽ"),
            "oeuvre coeur ex aequo ae"
        );
    }

    #[test]
    fn folds_latin_letters_without_canonical_decomposition() {
        assert_eq!(
            fold_for_search("Łódź Ørsted ǿ STRAẞE straße đường Þór ıİ Ħ"),
            "lodz orsted o strasse strasse duong thor ii h"
        );
    }

    #[test]
    fn nfd_and_nfc_fold_identically() {
        for (nfc, nfd) in [
            ("résumé", "re\u{301}sume\u{301}"),
            ("ça", "c\u{327}a"),
            ("Мой", "Мои\u{306}"),
            ("ёлка", "е\u{308}лка"),
            ("άλφα", "α\u{301}λφα"),
            ("ᾴ", "α\u{301}\u{345}"),
        ] {
            assert_eq!(fold_for_search(nfc), fold_for_search(nfd), "{nfc}");
        }
    }

    #[test]
    fn cyrillic_keeps_letter_identity_and_drops_stress_marks() {
        assert_eq!(fold_for_search("Мои\u{306}"), "мой");
        assert_ne!(fold_for_search("вои\u{306}на"), fold_for_search("воина"));
        assert_eq!(fold_for_search("за\u{301}мок"), "замок");
        assert_eq!(fold_for_search("が 한국어 财务"), "が 한국어 财务");
    }

    #[test]
    fn greek_final_sigma_matches_in_every_case() {
        assert_eq!(fold_for_search("ΛΟΓΟΣ"), fold_for_search("λόγος"));
    }
}
