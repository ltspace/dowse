//! 内容分词器：把文本按"汉字 / 非汉字"切成一段段，汉字段交给 jieba 继续
//! 按中文习惯切词，非汉字段（拉丁字母、数字、标点、空白等）按字母数字连续
//! 段切成词；两侧产出的 token 一律小写归一。索引时，带拉丁/希腊变音符号的词在同一位置
//! 另发一个去掉符号的 token（见 `crate::fold`）。
//!
//! 为什么要在 jieba 外面套这层：`tantivy_jieba` 直接把整串喂给 jieba 的
//! 中文 HMM 统计分词，遇到英文/连字符串（如 `glimmerfrost-9931-unique-marker`）
//! 会按中文习惯乱切，而且"整篇一起切"和"单独查询词切"两次结果不一致，
//! 导致子词搜不到。这里先把汉字和非汉字分开：只有真正的汉字才进 jieba，
//! 其余走确定性的字母数字切分，两侧口径一致，`api` 能搜到 `API`、
//! `covid` 能搜到 `covid-19`。
//!
//! offset 语义是硬约束：每个 token 的 `offset_from`/`offset_to` 必须是**原始**
//! 输入串里的精确字节下标——搜索侧的摘要/高亮会拿这些区间去切原文，错一个
//! 字节就是切串 panic，不只是搜错。所以汉字段喂给 jieba 后要把它给出的
//! 段内 offset 加回该段在原串里的字节基址。

use std::collections::{HashSet, VecDeque};

use tantivy::tokenizer::{Token, TokenStream, Tokenizer};
use unicode_script::{Script, UnicodeScript};

use crate::fold::{cluster_len, is_combining_accent, is_word_char, push_folded, push_lowercase};

/// 索引期为普通字母数字词生成的最长前缀。更长的极端输入在查询侧改走
/// Tantivy 的正则自动机，不让超长 URL/哈希制造二次方级别的索引膨胀。
pub(crate) const AUTOCOMPLETE_MAX_PREFIX_CHARS: usize = 64;

/// 这个码点之前没有汉字、假名或谚文（谚文字母从 U+1100 开始）。查 script 表是二分查找，
/// 而切词对每个字符都要判定，先按码点排除西文能省下切词的大部分时间。
const FIRST_CJK: char = '\u{1100}';

/// autocomplete 使用的 CJK script 判定，对齐 Lucene CJKBigramFilter 覆盖的
/// Han / Hiragana / Katakana / Hangul，而不是手写几个迟早漏掉的码点区间。
pub(crate) fn is_cjk(ch: char) -> bool {
    ch >= FIRST_CJK
        && matches!(
            ch.script(),
            Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul
        )
}

/// 主相关性字段只有 Han 交给 jieba；日文假名和韩文谚文在 `MixedTokenizer` 中按单字符切分，
/// 与 `CjkCharTokenizer` 逐字口径保持一致，避免整句假名/谚文黏连成巨型单 token。
fn is_jieba_han(ch: char) -> bool {
    ch >= FIRST_CJK && ch.script() == Script::Han
}

fn is_non_han_cjk(ch: char) -> bool {
    ch >= FIRST_CJK
        && matches!(
            ch.script(),
            Script::Hiragana | Script::Katakana | Script::Hangul
        )
}

/// 带变音符号的词以哪种写法输出。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// 同一位置先发原写法、再发归一写法；两者相同时只发一个。只用于写索引：
    /// tantivy 的 `QueryParser` 会把同一位置的多个 token 当成必须全部命中的短语。
    Both,
    /// 只发原写法（小写 NFC），用于解析查询。
    Original,
    /// 只发归一写法，用于高亮。
    Folded,
}

/// 混合分词器：汉字段走 jieba，非汉字段按字母数字切，全部小写。
#[derive(Clone)]
pub(crate) struct MixedTokenizer {
    jieba: tantivy_jieba::JiebaTokenizer,
    spelling: Spelling,
}

impl MixedTokenizer {
    /// 写索引用。
    pub(crate) fn for_indexing() -> Self {
        Self::with(Spelling::Both)
    }

    /// 解析查询用：每个词只有一个 token，保留变音符号。
    pub(crate) fn for_queries() -> Self {
        Self::with(Spelling::Original)
    }

    /// 高亮用：每个词只有一个 token，去掉变音符号。
    pub(crate) fn folded() -> Self {
        Self::with(Spelling::Folded)
    }

    fn with(spelling: Spelling) -> Self {
        Self {
            jieba: tantivy_jieba::JiebaTokenizer::new(),
            spelling,
        }
    }
}

impl Tokenizer for MixedTokenizer {
    type TokenStream<'a> = MixedTokenStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> MixedTokenStream<'a> {
        MixedTokenStream {
            jieba: &mut self.jieba,
            spelling: self.spelling,
            pending_folded: None,
            text,
            cursor: 0,
            position: 0,
            non_cjk_range: None,
            cjk_queue: VecDeque::new(),
            token: Token::default(),
        }
    }
}

/// 惰性混合分词流：非汉字段逐词原地复用单个 `Token`（O(1) 内存），汉字段按
/// 连续汉字 run（通常被标点/空白切开）交给 jieba 分词，避免把整份 20 MB 文件
/// 一次性物化成上千万个 `Token` 的 `Vec`。
pub(crate) struct MixedTokenStream<'a> {
    jieba: &'a mut tantivy_jieba::JiebaTokenizer,
    spelling: Spelling,
    /// 当前词的归一写法，等着在同一位置发出。
    pending_folded: Option<String>,
    text: &'a str,
    cursor: usize,
    position: usize,
    non_cjk_range: Option<(usize, usize)>,
    cjk_queue: VecDeque<Token>,
    token: Token,
}

impl<'a> MixedTokenStream<'a> {
    fn set_word_token(&mut self, offset_from: usize, offset_to: usize) {
        let word = &self.text[offset_from..offset_to];
        self.token.offset_from = offset_from;
        self.token.offset_to = offset_to;
        self.token.position = self.position;
        self.token.position_length = 1;
        self.token.text.clear();
        self.position += 1;
        if self.spelling == Spelling::Folded {
            push_folded(word, &mut self.token.text);
            return;
        }
        push_lowercase(word, &mut self.token.text);
        if self.spelling == Spelling::Both && !word.is_ascii() {
            let mut folded = String::with_capacity(word.len());
            push_folded(word, &mut folded);
            if folded != self.token.text {
                self.pending_folded = Some(folded);
            }
        }
    }

    fn next_non_cjk_token(&mut self) -> bool {
        let Some((mut cur, end)) = self.non_cjk_range else {
            return false;
        };
        let slice = &self.text[cur..end];
        let mut span_start: Option<usize> = None;
        for (rel, ch) in slice.char_indices() {
            if is_non_han_cjk(ch) {
                if let Some(start) = span_start.take() {
                    // 先吐出紧邻在假名/谚文前的拉丁/数字词，游标停在当前假名/谚文字符处。
                    let offset_from = cur + start;
                    let offset_to = cur + rel;
                    self.non_cjk_range = Some((offset_to, end));
                    self.set_word_token(offset_from, offset_to);
                    return true;
                }
                let offset_from = cur + rel;
                let offset_to = offset_from + ch.len_utf8();
                self.non_cjk_range = if offset_to < end {
                    Some((offset_to, end))
                } else {
                    None
                };
                self.token.offset_from = offset_from;
                self.token.offset_to = offset_to;
                self.token.position = self.position;
                self.token.position_length = 1;
                self.token.text.clear();
                for lower in ch.to_lowercase() {
                    self.token.text.push(lower);
                }
                self.position += 1;
                return true;
            } else if is_word_char(ch) {
                span_start.get_or_insert(rel);
            } else if span_start.is_some() && is_combining_accent(ch) {
                // NFD 变音符号属于当前词，不能把 `e` + U+0301 从中间切开。
            } else if let Some(start) = span_start.take() {
                let offset_from = cur + start;
                let offset_to = cur + rel;
                cur = offset_to + ch.len_utf8();
                self.non_cjk_range = if cur < end { Some((cur, end)) } else { None };
                self.set_word_token(offset_from, offset_to);
                return true;
            }
        }
        if let Some(start) = span_start {
            let offset_from = cur + start;
            self.non_cjk_range = None;
            self.set_word_token(offset_from, end);
            return true;
        }
        self.non_cjk_range = None;
        false
    }

    fn load_next_run(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        let run_start = self.cursor;
        let rest = &self.text[run_start..];
        let mut chars = rest.char_indices();
        let Some((_, first_ch)) = chars.next() else {
            return false;
        };
        let is_han_run = is_jieba_han(first_ch);
        let mut run_end = self.text.len();
        for (rel, ch) in chars {
            if is_jieba_han(ch) != is_han_run {
                run_end = run_start + rel;
                break;
            }
        }
        self.cursor = run_end;
        if is_han_run {
            let run = &self.text[run_start..run_end];
            let mut stream = self.jieba.token_stream(run);
            let mut raw_tokens: Vec<(usize, usize, String)> = Vec::new();
            while stream.advance() {
                let tok = stream.token();
                if tok.offset_from < tok.offset_to {
                    raw_tokens.push((tok.offset_from, tok.offset_to, tok.text.to_lowercase()));
                }
            }
            if !raw_tokens.is_empty() {
                // 按 (offset_to 升序, offset_from 降序) 选取最大不重叠原子子词骨架槽位，
                // 让 Jieba Search 模式额外产出的外包复合词（如 "北京"+"大学" 后的 "北京大学"，
                // 或 "技术"+"术学"+"学校" 后的 "技术学校"）锚定在对应起始子词槽位并设置跨度，
                // 不额外推高 run 末尾的下一个 self.position，确保跨边界短语如 `"大学 api"` 位置差严格为 1。
                let mut intervals: Vec<(usize, usize)> =
                    raw_tokens.iter().map(|&(from, to, _)| (from, to)).collect();
                intervals.sort_unstable_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)));
                let mut slots: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
                for (from, to) in intervals {
                    if slots.last().is_none_or(|&(_, last_to)| from >= last_to) {
                        slots.push((from, to));
                    }
                }

                for (from, to, text) in raw_tokens {
                    let start_slot = slots
                        .partition_point(|&(_, s_to)| s_to <= from)
                        .min(slots.len() - 1);
                    let end_slot = slots
                        .partition_point(|&(s_from, _)| s_from < to)
                        .saturating_sub(1)
                        .max(start_slot);
                    self.cjk_queue.push_back(Token {
                        offset_from: run_start + from,
                        offset_to: run_start + to,
                        position: self.position + start_slot,
                        text,
                        position_length: end_slot - start_slot + 1,
                    });
                }
                self.position += slots.len();
            }
        } else {
            self.non_cjk_range = Some((run_start, run_end));
        }
        true
    }
}

impl TokenStream for MixedTokenStream<'_> {
    fn advance(&mut self) -> bool {
        if let Some(folded) = self.pending_folded.take() {
            self.token.text = folded;
            return true;
        }
        loop {
            if let Some(tok) = self.cjk_queue.pop_front() {
                self.token = tok;
                return true;
            }
            if self.next_non_cjk_token() {
                return true;
            }
            if !self.load_next_run() {
                return false;
            }
        }
    }

    fn token(&self) -> &Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}

/// 把整段分词结果先算成一个拥有所有权的 `Vec<Token>`，再按下标顺序吐出来
/// （仅用于短文件名拼音前缀 `NameAutocompletePrefixTokenizer`）。
pub(crate) struct VecTokenStream {
    tokens: Vec<Token>,
    index: usize,
}

/// CJK 输入即搜专用分词器：每个 CJK 字符成为一个带原文位置的 token，非 CJK
/// 字符不产 token 但仍占位置，因此 `北-A-极` 不会被误认成连续的 `北极`。
#[derive(Clone, Default)]
pub(crate) struct CjkCharTokenizer;

impl Tokenizer for CjkCharTokenizer {
    type TokenStream<'a> = CjkCharTokenStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> CjkCharTokenStream<'a> {
        CjkCharTokenStream {
            chars: text.char_indices().enumerate(),
            token: Token::default(),
        }
    }
}

/// 惰性 CJK 逐字分词流：原地复用单个 `Token`，零 `Vec` 堆分配。
pub(crate) struct CjkCharTokenStream<'a> {
    chars: std::iter::Enumerate<std::str::CharIndices<'a>>,
    token: Token,
}

impl TokenStream for CjkCharTokenStream<'_> {
    fn advance(&mut self) -> bool {
        for (position, (offset_from, ch)) in self.chars.by_ref() {
            if !is_cjk(ch) {
                continue;
            }
            self.token.offset_from = offset_from;
            self.token.offset_to = offset_from + ch.len_utf8();
            self.token.position = position;
            self.token.position_length = 1;
            self.token.text.clear();
            self.token.text.push(ch);
            return true;
        }
        false
    }

    fn token(&self) -> &Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}

/// autocomplete 的非 CJK edge-ngram 分词器。每个连续字母数字词在同一 position
/// 发出从 1 到 64 字符的前缀，等价于成熟搜索引擎的索引期 edge-ngram；CJK 由上面
/// 的逐字位置字段单独负责。带变音符号的词先发原写法的前缀，再补发归一写法中不同的前缀。
#[derive(Clone, Default)]
pub(crate) struct AutocompletePrefixTokenizer;

impl AutocompletePrefixTokenizer {
    fn collect_non_cjk_prefixes(text: &str, tokens: &mut Vec<Token>) -> usize {
        let mut tokenizer = AutocompletePrefixTokenizer;
        let mut stream = tokenizer.token_stream(text);
        let mut next_pos = 0usize;
        while stream.advance() {
            let tok = stream.token();
            next_pos = tok.position + 1;
            tokens.push(tok.clone());
        }
        next_pos
    }
}

/// 惰性非 CJK 前缀分词流：流式逐词、逐字符原地累加前缀到单个复用 `Token` 中，
/// 将 20 MB 日志/CSV/HTML 的 `Vec<Token>` 内存峰值（1–2+ GiB）压降至 O(1)。
pub(crate) struct AutocompletePrefixTokenStream<'a> {
    text: &'a str,
    scan_offset: usize,
    word_start: usize,
    word_end: usize,
    word_rel_byte: usize,
    word_char_idx: usize,
    next_pos: usize,
    in_word: bool,
    /// 正在发出当前词的归一写法（第二遍）。
    folding: bool,
    /// 当前词的原写法，第二遍据此跳过已经发过的前缀。
    original: String,
    /// 当前原文字形转换后尚未发出的字符（`œ → oe` 要先后发出 `o`、`oe` 两级前缀）。
    unit: String,
    unit_pos: usize,
    token: Token,
}

impl<'a> AutocompletePrefixTokenStream<'a> {
    fn find_next_word(&mut self) -> bool {
        if self.scan_offset >= self.text.len() {
            return false;
        }
        let slice = &self.text[self.scan_offset..];
        let mut start_rel: Option<usize> = None;
        for (rel, ch) in slice.char_indices() {
            if is_word_char(ch) && !is_cjk(ch) {
                start_rel.get_or_insert(rel);
            } else if start_rel.is_some() && is_combining_accent(ch) {
                // NFD 变音符号属于当前词。
            } else if let Some(s) = start_rel.take() {
                self.enter_word(self.scan_offset + s, self.scan_offset + rel);
                return true;
            }
        }
        if let Some(s) = start_rel {
            self.enter_word(self.scan_offset + s, self.text.len());
            return true;
        }
        self.scan_offset = self.text.len();
        false
    }

    fn enter_word(&mut self, start: usize, end: usize) {
        self.word_start = start;
        self.word_end = end;
        self.scan_offset = end;
        self.token.offset_from = start;
        self.token.position = self.next_pos;
        self.token.position_length = 1;
        self.next_pos += 1;
        self.folding = false;
        self.restart_word();
    }

    fn restart_word(&mut self) {
        self.in_word = true;
        self.word_rel_byte = 0;
        self.word_char_idx = 0;
        self.unit.clear();
        self.unit_pos = 0;
        self.token.offset_to = self.word_start;
        self.token.text.clear();
    }

    /// 原写法发完后，非 ASCII 词再走一遍归一写法。
    fn finish_pass(&mut self) {
        self.in_word = false;
        if !self.folding && !self.text[self.word_start..self.word_end].is_ascii() {
            self.folding = true;
            self.original.clone_from(&self.token.text);
            self.restart_word();
        }
    }
}

impl TokenStream for AutocompletePrefixTokenStream<'_> {
    fn advance(&mut self) -> bool {
        loop {
            if !self.in_word && !self.find_next_word() {
                return false;
            }
            if self.word_char_idx >= AUTOCOMPLETE_MAX_PREFIX_CHARS {
                self.finish_pass();
                continue;
            }
            if let Some(ch) = self.unit[self.unit_pos..].chars().next() {
                self.unit_pos += ch.len_utf8();
                self.word_char_idx += 1;
                self.token.text.push(ch);
                if self.folding && self.original.starts_with(&self.token.text) {
                    continue;
                }
                return true;
            }
            let pos = self.word_start + self.word_rel_byte;
            let rest = &self.text[pos..self.word_end];
            if rest.is_empty() {
                self.finish_pass();
                continue;
            }
            // 基字与紧随其后的 NFD 变音符号作为一个字形转换，offset 覆盖完整字形。
            let cluster = &rest[..cluster_len(rest)];
            self.word_rel_byte += cluster.len();
            self.token.offset_to = self.word_start + self.word_rel_byte;
            self.unit.clear();
            self.unit_pos = 0;
            if self.folding {
                push_folded(cluster, &mut self.unit);
            } else {
                push_lowercase(cluster, &mut self.unit);
            }
        }
    }

    fn token(&self) -> &Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}

impl Tokenizer for AutocompletePrefixTokenizer {
    type TokenStream<'a> = AutocompletePrefixTokenStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> AutocompletePrefixTokenStream<'a> {
        AutocompletePrefixTokenStream {
            text,
            scan_offset: 0,
            word_start: 0,
            word_end: 0,
            word_rel_byte: 0,
            word_char_idx: 0,
            next_pos: 0,
            in_word: false,
            folding: false,
            original: String::new(),
            unit: String::new(),
            unit_pos: 0,
            token: Token::default(),
        }
    }
}

/// 文件名专用的输入即搜前缀分词器：发出与 [`AutocompletePrefixTokenizer`] 完全一致的
/// 非 CJK 字母数字前缀，并追加汉字串的全拼前缀与首字母缩写前缀（见 `crate::pinyin`）。
///
/// 仅绑定在 `name_prefixes` 字段上；`content_prefixes` 保持 `AutocompletePrefixTokenizer`，
/// 不产生任何正文拼音索引体积开销。
#[derive(Clone, Default)]
pub(crate) struct NameAutocompletePrefixTokenizer;

impl Tokenizer for NameAutocompletePrefixTokenizer {
    type TokenStream<'a> = VecTokenStream;

    fn token_stream(&mut self, text: &str) -> VecTokenStream {
        let mut tokens = Vec::new();
        let mut position = AutocompletePrefixTokenizer::collect_non_cjk_prefixes(text, &mut tokens);
        let mut seen: HashSet<String> = tokens.iter().map(|tok| tok.text.clone()).collect();

        for py in crate::pinyin::filename_pinyin_tokens(text) {
            if seen.insert(py.text.clone()) {
                tokens.push(Token {
                    offset_from: py.offset_from,
                    offset_to: py.offset_to,
                    position,
                    text: py.text,
                    position_length: 1,
                });
                position += 1;
            }
        }

        VecTokenStream { tokens, index: 0 }
    }
}

impl TokenStream for VecTokenStream {
    fn advance(&mut self) -> bool {
        if self.index < self.tokens.len() {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn token(&self) -> &Token {
        &self.tokens[self.index - 1]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.index - 1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把分词结果收成 Vec 方便断言。
    fn collect(text: &str) -> Vec<Token> {
        let mut tokenizer = MixedTokenizer::for_indexing();
        let mut stream = tokenizer.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            out.push(stream.token().clone());
        }
        out
    }

    #[test]
    fn no_cjk_character_before_the_shortcut() {
        for ch in '\0'..FIRST_CJK {
            assert!(
                !matches!(
                    ch.script(),
                    Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul
                ),
                "{ch:?}"
            );
        }
        assert!(is_cjk(FIRST_CJK));
    }

    #[test]
    fn cjk_then_latin_offsets_are_byte_based_not_char_based() {
        // "报告" 两个汉字在 UTF-8 里各占 3 字节，后面的拉丁段基址必须落在
        // 字节 6 之后，而不是字符数 2 之后——这是最容易把字节/字符搞混的地方。
        let text = "报告api";
        let tokens = collect(text);

        // 非汉字段 "api" 的 offset 必须能切回原串的那三个字节。
        let api = tokens
            .iter()
            .find(|t| t.text == "api")
            .expect("应该切出 api");
        assert_eq!(
            api.offset_from,
            "报告".len(),
            "拉丁段基址应在汉字段字节数之后"
        );
        assert_eq!(api.offset_to, text.len());
        assert_eq!(&text[api.offset_from..api.offset_to], "api");

        // position 是顺序递增的，不是 jieba 的段内字符偏移。
        for (i, t) in tokens.iter().enumerate() {
            assert_eq!(t.position, i, "position 应顺序递增: {tokens:?}");
            assert_eq!(t.position_length, 1);
        }
    }

    #[test]
    fn hyphenated_string_splits_into_subwords_with_exact_offsets() {
        let text = "glimmerfrost-9931-unique-marker";
        let tokens = collect(text);
        let texts: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["glimmerfrost", "9931", "unique", "marker"]);

        // 每个子词的 offset 都要能精确切回原串对应的子串。
        for t in &tokens {
            assert_eq!(&text[t.offset_from..t.offset_to], t.text);
        }
    }

    #[test]
    fn dotted_version_and_case_folding() {
        assert_eq!(
            collect("v1.2.3")
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>(),
            vec!["v1", "2", "3"]
        );
        assert_eq!(
            collect("GPT-4")
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>(),
            vec!["gpt", "4"]
        );
    }

    #[test]
    fn empty_input_produces_no_tokens() {
        assert!(collect("").is_empty());
    }

    #[test]
    fn punctuation_and_whitespace_only_produce_no_tokens() {
        assert!(collect("   \t\r\n").is_empty());
        assert!(collect(" !@#$%^&*()_+-=[]{};:'\",.<>/?\\|`~ ").is_empty());
    }

    #[test]
    fn cjk_punctuation_only_produces_no_tokens() {
        // 全角/CJK 标点不算汉字（不进 jieba），也不是字母数字（非汉字段不产 token）。
        assert!(collect("，。！？；：、（）《》「」【】").is_empty());
    }

    #[test]
    fn pure_digits_form_a_single_token() {
        let tokens = collect("1234567890");
        let texts: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["1234567890"]);
        assert_eq!(tokens[0].offset_from, 0);
        assert_eq!(tokens[0].offset_to, "1234567890".len());
    }

    #[test]
    fn cjk_char_tokenizer_emits_stable_character_positions() {
        let text = "North北极-星2026";
        let mut tokenizer = CjkCharTokenizer;
        let mut stream = tokenizer.token_stream(text);
        let mut tokens = Vec::new();
        while stream.advance() {
            tokens.push(stream.token().clone());
        }
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>(),
            vec!["北", "极", "星"]
        );
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.position)
                .collect::<Vec<_>>(),
            vec![5, 6, 8],
            "非 CJK 字符必须留下位置间隔，不能把不连续文本拼成假短语"
        );
        for token in &tokens {
            assert_eq!(&text[token.offset_from..token.offset_to], token.text);
        }
    }

    #[test]
    fn cjk_detection_uses_unicode_scripts_instead_of_partial_ranges() {
        assert!(is_cjk('北'));
        assert!(is_cjk('𠀀'), "CJK 扩展 B 也属于 Han script");
        assert!(is_cjk('あ'));
        assert!(is_cjk('한'));
        assert!(!is_cjk('A'));
        assert!(!is_cjk('。'));
    }

    #[test]
    fn accents_fold_with_exact_original_offsets() {
        let text = "L'Été re\u{301}sume\u{301} cœur";
        let mut tokenizer = MixedTokenizer::for_indexing();
        let mut stream = tokenizer.token_stream(text);
        let mut tokens = Vec::new();
        while stream.advance() {
            let t = stream.token();
            tokens.push((t.text.clone(), &text[t.offset_from..t.offset_to]));
        }
        assert_eq!(
            tokens,
            vec![
                ("l".to_string(), "L"),
                ("été".to_string(), "Été"),
                ("ete".to_string(), "Été"),
                ("résumé".to_string(), "re\u{301}sume\u{301}"),
                ("resume".to_string(), "re\u{301}sume\u{301}"),
                ("cœur".to_string(), "cœur"),
                ("coeur".to_string(), "cœur"),
            ]
        );
    }

    #[test]
    fn both_spellings_share_a_position_and_queries_get_one_token() {
        let collect = |mut tokenizer: MixedTokenizer| {
            let mut stream = tokenizer.token_stream("un été 财务 API");
            let mut out = Vec::new();
            while stream.advance() {
                out.push((stream.token().position, stream.token().text.clone()));
            }
            out
        };
        let token = |pos: usize, text: &str| (pos, text.to_string());
        assert_eq!(
            collect(MixedTokenizer::for_indexing()),
            [
                token(0, "un"),
                token(1, "été"),
                token(1, "ete"),
                token(2, "财务"),
                token(3, "api"),
            ]
        );
        assert_eq!(
            collect(MixedTokenizer::for_queries()),
            [
                token(0, "un"),
                token(1, "été"),
                token(2, "财务"),
                token(3, "api"),
            ]
        );
    }

    #[test]
    fn autocomplete_prefixes_are_monotonic_across_accents_and_ligatures() {
        let text = "cœ e\u{301}t";
        let mut tokenizer = AutocompletePrefixTokenizer;
        let mut stream = tokenizer.token_stream(text);
        let mut tokens = Vec::new();
        while stream.advance() {
            let t = stream.token();
            tokens.push((t.text.clone(), &text[t.offset_from..t.offset_to]));
        }
        assert_eq!(
            tokens,
            vec![
                ("c".to_string(), "c"),
                ("cœ".to_string(), "cœ"),
                ("co".to_string(), "cœ"),
                ("coe".to_string(), "cœ"),
                ("é".to_string(), "e\u{301}"),
                ("ét".to_string(), "e\u{301}t"),
                ("e".to_string(), "e\u{301}"),
                ("et".to_string(), "e\u{301}t"),
            ]
        );
    }

    #[test]
    fn autocomplete_prefix_tokenizer_ignores_cjk_and_normalizes_words() {
        let mut tokenizer = AutocompletePrefixTokenizer;
        let mut stream = tokenizer.token_stream("北极 NorthStar-2026 搜索");
        let mut tokens = Vec::new();
        while stream.advance() {
            tokens.push(stream.token().clone());
        }
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>(),
            vec![
                "n",
                "no",
                "nor",
                "nort",
                "north",
                "norths",
                "northst",
                "northsta",
                "northstar",
                "2",
                "20",
                "202",
                "2026"
            ]
        );
        assert!(tokens[..9].iter().all(|token| token.position == 0));
        assert!(tokens[9..].iter().all(|token| token.position == 1));
    }

    #[test]
    fn name_autocomplete_prefix_tokenizer_combines_ascii_and_deduped_pinyin() {
        let mut tokenizer = NameAutocompletePrefixTokenizer;
        let mut stream = tokenizer.token_stream("2026财务报销规范_终版.docx");
        let mut texts = Vec::new();
        while stream.advance() {
            texts.push(stream.token().text.clone());
        }
        let unique: HashSet<&str> = texts.iter().map(String::as_str).collect();
        assert_eq!(
            texts.len(),
            unique.len(),
            "文件名索引前缀词项不应包含重复项"
        );
        for expected in [
            "2", "20", "202", "2026", "d", "do", "doc", "docx", "cwbxgf", "bxgf", "baoxiao",
            "guifan", "zb",
        ] {
            assert!(
                unique.contains(expected),
                "文件名分词结果缺少 {expected:?}: {texts:?}"
            );
        }
    }

    #[test]
    fn very_long_single_line_does_not_panic_and_tokenizes_each_run() {
        let unit = "alpha-99 ";
        let reps = 20_000;
        let text = unit.repeat(reps);
        let tokens = collect(&text);
        // 每个重复单元产出两个 token：字母段 alpha 和数字段 99。
        assert_eq!(tokens.len(), reps * 2);
        assert_eq!(tokens.first().unwrap().text, "alpha");
        assert_eq!(tokens.last().unwrap().text, "99");
        // position 仍是全程顺序递增的。
        for (i, t) in tokens.iter().enumerate() {
            assert_eq!(t.position, i);
        }
    }

    #[test]
    fn streaming_tokenizers_process_megabyte_text_accurately() {
        let unit = "2026-12-24 request_id=abcdef0123456789 中文日志条目 ";
        let reps = 40_000;
        let text = unit.repeat(reps);
        assert!(text.len() > 2 * 1024 * 1024);

        let mut auto = AutocompletePrefixTokenizer;
        let mut auto_stream = auto.token_stream(&text);
        let mut auto_count = 0usize;
        let mut last_auto_pos = 0usize;
        while auto_stream.advance() {
            let tok = auto_stream.token();
            assert!(
                !tok.text.is_empty() && tok.text.chars().count() <= AUTOCOMPLETE_MAX_PREFIX_CHARS
            );
            last_auto_pos = tok.position;
            auto_count += 1;
        }
        // Each unit has "2026"(4) + "12"(2) + "24"(2) + "request"(7) + "id"(2) + "abcdef0123456789"(16) = 33 prefixes
        assert_eq!(auto_count, reps * 33);
        assert_eq!(last_auto_pos, reps * 6 - 1);

        let mut cjk = CjkCharTokenizer;
        let mut cjk_stream = cjk.token_stream(&text);
        let mut cjk_count = 0usize;
        while cjk_stream.advance() {
            cjk_count += 1;
        }
        // "中文日志条目" = 6 CJK chars per unit
        assert_eq!(cjk_count, reps * 6);

        let mut mixed = MixedTokenizer::for_indexing();
        let mut mixed_stream = mixed.token_stream(&text);
        let mut mixed_count = 0usize;
        while mixed_stream.advance() {
            let tok = mixed_stream.token();
            assert!(tok.offset_from < tok.offset_to && tok.offset_to <= text.len());
            mixed_count += 1;
        }
        assert!(mixed_count > reps * 6);
    }

    #[test]
    fn jieba_compound_tokens_form_position_lattice_preserving_suffix_adjacency() {
        for (sample, prefix_word, suffix_word, compound_word, trailing) in [
            ("北京大学 api", "北京", "大学", "北京大学", "api"),
            ("技术学校 report", "技术", "学校", "技术学校", "report"),
        ] {
            let tokens = collect(sample);
            let p_tok = tokens.iter().find(|t| t.text == prefix_word).unwrap();
            let s_tok = tokens.iter().find(|t| t.text == suffix_word).unwrap();
            let c_tok = tokens.iter().find(|t| t.text == compound_word).unwrap();
            let t_tok = tokens.iter().find(|t| t.text == trailing).unwrap();

            assert_eq!(p_tok.position, 0, "{sample}: 前缀子词应在位置 0");
            assert_eq!(s_tok.position, 1, "{sample}: 后缀子词应在位置 1");
            assert_eq!(
                c_tok.position, 0,
                "{sample}: 外包复合词应锚定在起始位置 0: {tokens:?}"
            );
            assert_eq!(
                c_tok.position_length, 2,
                "{sample}: 外包复合词跨度应为 2: {tokens:?}"
            );
            assert_eq!(
                t_tok.position,
                s_tok.position + 1,
                "{sample}: 后随拉丁词与后缀子词位置差必须严格为 1: {tokens:?}"
            );
        }
    }

    #[test]
    fn kana_and_hangul_split_per_character_and_separate_from_adjacent_latin() {
        let jp = collect("v2テストapi");
        let jp_texts: Vec<&str> = jp.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(jp_texts, vec!["v2", "テ", "ス", "ト", "api"]);
        for (idx, tok) in jp.iter().enumerate() {
            assert_eq!(tok.position, idx);
            assert_eq!(&"v2テストapi"[tok.offset_from..tok.offset_to], tok.text);
        }

        let kr = collect("한국어api");
        let kr_texts: Vec<&str> = kr.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(kr_texts, vec!["한", "국", "어", "api"]);
        for (idx, tok) in kr.iter().enumerate() {
            assert_eq!(tok.position, idx);
        }
    }
}
