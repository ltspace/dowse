//! 检索用字符归一：小写 + 拉丁字母去变音符号（`é → e`、`ç → c`、`œ → oe`）。
//!
//! 索引侧分词器、查询侧解析与高亮必须共用这一份口径，否则会出现“搜得到但不高亮”
//! 或“索引折叠了、查询没折叠”的漏召回。
//!
//! 只折叠拉丁文字：西里尔 `й`、假名 `が` 等的附加符号属于字母本身，去掉会变成另一个
//! 字，这些文字仅做小写。NFD（macOS 常见的 `e` + U+0301）与 NFC（`é`）归一结果一致。

use unicode_normalization::char::decompose_canonical;
use unicode_script::{Script, UnicodeScript};

/// 组合用变音符号。排除该区段里本身算字母的码点（如 U+0345、U+0363..U+036F），
/// 保证任何以字母数字开头的词折叠后都非空。
pub(crate) fn is_combining_accent(ch: char) -> bool {
    matches!(ch, '\u{300}'..='\u{36F}') && !ch.is_alphanumeric()
}

/// 把单个字符归一后逐个交给 `emit`；组合变音符号不产出任何字符，`œ`/`æ` 产出两个。
pub(crate) fn fold_char(ch: char, mut emit: impl FnMut(char)) {
    if ch.is_ascii() {
        emit(ch.to_ascii_lowercase());
        return;
    }
    if is_combining_accent(ch) {
        return;
    }
    if ch.script() != Script::Latin {
        ch.to_lowercase().for_each(emit);
        return;
    }
    decompose_canonical(ch, |base| match base {
        'œ' | 'Œ' => ['o', 'e'].into_iter().for_each(&mut emit),
        'æ' | 'Æ' => ['a', 'e'].into_iter().for_each(&mut emit),
        _ if is_combining_accent(base) => {}
        _ => base.to_lowercase().for_each(&mut emit),
    });
}

/// 把 `ch` 的检索归一形式追加到 `out`。
pub fn push_folded(ch: char, out: &mut String) {
    fold_char(ch, |c| out.push(c));
}

/// 返回整串的检索归一形式（大小写与拉丁变音符号均不敏感）。
pub fn fold_for_search(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        push_folded(ch, &mut out);
    }
    out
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
    fn nfd_and_nfc_fold_identically() {
        assert_eq!(fold_for_search("re\u{301}sume\u{301}"), "resume");
        assert_eq!(fold_for_search("c\u{327}a"), fold_for_search("ça"));
    }

    #[test]
    fn non_latin_scripts_keep_their_marks() {
        assert_eq!(fold_for_search("Йод が 한국어 财务"), "йод が 한국어 财务");
    }
}
