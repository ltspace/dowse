//! 只读搜索入口。[`Searcher::open`] 打开一个索引的只读句柄，
//! [`Searcher::search`]/[`Searcher::search_filtered`]/[`Searcher::search_advanced`]
//! 执行查询并返回 [`SearchHit`]（含 BM25 分数、命中片段、高亮区间），
//! [`SortMode`] 控制按相关性还是按 mtime/size 排序。也提供按路径取更大窗口
//! 预览内容（[`PreviewHit`]）、多处命中跳转预览窗口（[`PreviewDetail`]/[`PreviewWindow`]）
//! 和分块读取已索引正文（[`IndexedContentChunk`]）的能力。

use std::collections::{HashSet, VecDeque};
use std::ops::{Bound, Range};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{
    AllQuery, BooleanQuery, BoostQuery, Occur, PhraseQuery, Query, QueryParser, RangeQuery,
    RegexQuery, TermQuery,
};
use tantivy::schema::{Field, IndexRecordOption, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::tokenizer::{TokenStream, Tokenizer};
use tantivy::{DocAddress, Index, IndexReader, Order, TantivyDocument, Term};

use crate::fold::{
    cluster_len, fold_cluster, fold_for_search, is_combining_accent, is_word_char,
    letters_folding_to, push_lowercase,
};
use crate::query::{self, Cmp};
use crate::{Fields, build_schema, register_tokenizers};

/// 输入即搜的普通查询只接受不会触发 tantivy 查询语法的字符。引号、字段冒号、
/// 通配符等一律留给 QueryParser，避免为了前缀体验破坏既有高级语法。
#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeaheadPart {
    Cjk(Vec<String>),
    Word(String),
}

/// 把“普通输入”编译成确定性的 autocomplete 片段，不调用 jieba。CJK 连续段按字
/// 组成短语，其他字母数字连续段组成词；空白、点、横线和下划线只是分隔符。
/// 这份结构只定义召回集合，jieba 稍后只能作为 Should 加分，不能新增命中。
fn plain_typeahead_parts(query: &str) -> Option<Vec<TypeaheadPart>> {
    if query.trim().is_empty()
        || !query.chars().all(|ch| {
            ch.is_alphanumeric()
                || is_combining_accent(ch)
                || ch.is_whitespace()
                || matches!(ch, '-' | '_' | '.')
        })
    {
        return None;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Cjk,
        Word,
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut kind: Option<Kind> = None;
    let flush = |parts: &mut Vec<TypeaheadPart>, current: &mut String, kind: &mut Option<Kind>| {
        if current.is_empty() {
            *kind = None;
            return;
        }
        let value = std::mem::take(current);
        match kind.take() {
            Some(Kind::Cjk) => parts.push(TypeaheadPart::Cjk(
                value.chars().map(String::from).collect(),
            )),
            Some(Kind::Word) => parts.push(TypeaheadPart::Word(lowercase(&value))),
            None => {}
        }
    };

    for ch in query.trim().chars() {
        let next = if crate::tokenizer::is_cjk(ch) {
            Some(Kind::Cjk)
        } else if is_word_char(ch) || (kind == Some(Kind::Word) && is_combining_accent(ch)) {
            Some(Kind::Word)
        } else {
            None
        };
        if next != kind {
            flush(&mut parts, &mut current, &mut kind);
        }
        if let Some(next) = next {
            kind = Some(next);
            current.push(ch);
        }
    }
    flush(&mut parts, &mut current, &mut kind);
    (!parts.is_empty()).then_some(parts)
}

fn typeahead_prefix_token(query: &str) -> Option<String> {
    let normalized = query::normalize_tag_separators(query);
    if normalized.chars().last().is_some_and(char::is_whitespace) {
        return None;
    }
    match plain_typeahead_parts(&normalized)?.pop()? {
        TypeaheadPart::Cjk(chars) => Some(chars.concat()),
        // 只用于定位高亮，按归一写法比较。
        TypeaheadPart::Word(word) => Some(fold_for_search(&word)),
    }
}

/// 小写但保留变音符号，与索引里的原写法一致。
fn lowercase(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_lowercase(text, &mut out);
    out
}

/// 分别用原写法和归一写法构造查询，命中任一即可；没有变音符号时只构造一个。
///
/// 旧索引只有原写法，新索引两种都有。两种都命中的文档得分更高，所以查 `schön` 时
/// `schön` 排在 `schon` 前面。
fn any_spelling(
    text: &str,
    mut build: impl FnMut(&str) -> Result<Box<dyn Query>>,
) -> Result<Box<dyn Query>> {
    let folded = fold_for_search(text);
    let original = build(text)?;
    if folded == lowercase(text) {
        return Ok(original);
    }
    Ok(either(original, build(&folded)?))
}

/// 同 [`any_spelling`]，用于一组带位置的词：整组用原写法，或整组用归一写法。
fn any_phrase_spelling(
    tokens: &[(usize, String)],
    build: impl Fn(&[(usize, String)]) -> Box<dyn Query>,
) -> Box<dyn Query> {
    let folded: Vec<(usize, String)> = tokens
        .iter()
        .map(|(pos, text)| (*pos, fold_for_search(text)))
        .collect();
    if folded == tokens {
        return build(tokens);
    }
    either(build(tokens), build(&folded))
}

fn either(a: Box<dyn Query>, b: Box<dyn Query>) -> Box<dyn Query> {
    Box::new(BooleanQuery::new(vec![
        (Occur::Should, a),
        (Occur::Should, b),
    ]))
}

fn phrase_query(field: Field, tokens: &[(usize, String)]) -> Box<dyn Query> {
    Box::new(PhraseQuery::new_with_offset(
        tokens
            .iter()
            .map(|(pos, text)| (*pos, Term::from_field_text(field, text)))
            .collect(),
    ))
}

/// 查询串的分词结果：每个词一个 token，保留变音符号。
fn query_tokens(text: &str) -> Vec<(usize, String)> {
    let mut tokenizer = crate::tokenizer::MixedTokenizer::for_queries();
    let mut stream = tokenizer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        let tok = stream.token();
        out.push((tok.position, tok.text.clone()));
    }
    out
}

fn term_query(field: Field, text: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(
        Term::from_field_text(field, text),
        IndexRecordOption::WithFreqs,
    ))
}

fn cjk_phrase_query(field: Field, chars: &[String]) -> Box<dyn Query> {
    let terms: Vec<Term> = chars
        .iter()
        .map(|ch| Term::from_field_text(field, ch))
        .collect();
    if terms.len() == 1 {
        term_query(field, &chars[0])
    } else {
        Box::new(PhraseQuery::new(terms))
    }
}

/// 将 Tantivy QueryParser 无法解析的代码符号/特殊标点查询串清洗为安全的字面词序列
/// （全部小写，以避开 Tantivy 大写保留字 `AND`/`OR`/`NOT`/`IN`/`TO`）。
fn sanitize_literal_query(raw: &str) -> String {
    let mut buf = String::with_capacity(raw.len());
    for ch in lowercase(raw).chars() {
        if ch.is_alphanumeric() || is_combining_accent(ch) || crate::tokenizer::is_cjk(ch) {
            buf.push(ch);
        } else {
            buf.push(' ');
        }
    }
    buf.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_exact_regex_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '|'
                | '['
                | ']'
                | '{'
                | '}'
                | '^'
                | '$'
                | '#'
                | '&'
                | '-'
                | '~'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn word_prefix_on_raw_field(word_field: Field, text: &str) -> Result<Box<dyn Query>> {
    Ok(Box::new(RegexQuery::from_pattern(
        &format!("{}.*", escape_exact_regex_literal(text)),
        word_field,
    )?))
}

/// 常见前缀直接查索引期 edge-ngram 的精确 term；超过索引上限的极端长词改走
/// Tantivy 的正则自动机。后者没有“最多展开 N 个词项”的截断，因此仍保持集合单调。
fn word_prefix_query(prefix_field: Field, word_field: Field, text: &str) -> Result<Box<dyn Query>> {
    if text.chars().count() <= crate::tokenizer::AUTOCOMPLETE_MAX_PREFIX_CHARS {
        return Ok(term_query(prefix_field, text));
    }
    word_prefix_on_raw_field(word_field, text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FreeformAtom {
    Ext(String),
    QuotedPhrase(String),
    Part(TypeaheadPart),
}

fn extract_parts_from_unquoted(raw: &str) -> Vec<TypeaheadPart> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Cjk,
        Word,
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut kind: Option<Kind> = None;
    let flush = |parts: &mut Vec<TypeaheadPart>, current: &mut String, kind: &mut Option<Kind>| {
        if current.is_empty() {
            *kind = None;
            return;
        }
        let value = std::mem::take(current);
        match kind.take() {
            Some(Kind::Cjk) => parts.push(TypeaheadPart::Cjk(
                value.chars().map(String::from).collect(),
            )),
            Some(Kind::Word) => parts.push(TypeaheadPart::Word(lowercase(&value))),
            None => {}
        }
    };

    for ch in raw.chars() {
        let next = if crate::tokenizer::is_cjk(ch) {
            Some(Kind::Cjk)
        } else if is_word_char(ch) || (kind == Some(Kind::Word) && is_combining_accent(ch)) {
            Some(Kind::Word)
        } else {
            None
        };
        if next != kind {
            flush(&mut parts, &mut current, &mut kind);
        }
        if let Some(next) = next {
            kind = Some(next);
            current.push(ch);
        }
    }
    flush(&mut parts, &mut current, &mut kind);
    parts
}

/// 将一段自由查询文本拆解为统一的召回原子序列（内联 `ext:<val>`、配对双引号短语 `"..."`、
/// CJK 逐字短语与字母数字词项）：
/// - 未闭合孤立引号（如 `r.GET("/health"`）按普通标点分隔，不吞并后续词也不触发语法错；
/// - `ext:MD` / `ext:.rs` 自动小写去点归一；`ext:` 后跟空格（如 `pub ext: String`）还原为字面词 `"ext"`；
/// - Tantivy 内部未公开字段名（`kind:`、`name:`、`content_chars:` 等）、指数符 `^`（`2^10`、`HEAD^2`）、
///   孤立星号（`* * *`）、CLI 双连字符（`--goto`）、负数（`-1`）与 SQL `NOT NULL` 全部安全归入字面词召回，
///   消除带操作符或标点时的召回断崖与无报错语法劫持。
fn parse_freeform_atoms(raw: &str) -> Vec<FreeformAtom> {
    let mut atoms = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;

    let push_unquoted_token = |piece: &str, out: &mut Vec<FreeformAtom>| {
        let trimmed = piece
            .trim_matches(|c: char| matches!(c, '(' | ')'))
            .trim_start_matches('+');
        if trimmed.is_empty() {
            return;
        }
        if let Some((field, rest)) = trimmed.split_once(':')
            && field.eq_ignore_ascii_case("ext")
        {
            if rest.is_empty() {
                out.push(FreeformAtom::Part(TypeaheadPart::Word("ext".to_string())));
                return;
            }
            let clean = rest
                .trim_matches('"')
                .trim()
                .trim_start_matches('.')
                .to_ascii_lowercase();
            if !clean.is_empty()
                && clean
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                out.push(FreeformAtom::Ext(clean));
                return;
            }
        }
        for part in extract_parts_from_unquoted(trimmed) {
            out.push(FreeformAtom::Part(part));
        }
    };

    while i < bytes.len() {
        while i < bytes.len() {
            let ch = raw[i..].chars().next().unwrap();
            if ch.is_whitespace() || matches!(ch, ',' | '，') {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        if i >= bytes.len() {
            break;
        }

        if bytes[i] == b'"' {
            if let Some(rel_close) = raw[i + 1..].find('"') {
                let inner = &raw[i + 1..i + 1 + rel_close];
                atoms.push(FreeformAtom::QuotedPhrase(inner.to_string()));
                i = i + 1 + rel_close + 1;
                continue;
            }
            // 未闭合的孤立双引号：按普通标点跳过。
            i += 1;
            continue;
        }

        let start = i;
        while i < bytes.len() {
            let ch = raw[i..].chars().next().unwrap();
            if ch.is_whitespace() || matches!(ch, ',' | '，') {
                break;
            }
            if ch == '"' {
                // 若是 `ext:"MD"` 这种字段紧贴配对引号的写法，把整段吃进同一个 token；
                // 否则若后续存在闭合引号则在引号前切开。
                let prefix = &raw[start..i];
                if prefix.eq_ignore_ascii_case("ext:")
                    && let Some(rel_close) = raw[i + 1..].find('"')
                {
                    i = i + 1 + rel_close + 1;
                    break;
                }
                if raw[i + 1..].contains('"') {
                    break;
                }
            }
            i += ch.len_utf8();
        }
        push_unquoted_token(&raw[start..i], &mut atoms);
    }

    atoms
}

fn is_non_public_schema_field(field: &str) -> bool {
    matches!(
        field.to_ascii_lowercase().as_str(),
        "path"
            | "name"
            | "content"
            | "mtime"
            | "size"
            | "kind"
            | "path_text"
            | "name_chars"
            | "content_chars"
            | "name_prefixes"
            | "content_prefixes"
    )
}

/// 在把自由文本喂给 Tantivy `QueryParser` 前做安全清洗：
/// - 归一化内联 `ext:MD` / `ext:.rs` 为小写无点，将带空格的 `ext: String` 剥去冒号；
/// - 屏蔽 Tantivy Schema 内部字段前缀（如 `kind: Deployment`、`name: anygate`、`content_chars: x`）；
/// - 剥离引号外的指数符 `^`（`2^10`、`HEAD^2`）与孤立星号（`* * *`），并消除 `--flag`、`-1`、`NOT NULL` 误反选。
fn preprocess_for_query_parser(raw: &str) -> String {
    // 若双引号未成对闭合（如 `r.GET("/health"`），将所有双引号视为空格，避免语法报错。
    let quote_count = raw.bytes().filter(|&b| b == b'"').count();
    let balanced_quotes = quote_count % 2 == 0;

    let mut stage1 = String::with_capacity(raw.len() + 8);
    let mut in_quote = false;
    let mut prev_ch: Option<char> = None;
    for ch in raw.chars() {
        if ch == '"' {
            if balanced_quotes {
                in_quote = !in_quote;
                stage1.push('"');
                prev_ch = Some('"');
            } else {
                stage1.push(' ');
                prev_ch = Some(' ');
            }
            continue;
        }
        if !in_quote {
            if ch == '^' {
                stage1.push(' ');
                prev_ch = Some(' ');
                continue;
            }
            if ch == '*' {
                let attached = prev_ch.is_some_and(|p| {
                    p.is_alphanumeric()
                        || is_combining_accent(p)
                        || crate::tokenizer::is_cjk(p)
                        || p == '"'
                });
                if !attached {
                    stage1.push(' ');
                    prev_ch = Some(' ');
                    continue;
                }
            }
        }
        stage1.push(ch);
        prev_ch = Some(ch);
    }

    // 第二趟：按顶层空白切分（保留已配对双引号段），改写字段冒号、双连字符、负数与大写保留字。
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    for ch in stage1.chars() {
        if ch == '"' {
            q = !q;
            cur.push(ch);
        } else if ch.is_whitespace() && !q {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        if tok.starts_with('"') && tok.ends_with('"') {
            out.push(tok);
            continue;
        }
        let stripped_lead = if tok.starts_with("--")
            || (tok.starts_with('-')
                && tok
                    .as_bytes()
                    .get(1)
                    .is_some_and(|b| b.is_ascii_digit() || *b == b'.'))
        {
            tok.trim_start_matches('-')
        } else {
            tok.as_str()
        };
        if stripped_lead.is_empty() {
            continue;
        }
        if matches!(stripped_lead, "NOT" | "AND" | "OR" | "IN" | "TO") {
            out.push(stripped_lead.to_ascii_lowercase());
            continue;
        }
        if let Some((field, rest)) = stripped_lead.split_once(':') {
            let f_clean = field.trim_start_matches(['(', '+']);
            if f_clean.eq_ignore_ascii_case("ext") {
                let r_clean = rest
                    .trim_end_matches(')')
                    .trim_matches('"')
                    .trim()
                    .trim_start_matches('.')
                    .to_ascii_lowercase();
                if r_clean.is_empty() {
                    out.push("ext".to_string());
                } else {
                    out.push(format!("ext:{r_clean}"));
                }
                continue;
            }
            if is_non_public_schema_field(f_clean) || !f_clean.is_empty() {
                let replaced = stripped_lead.replace(':', " ");
                for sub in replaced.split_whitespace() {
                    if !sub.is_empty() {
                        out.push(sub.to_string());
                    }
                }
                continue;
            }
        }
        out.push(stripped_lead.to_string());
    }

    out.join(" ")
}

/// 结果排序方式。相关性是默认值——不传排序参数、或者从前端传来的字符串
/// 没解析出已知档位时都落回这里。其余三档对应浮窗"排序器"下拉的三个非默认项，
/// 底层用 tantivy `TopDocs::order_by_fast_field` 系列 API 在 mtime/size 这两个
/// v0.5.0 补了 FAST 属性的字段上排（见 lib.rs 的 build_schema）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMode {
    /// 按 BM25 相关性分数排序（默认）。
    #[default]
    Relevance,
    /// 按修改时间降序：最新的排在前面。
    MtimeDesc,
    /// 按修改时间升序：最旧的排在前面。
    MtimeAsc,
    /// 按文件体积降序：最大的排在前面。
    SizeDesc,
}

impl SortMode {
    /// 从字符串解析——浮窗前端和未来的 CLI 参数都用这个入口。未知值/None
    /// 一律落回相关性排序，不报错：排序档位是体验层面的偏好，不值得因为
    /// 一个拼错的字符串让整次搜索失败。
    ///
    /// # Examples
    ///
    /// ```
    /// use dowse::SortMode;
    ///
    /// assert_eq!(SortMode::parse(Some("mtime_desc")), SortMode::MtimeDesc);
    /// assert_eq!(SortMode::parse(Some("size_desc")), SortMode::SizeDesc);
    /// // 未知字符串和 None 都落回默认的相关性排序。
    /// assert_eq!(SortMode::parse(Some("bogus")), SortMode::Relevance);
    /// assert_eq!(SortMode::parse(None), SortMode::Relevance);
    /// ```
    pub fn parse(name: Option<&str>) -> Self {
        match name {
            Some("mtime_desc") => Self::MtimeDesc,
            Some("mtime_asc") => Self::MtimeAsc,
            Some("size_desc") => Self::SizeDesc,
            _ => Self::Relevance,
        }
    }
}

/// 预览窗口目标字符数：命中词前后共约 1500 字，比搜索结果列表里的摘要长得多。
const PREVIEW_MAX_CHARS: usize = 1500;

/// 多窗口预览单窗目标字符数：保持在 ~1200 字，既能容纳完整代码函数或段落上下文，
/// 又能把长文档中分散的多处命中清晰拆分为可逐个跳转的独立窗口。
const PREVIEW_WINDOW_CHARS: usize = 1200;

/// 多窗口预览中首处命中前保留的前置上下文字符数。
const PREVIEW_WINDOW_LEAD_CHARS: usize = 320;

/// 单个预览窗口的硬性字符上限，防止数 MB 无换行单行 minified 文本连续命中把窗口无界撑大。
const MAX_SINGLE_PREVIEW_WINDOW_CHARS: usize = 2_400;

/// 搜索结果列表里单条摘要的目标字符数（跟 tantivy `SnippetGenerator::set_max_num_chars` 对齐）。
const SNIPPET_MAX_CHARS: usize = 160;

/// 搜索列表单条摘要的硬性字符上限（兼容无空白长行对 `SnippetGenerator` 的穿透）。
const MAX_SNIPPET_HARD_CHARS: usize = 600;

/// 单条查询串允许的最大 UTF-8 字节数，防止超长病态输入重复编译大量正则自动机。
const MAX_QUERY_BYTES: usize = 4_096;

/// 多词查询定位首选锚点时统计多查询词局部共现的字节半径。
const COOCCUR_RADIUS_BYTES: usize = 160;

/// 摘要生成的扫描窗口上限（字节）。
///
/// tantivy `SnippetGenerator` 的 `max_num_chars` 只决定“挑多长的片段来展示”，
/// 不决定“喂给分词器扫描的输入范围”——`search_fragments` 内部会把传入的整段
/// 文本从头到尾分词一遍，不会因为已经凑够展示长度就提前退出。如果直接把
/// 整篇 STORED content（可能几 MB）交给它，扫描耗时会随文档体积线性增长；
/// 短语/多词 AND 查询命中巨型文档时，单条摘要可能要花几百毫秒。更麻烦的是
/// BM25 打分偏爱词频更高的大文档，短语/多词查询恰好更容易把这类大文档挤进
/// Top-10，于是这个开销会稳定复现在整页结果上，不是个例。这里在调用
/// `snippet()`/`snippet_from_doc()` 之前手动把扫描输入截到这个字节数以内，
/// 把“分词扫描量”和“最终展示长度”解耦，从根上避免整篇重新分词。
const SNIPPET_SCAN_MAX_BYTES: usize = 128 * 1024;

/// 一条搜索命中。
///
/// [`Searcher::search`] 及其变体返回一批 `SearchHit`。`score` 只有在结果按相关性
/// 排序（[`SortMode::Relevance`]，也是默认排序）时才有意义——按 mtime/size 排序
/// 时它固定是 0.0，不要拿它做展示或二次排序。
pub struct SearchHit {
    /// 命中文件的绝对路径（Windows 上带 `\\?\` 扩展长度前缀，展示前用
    /// [`crate::display_path`] 剥掉）。
    pub path: String,
    /// BM25 相关性分数。只在 `SortMode::Relevance`（默认排序）下有意义；
    /// 按 mtime/size 排序时这里固定是 0.0，不要拿它做展示或二次排序。
    pub score: f32,
    /// 命中上下文片段，命中词的字节区间在 highlighted 里，渲染交给调用方
    pub snippet: String,
    /// 命中词的字节区间：已按起点排序且互不重叠，可直接顺序渲染。
    pub highlighted: Vec<Range<usize>>,
    /// 文件扩展名（不含点，小写），无扩展名时是空串。给 MCP 等消费方标注文件类型用。
    pub ext: String,
    /// 文本/代码文件的 1-based 首处正文命中行号（仅文件名命中或分页文档时为 `None`）。
    pub first_line: Option<usize>,
    /// 分页文档（如带 `\x0C` 分页符的 PDF）的 1-based 首处正文命中页码。
    pub first_page: Option<usize>,
}

/// 搜索过滤条件组合（正/反扩展名、目录前缀含/排）。
#[derive(Debug, Default, Clone, Copy)]
pub struct SearchFilters<'a> {
    /// 仅保留这些扩展名的文档（不含点、小写）；`None` 表示不限。
    pub ext_group: Option<&'a [&'a str]>,
    /// 排除这些扩展名的文档（不含点、小写）；`None` 表示不排除。
    pub exclude_exts: Option<&'a [&'a str]>,
    /// 仅保留位于该目录前缀（精确目录边界）内部的文档；`None` 表示不限。
    pub path_prefix: Option<&'a str>,
    /// 排除位于这些目录前缀（精确目录边界）内部的文档；`None` 表示不排除。
    pub exclude_paths: Option<&'a [&'a str]>,
}

/// 按路径取的预览内容，字段契约和 SearchHit 的 snippet/highlighted 一致，
/// 只是窗口更大（约 1500 字而不是摘要用的 160 字）。
pub struct PreviewHit {
    /// 命中词周围的预览文本（约 1500 字），命中词区间见 `highlighted`。
    pub snippet: String,
    /// 命中词在 `snippet` 里的字节区间：已按起点排序且互不重叠，可直接顺序渲染。
    pub highlighted: Vec<Range<usize>>,
    /// 原文件体积（字节），来自建索引时存的 size 字段。
    pub size: u64,
    /// 原文件 mtime（毫秒级 Unix 时间戳），来自建索引时存的 mtime 字段。
    pub mtime: i64,
    /// 文件扩展名（不含点，小写），无扩展名时是空串。
    pub ext: String,
}

/// 预览面板里的单个命中上下文窗口（支持同文件内多处命中跳转与行号/页码/字符偏移定位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewWindow {
    /// 当前窗口的文本切片（已剔除 `\x0C` 分页控制符）。
    pub snippet: String,
    /// `snippet` 内命中词的 UTF-8 字节高亮区间（已对齐并去重归一化）。
    pub highlighted: Vec<Range<usize>>,
    /// 当前窗口起点在已索引 `content` 原文中的 0-based Unicode 字符偏移，
    /// 可直接传给 [`Searcher::read_indexed_content_chunk`] 的 `offset_chars` 直达该段上下文。
    pub char_offset: usize,
    /// 文本/代码文件的 1-based 命中起始行号（按原文首个高亮位置前 `\n` 计数）。
    pub line: Option<usize>,
    /// 分页文档（如带 `\x0C` 分页符的 PDF）的 1-based 命中页码。
    pub page: Option<usize>,
}

/// 按路径提取的多窗口预览详情（含同文件内多处命中窗口、全文总命中数、总字符数与文档元数据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDetail {
    /// 按原文顺序排列的不重叠上下文窗口列表（至多 `max_windows` 个）。
    pub windows: Vec<PreviewWindow>,
    /// 全文命中词区间总数（归一化后）；仅文件名匹配或查询词为空时为 `0`。
    pub match_count: usize,
    /// 已索引 `content` 原文的 Unicode 总字符数（与 [`Searcher::read_indexed_content_chunk`] 计数口径一致）。
    pub total_chars: usize,
    /// 原文件体积（字节），来自建索引时存的 `size` 字段。
    pub size: u64,
    /// 原文件 mtime（毫秒级 Unix 时间戳），来自建索引时存的 `mtime` 字段。
    pub mtime: i64,
    /// 文件扩展名（不含点，小写），无扩展名时是空串。
    pub ext: String,
}

/// 按 Unicode 字符分页的一段已索引正文。
///
/// 内容来自 Tantivy 里的只读快照，不会重新打开原文件。这样既保持 MCP 的只读边界，
/// 也保证调用方只能读取已经明确纳入索引的文档。
pub struct IndexedContentChunk {
    /// 本页正文。
    pub content: String,
    /// 本页从全文第几个 Unicode 字符开始。
    pub offset_chars: usize,
    /// 本页实际返回的 Unicode 字符数。
    pub returned_chars: usize,
    /// 下一页起点；没有下一页时为 None。
    pub next_offset_chars: Option<usize>,
}

/// 一页搜索结果：当前页命中列表加上"匹配总数"。
///
/// `hits` 是按 `sort` 排序、再按 `limit`/`offset` 截出的当前页；`total` 是整个查询
/// 匹配的文档数，不受 `limit`/`offset` 截断。分页调用方（MCP 的 search 工具）靠
/// `total` 判断"还有没有下一页"——`offset + hits.len() < total` 就说明后面还有，
/// 否则不必再翻，省得 agent 盲翻空页。
pub struct SearchPage {
    /// 当前页的命中列表，已按 `sort` 排序并按 `limit`/`offset` 截取。
    pub hits: Vec<SearchHit>,
    /// 满足查询的文档总数，不受 `limit`/`offset` 影响。
    pub total: usize,
}

/// 一个索引的只读搜索句柄。
///
/// `Searcher` 只读打开索引，可以和一个并发的写入端（[`crate::IndexUpdater`]、
/// 实时监听、全量重建）共存于同一份索引之上——tantivy 的段文件不可变，读写能
/// 跨线程甚至跨进程并行。代价是 reader 持有的是打开那一刻的段快照，不会自动感知
/// 之后别处提交的新写入；要读到最新一次 commit 的结果，调用方必须显式调用
/// [`Searcher::reload`]。
pub struct Searcher {
    pub(crate) reader: IndexReader,
    pub(crate) parser: QueryParser,
    pub(crate) fields: Fields,
    pub(crate) index_dir: Option<PathBuf>,
    pub(crate) registered_roots: std::sync::RwLock<Vec<PathBuf>>,
}

impl Searcher {
    /// 打开一个已建好的索引的只读句柄。
    ///
    /// 索引目录不存在、或 schema 版本和当前库对不上（旧索引缺 mtime/size 字段）
    /// 时返回 `Err`，错误信息会提示先重建索引。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::Searcher;
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// for hit in searcher.search("关键词", 20)? {
    ///     println!("{}\t{}", hit.path, hit.snippet);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// 打开一个已有索引的只读句柄（默认使用 `ReloadPolicy::OnCommitWithDelay` 自动重载，
    /// 适合常驻桌面端浮窗）。
    pub fn open(index_dir: &Path) -> Result<Self> {
        Self::open_with_reload_policy(index_dir, tantivy::ReloadPolicy::OnCommitWithDelay)
    }

    /// 打开一个已有索引的只读句柄，使用 `ReloadPolicy::Manual`（不启动 tantivy
    /// 后台监听线程），由调用方在每次请求前按需调用 [`Self::reload`] 刷到最新段。
    /// 适合只读 MCP 服务复用缓存句柄，避免重复 mmap 与多余后台线程。
    pub fn open_manual_reload(index_dir: &Path) -> Result<Self> {
        Self::open_with_reload_policy(index_dir, tantivy::ReloadPolicy::Manual)
    }

    fn open_with_reload_policy(
        index_dir: &Path,
        reload_policy: tantivy::ReloadPolicy,
    ) -> Result<Self> {
        // 先校验 schema 版本并解析当前激活代际目录（兼容旧版平铺与 #52 代际布局）。
        let data_dir = crate::meta::active_tantivy_dir(index_dir)?;
        let registered_roots = crate::meta::registered_roots(index_dir).unwrap_or_default();
        let index = Index::open_in_dir(&data_dir).context(crate::i18n::tr_str(
            "打不开索引目录，先跑 `dowse index <目录>` 建一次索引",
        ))?;
        register_tokenizers(&index);

        let (_, fields) = build_schema();
        // 不带字段前缀的查询词，默认同时查文件名和正文
        let mut parser = QueryParser::new(
            index.schema(),
            vec![fields.name, fields.content],
            crate::query_tokenizers(),
        );
        // tantivy 默认词间是 OR，浮窗场景下多词应该收窄结果而不是放宽——
        // 用户敲"限流 中间件"是想要同时含两个词的文档，不是含任意一个词都行。
        // 带引号的短语查询不受影响，QueryParser 会先切出短语再对词间加 AND。
        parser.set_conjunction_by_default();
        let reader = index
            .reader_builder()
            .reload_policy(reload_policy)
            .try_into()?;

        Ok(Self {
            reader,
            parser,
            fields,
            index_dir: Some(index_dir.to_path_buf()),
            registered_roots: std::sync::RwLock::new(registered_roots),
        })
    }

    /// 执行一次全文搜索，返回至多 `limit` 条命中。
    ///
    /// 默认同时查 `name`（文件名）和 `content`（正文）两个字段。查询串里的多个词
    /// **默认按 AND 合取**：`"限流 中间件"` 只命中同时含这两个词的文档，不是含任
    /// 意一个即可（带引号的短语查询照常按相邻位置匹配）。结果按 BM25 相关性分数
    /// 排序。需要扩展名过滤或按 mtime/size 排序，改用
    /// [`search_filtered`](Self::search_filtered) / [`search_advanced`](Self::search_advanced)。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::Searcher;
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// let hits = searcher.search("分布式 限流", 10)?;
    /// for hit in &hits {
    ///     println!("{} ({:.3})", hit.path, hit.score);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn search(&self, query_str: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_advanced(query_str, limit, None, SortMode::Relevance)
    }

    /// 同 search()，多一个可选的扩展名过滤（不含点，大小写不敏感）。
    /// 给 MCP 的 search 工具用；单个扩展名是分组过滤的特例（长度为 1 的集合）。
    pub fn search_filtered(
        &self,
        query_str: &str,
        limit: usize,
        ext: Option<&str>,
    ) -> Result<Vec<SearchHit>> {
        let group: Option<&[&str]> = ext.as_ref().map(std::slice::from_ref);
        self.search_advanced(query_str, limit, group, SortMode::Relevance)
    }

    /// 浮窗"筛选/排序器"两件套的核心入口：query AND ext 分组过滤在 tantivy
    /// 查询层合取（分组内部是 Should 并集，跟 query 之间是 Must），排序按
    /// `sort` 选相关性打分或者 mtime/size 的 fast field 排序——都在查询层
    /// 完成，不是先拿结果再筛/再排，否则筛剩/排后的数量会少于调用方要求的 limit。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::{Searcher, SortMode, ext_group_by_name};
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// // 只在文档类扩展名里搜，按修改时间从新到旧排。
    /// let hits = searcher.search_advanced(
    ///     "季度 报告",
    ///     20,
    ///     ext_group_by_name(Some("doc")),
    ///     SortMode::MtimeDesc,
    /// )?;
    /// println!("命中 {} 条", hits.len());
    /// # Ok(())
    /// # }
    /// ```
    pub fn search_advanced(
        &self,
        query_str: &str,
        limit: usize,
        ext_group: Option<&[&str]>,
        sort: SortMode,
    ) -> Result<Vec<SearchHit>> {
        // 复用分页实现取第一页（offset=0），丢掉总数——不给这条老入口加参数，
        // 避免动到浮窗/CLI 等既有调用方的签名。多算的那次 Count 和 TopDocs 共用
        // 同一次检索（见 search_paged 里的 tuple 收集器），几乎不额外花代价。
        Ok(self
            .search_paged(query_str, limit, 0, ext_group, sort)?
            .hits)
    }

    /// 分页版 [`search_advanced`](Self::search_advanced)：多一个 `offset`（先跳过
    /// 多少条命中）并额外返回匹配总数（[`SearchPage::total`]）。query 与 ext 分组
    /// 过滤、排序都在 tantivy 查询层完成，`TopDocs` 和 `Count` 用同一次检索的
    /// tuple 收集器一起跑——两者本就都要遍历全部命中文档，合成一次遍历，总数几乎
    /// 是白捡的。`offset` 传 0 即取第一页。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::{Searcher, SortMode};
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// // 取第 2 页（每页 20 条）。
    /// let page = searcher.search_paged("季度 报告", 20, 20, None, SortMode::Relevance)?;
    /// println!("本页 {} 条，共 {} 条", page.hits.len(), page.total);
    /// # Ok(())
    /// # }
    /// ```
    pub fn search_paged(
        &self,
        query_str: &str,
        limit: usize,
        offset: usize,
        ext_group: Option<&[&str]>,
        sort: SortMode,
    ) -> Result<SearchPage> {
        self.search_paged_with_prefix(query_str, limit, offset, ext_group, sort, None)
    }

    /// 带精确目录前缀限定的分页搜索（供 MCP `search` 工具的 `path_prefix` 等场景使用）。
    ///
    /// 在 [`search_paged`](Self::search_paged) 的基础上，当 `path_prefix` 为 `Some(dir)` 时，
    /// 在 tantivy 查询层将结果严格收敛到 `dir` 目录内部的文件：
    /// - 自动兼容 `\\?\` / `\\?\UNC\` 扩展长度前缀、正反斜杠（`\` 与 `/`）以及大小写差异；
    /// - 强制要求前缀后紧跟路径分隔符边界，因此 `"D:\\docs"` 会命中 `D:\docs\a.md` 与
    ///   `\\?\D:\docs\sub\b.md`，绝不会误命中同级兄弟目录 `D:\docs中文\a.md` 或 `D:\docs2\a.md`；
    /// - 过滤在 `TopDocs` 与 `Count` 收集器之前同一趟完成，返回的分页 `hits` 与匹配总数
    ///   [`SearchPage::total`] 均 100% 精确。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::{Searcher, SortMode};
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// let page = searcher.search_paged_with_prefix(
    ///     "限流",
    ///     20,
    ///     0,
    ///     None,
    ///     SortMode::Relevance,
    ///     Some(r"D:\projects\api"),
    /// )?;
    /// println!("目录内命中 {} 条（共 {} 条）", page.hits.len(), page.total);
    /// # Ok(())
    /// # }
    /// ```
    pub fn search_paged_with_prefix(
        &self,
        query_str: &str,
        limit: usize,
        offset: usize,
        ext_group: Option<&[&str]>,
        sort: SortMode,
        path_prefix: Option<&str>,
    ) -> Result<SearchPage> {
        self.search_paged_with_filters(
            query_str,
            limit,
            offset,
            sort,
            SearchFilters {
                ext_group,
                path_prefix,
                ..SearchFilters::default()
            },
        )
    }

    /// 带完整正/反过滤条件（`ext_group` / `exclude_exts` / `path_prefix` / `exclude_paths`）
    /// 的分页搜索入口；同时为每条命中计算正文首处命中的 `first_line` / `first_page`。
    pub fn search_paged_with_filters(
        &self,
        query_str: &str,
        limit: usize,
        offset: usize,
        sort: SortMode,
        filters: SearchFilters<'_>,
    ) -> Result<SearchPage> {
        if limit == 0 {
            bail!(crate::i18n::tr_str("limit 必须大于 0"));
        }
        if query_str.len() > MAX_QUERY_BYTES {
            bail!(tr!(
                "查询串过长（{} 字节，上限 {} 字节）",
                query_str.len(),
                MAX_QUERY_BYTES
            ));
        }
        let (retrieval_query, snippet_query) = self.build_queries(query_str)?;
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, retrieval_query)];
        if let Some(exts) = filters.ext_group
            && let Some(ext_q) = self.build_ext_group_query(exts)
        {
            clauses.push((Occur::Must, ext_q));
        }
        if let Some(excl_exts) = filters.exclude_exts {
            for ext in excl_exts {
                let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                if !clean.is_empty() {
                    let term = Term::from_field_text(self.fields.ext, &clean);
                    clauses.push((
                        Occur::MustNot,
                        Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                    ));
                }
            }
        }
        if let Some(prefix) = filters.path_prefix {
            clauses.push((Occur::Must, self.build_path_prefix_query(prefix)?));
        }
        if let Some(excl_paths) = filters.exclude_paths {
            for excl in excl_paths {
                clauses.push((Occur::MustNot, self.build_path_prefix_query(excl)?));
            }
        }
        let query: Box<dyn Query> = if clauses.len() == 1 {
            clauses.pop().expect("刚放入至少一项").1
        } else {
            Box::new(BooleanQuery::new(clauses))
        };
        let searcher = self.reader.searcher();

        let mut snippet_gen =
            SnippetGenerator::create(&searcher, &snippet_query, self.fields.content)?;
        snippet_gen.set_max_num_chars(SNIPPET_MAX_CHARS);

        let (addrs, mut total): (Vec<(f32, DocAddress)>, usize) = match sort {
            SortMode::Relevance => {
                let (top, total) = searcher.search(
                    &query,
                    &(
                        TopDocs::with_limit(limit)
                            .and_offset(offset)
                            .order_by_score(),
                        Count,
                    ),
                )?;
                (top, total)
            }
            SortMode::MtimeDesc => {
                let (top, total) = searcher.search(
                    &query,
                    &(
                        TopDocs::with_limit(limit)
                            .and_offset(offset)
                            .order_by_fast_field::<i64>("mtime", Order::Desc),
                        Count,
                    ),
                )?;
                (
                    top.into_iter().map(|(_, addr)| (0.0, addr)).collect(),
                    total,
                )
            }
            SortMode::MtimeAsc => {
                let (top, total) = searcher.search(
                    &query,
                    &(
                        TopDocs::with_limit(limit)
                            .and_offset(offset)
                            .order_by_fast_field::<i64>("mtime", Order::Asc),
                        Count,
                    ),
                )?;
                (
                    top.into_iter().map(|(_, addr)| (0.0, addr)).collect(),
                    total,
                )
            }
            SortMode::SizeDesc => {
                let (top, total) = searcher.search(
                    &query,
                    &(
                        TopDocs::with_limit(limit)
                            .and_offset(offset)
                            .order_by_fast_field::<u64>("size", Order::Desc),
                        Count,
                    ),
                )?;
                (
                    top.into_iter().map(|(_, addr)| (0.0, addr)).collect(),
                    total,
                )
            }
        };

        let matchers = extract_content_matchers(query_str).unwrap_or_default();
        let mut hits = Vec::with_capacity(addrs.len());
        for (score, addr) in addrs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let path = doc
                .get_first(self.fields.path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            if crate::secret_guard::is_sensitive_path(Path::new(&path)) {
                total = total.saturating_sub(1);
                continue;
            }
            let content = doc
                .get_first(self.fields.content)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let ext = doc
                .get_first(self.fields.ext)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let kind = doc
                .get_first(self.fields.kind)
                .and_then(|v| v.as_str())
                .unwrap_or("text");
            let ext_lower = ext.to_ascii_lowercase();
            let is_paged_pdf = ext_lower == "pdf" && kind != "image" && !content.is_empty();

            let (best_anchor, merged_ranges) = if !content.is_empty() && !matchers.is_empty() {
                locate_best_anchor_and_ranges(content, &matchers)
            } else {
                (None, Vec::new())
            };

            let (first_line, first_page) = if let Some(anchor) = best_anchor
                && (is_paged_pdf || is_line_oriented_file(&ext_lower, kind))
            {
                location_at_offset(content, &ext_lower, kind, is_paged_pdf, anchor)
            } else {
                (None, None)
            };

            let (snippet, highlighted) = if let Some(anchor) = best_anchor
                && !merged_ranges.is_empty()
            {
                snippet_around_anchor(
                    content,
                    anchor,
                    &merged_ranges,
                    is_paged_pdf,
                    SNIPPET_MAX_CHARS,
                )
            } else {
                snippet_with_fallback(&snippet_gen, content, SNIPPET_MAX_CHARS)
            };

            hits.push(SearchHit {
                path,
                score,
                snippet,
                highlighted,
                ext,
                first_line,
                first_page,
            });
        }
        Ok(SearchPage { hits, total })
    }

    /// 把查询串翻成两份 tantivy 查询：`.0` 用于检索（含全部操作符条件），`.1` 只含
    /// 内容词、供摘要/预览高亮用。
    ///
    /// 分叉在这里：没有操作符且只含普通输入字符时走 autocomplete 查询计划；引号等
    /// QueryParser 语法仍交回原解析器；`path:` / `mtime:` / `size:` / `OR` / `NOT`
    /// 等结构化操作符走下面的显式拼装。
    /// 容错解析单段内容查询：正常查询直接走 tantivy `QueryParser`；
    /// 遇到代码符号/Redis Key/IPv6（如 `billing:ledger`、`2605:52c0:2:872`、
    /// `{billing}`、`NewFoo(nil`、`r.GET("/health"`）触发 `QueryParser` 语法错误或
    /// 未知字段错误时，自动降级为小写清洗后的安全字面词合取查询，不再整次报错。
    fn parse_query_resilient(&self, raw: &str) -> Result<Box<dyn Query>> {
        let preprocessed = preprocess_for_query_parser(raw);
        if preprocessed.is_empty() {
            return Ok(Box::new(BooleanQuery::new(Vec::new())));
        }
        any_spelling(&preprocessed, |text| {
            Ok(self.parser.parse_query(text).unwrap_or_else(|_| {
                let sanitized = sanitize_literal_query(text);
                if sanitized.is_empty() {
                    return Box::new(BooleanQuery::new(Vec::new()));
                }
                self.parser
                    .parse_query(&sanitized)
                    .unwrap_or_else(|_| Box::new(BooleanQuery::new(Vec::new())))
            }))
        })
    }

    fn build_quoted_phrase_queries(&self, inner: &str) -> (Box<dyn Query>, Box<dyn Query>) {
        let tokens = query_tokens(inner);
        if tokens.is_empty() {
            return (
                Box::new(BooleanQuery::new(Vec::new())),
                Box::new(BooleanQuery::new(Vec::new())),
            );
        }
        let on_field = |field: Field| {
            any_phrase_spelling(&tokens, |tokens| match tokens {
                [(_, word)] => term_query(field, word),
                _ => phrase_query(field, tokens),
            })
        };
        (
            either(on_field(self.fields.name), on_field(self.fields.content)),
            on_field(self.fields.content),
        )
    }

    /// 构造单个普通词段（CJK 连续串或字母数字词）的召回与摘要高亮查询：
    /// - CJK 段统一查 `name_chars` / `content_chars` 逐字短语（单字与跨词子串全覆盖）；
    /// - 末尾正在输入的字母数字词查 `name_prefixes` / `content_prefixes` 并对精确词加权；
    /// - 非末词或带尾空格的字母数字词在正文侧保持“高权重精确词 `fields.content` + 低权重前缀 `content_prefixes`”并联，
    ///   彻底消除敲空格或继续输第二词时的前缀断崖；
    /// - 对多词查询中非末尾的 `<= 2` 字母纯 ASCII 短词（如 `"go 规范"` 中的 `"go"`、`"js 架构"` 中的 `"js"`），
    ///   文件名侧仅查 `fields.name` 原词与前缀，不查含汉字拼音的 `name_prefixes`，消除 `"公[gong]"` 半截全拼假阳性。
    fn build_part_recall_queries(
        &self,
        part: &TypeaheadPart,
        is_active_last_prefix: bool,
        is_non_last_in_multi: bool,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        match part {
            TypeaheadPart::Cjk(chars) => Ok((
                either(
                    cjk_phrase_query(self.fields.name_chars, chars),
                    cjk_phrase_query(self.fields.content_chars, chars),
                ),
                cjk_phrase_query(self.fields.content_chars, chars),
            )),
            TypeaheadPart::Word(word) => {
                let recall = any_spelling(word, |word| {
                    let is_short_ascii_alpha_non_last = is_non_last_in_multi
                        && word.len() <= 2
                        && word.bytes().all(|b| b.is_ascii_alphabetic());

                    let name_q: Box<dyn Query> = if is_short_ascii_alpha_non_last {
                        Box::new(BooleanQuery::new(vec![
                            (
                                Occur::Should,
                                Box::new(BoostQuery::new(term_query(self.fields.name, word), 2.0)),
                            ),
                            (
                                Occur::Should,
                                Box::new(BoostQuery::new(
                                    word_prefix_on_raw_field(self.fields.name, word)?,
                                    0.35,
                                )),
                            ),
                        ]))
                    } else {
                        Box::new(BooleanQuery::new(vec![
                            (
                                Occur::Should,
                                Box::new(BoostQuery::new(term_query(self.fields.name, word), 2.0)),
                            ),
                            (
                                Occur::Should,
                                word_prefix_query(
                                    self.fields.name_prefixes,
                                    self.fields.name,
                                    word,
                                )?,
                            ),
                        ]))
                    };

                    let prefix_weight = if is_active_last_prefix { 1.0 } else { 0.35 };
                    let content_q: Box<dyn Query> = Box::new(BooleanQuery::new(vec![
                        (
                            Occur::Should,
                            Box::new(BoostQuery::new(term_query(self.fields.content, word), 2.0)),
                        ),
                        (
                            Occur::Should,
                            Box::new(BoostQuery::new(
                                word_prefix_query(
                                    self.fields.content_prefixes,
                                    self.fields.content,
                                    word,
                                )?,
                                prefix_weight,
                            )),
                        ),
                    ]));

                    Ok(either(name_q, content_q))
                })?;
                let snippet = any_spelling(word, |word| {
                    Ok(either(
                        term_query(self.fields.content, word),
                        word_prefix_query(self.fields.content_prefixes, self.fields.content, word)?,
                    ))
                })?;
                Ok((recall, snippet))
            }
        }
    }

    fn build_atoms_queries(
        &self,
        raw_for_boost: &str,
        atoms: &[FreeformAtom],
        prefix_last: bool,
        extra_group_clauses: usize,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        if atoms.is_empty() {
            return Ok((
                Box::new(BooleanQuery::new(Vec::new())),
                Box::new(BooleanQuery::new(Vec::new())),
            ));
        }

        let total_items = atoms.len() + extra_group_clauses;
        let last_idx = atoms.len() - 1;
        let mut recall: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(atoms.len());
        let mut snippet: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(atoms.len());

        for (idx, atom) in atoms.iter().enumerate() {
            match atom {
                FreeformAtom::Ext(clean_ext) => {
                    let term = Term::from_field_text(self.fields.ext, clean_ext);
                    recall.push((
                        Occur::Must,
                        Box::new(TermQuery::new(term, IndexRecordOption::Basic)),
                    ));
                }
                FreeformAtom::QuotedPhrase(inner) => {
                    let (rq, sq) = self.build_quoted_phrase_queries(inner);
                    recall.push((Occur::Must, rq));
                    snippet.push((Occur::Must, sq));
                }
                FreeformAtom::Part(part) => {
                    let is_active_last_prefix =
                        prefix_last && extra_group_clauses == 0 && idx == last_idx;
                    let is_non_last_in_multi =
                        total_items >= 2 && (idx < last_idx || extra_group_clauses > 0);
                    let (rq, sq) = self.build_part_recall_queries(
                        part,
                        is_active_last_prefix,
                        is_non_last_in_multi,
                    )?;
                    recall.push((Occur::Must, rq));
                    snippet.push((Occur::Must, sq));
                }
            }
        }

        let stable_recall = Box::new(BooleanQuery::new(recall)) as Box<dyn Query>;
        let relevance_boost = BoostQuery::new(self.parse_query_resilient(raw_for_boost)?, 2.0);
        Ok((
            Box::new(BooleanQuery::new(vec![
                (Occur::Must, stable_recall),
                (Occur::Should, Box::new(relevance_boost)),
            ])),
            Box::new(BooleanQuery::new(snippet)),
        ))
    }

    fn build_excluded_query(&self, raw_term: &str) -> Result<Option<Box<dyn Query>>> {
        let atoms = parse_freeform_atoms(raw_term);
        if atoms.is_empty() {
            return Ok(None);
        }
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(atoms.len());
        for atom in &atoms {
            match atom {
                FreeformAtom::Ext(clean_ext) => {
                    let term = Term::from_field_text(self.fields.ext, clean_ext);
                    clauses.push((
                        Occur::Must,
                        Box::new(TermQuery::new(term, IndexRecordOption::Basic)),
                    ));
                }
                FreeformAtom::QuotedPhrase(inner) => {
                    clauses.push((Occur::Must, self.build_quoted_phrase_queries(inner).0));
                }
                FreeformAtom::Part(TypeaheadPart::Cjk(chars)) => {
                    clauses.push((
                        Occur::Must,
                        Box::new(BooleanQuery::new(vec![
                            (
                                Occur::Should,
                                cjk_phrase_query(self.fields.name_chars, chars),
                            ),
                            (
                                Occur::Should,
                                cjk_phrase_query(self.fields.content_chars, chars),
                            ),
                        ])),
                    ));
                }
                FreeformAtom::Part(TypeaheadPart::Word(word)) => {
                    clauses.push((
                        Occur::Must,
                        any_spelling(word, |word| {
                            Ok(either(
                                term_query(self.fields.name, word),
                                term_query(self.fields.content, word),
                            ))
                        })?,
                    ));
                }
            }
        }
        if clauses.len() == 1 {
            Ok(Some(clauses.pop().expect("len == 1").1))
        } else {
            Ok(Some(Box::new(BooleanQuery::new(clauses))))
        }
    }

    fn build_queries(&self, query_str: &str) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        if query_str.len() > MAX_QUERY_BYTES {
            bail!(tr!(
                "查询串过长（{} 字节，上限 {} 字节）",
                query_str.len(),
                MAX_QUERY_BYTES
            ));
        }
        let parsed = query::parse(query_str)?;
        if !parsed.has_operators {
            let normalized = query::normalize_tag_separators(query_str);
            let prefix_last = !normalized.chars().last().is_some_and(char::is_whitespace);
            if let Some(parts) = plain_typeahead_parts(&normalized) {
                return self.build_typeahead_queries(&normalized, &parts, prefix_last);
            }
            let atoms = parse_freeform_atoms(&normalized);
            return self.build_atoms_queries(&normalized, &atoms, prefix_last, 0);
        }
        self.build_from_parsed(&parsed)
    }

    /// 普通输入走独立 autocomplete 召回通道：每个 CJK 连续段是逐字短语，普通字母数字词
    /// 同时兼容前缀与精确匹配（精确词高权重置顶），彻底消除末尾空格与非末词前缀断崖。
    fn build_typeahead_queries(
        &self,
        query_str: &str,
        parts: &[TypeaheadPart],
        prefix_last: bool,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let atoms: Vec<FreeformAtom> = parts.iter().cloned().map(FreeformAtom::Part).collect();
        self.build_atoms_queries(query_str, &atoms, prefix_last, 0)
    }

    /// 把结构化的 [`query::Parsed`] 拼成（检索查询, 纯内容高亮查询）。
    ///
    /// 组内各条件 AND（`Occur::Must`，排除词走 `Occur::MustNot`），组间 OR
    /// （`Occur::Should`），落实"AND 优先级高于 OR"。正向 `group.content` 与无操作符路径共用
    /// 同一套 `*_chars` / `*_prefixes` / 短语召回原子，彻底消除带操作符时的召回断崖。
    fn build_from_parsed(
        &self,
        parsed: &query::Parsed,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let mut group_queries: Vec<Box<dyn Query>> = Vec::new();
        let mut content_only: Vec<(Occur, Box<dyn Query>)> = Vec::new();

        for group in &parsed.groups {
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();

            if !group.content.is_empty() {
                let joined = group.content.join(" ");
                let atoms = parse_freeform_atoms(&joined);
                if !atoms.is_empty() {
                    let extra = group.texts.len()
                        + group.paths.len()
                        + group.mtimes.len()
                        + group.sizes.len();
                    let (rq, sq) = self.build_atoms_queries(&joined, &atoms, false, extra)?;
                    clauses.push((Occur::Must, rq));
                    content_only.push((Occur::Should, sq));
                }
            }
            for text in &group.texts {
                let (retrieval_q, snippet_q) = self.build_text_query(text)?;
                clauses.push((Occur::Must, retrieval_q));
                content_only.push((Occur::Should, snippet_q));
            }
            for term in &group.excluded {
                if let Some(excl_q) = self.build_excluded_query(term)? {
                    clauses.push((Occur::MustNot, excl_q));
                }
            }
            for path in &group.paths {
                clauses.push((Occur::Must, self.build_path_query(path)?));
            }
            for bound in &group.mtimes {
                clauses.push((Occur::Must, self.build_mtime_query(bound)));
            }
            for bound in &group.sizes {
                clauses.push((Occur::Must, self.build_size_query(bound)));
            }

            let has_positive = clauses.iter().any(|(occ, _)| *occ != Occur::MustNot);
            if !has_positive {
                clauses.push((Occur::Must, Box::new(AllQuery)));
            }
            group_queries.push(Box::new(BooleanQuery::new(clauses)));
        }

        let retrieval: Box<dyn Query> = if group_queries.len() == 1 {
            group_queries.pop().expect("已判定非空")
        } else {
            let shoulds = group_queries
                .into_iter()
                .map(|q| (Occur::Should, q))
                .collect();
            Box::new(BooleanQuery::new(shoulds))
        };

        let snippet: Box<dyn Query> = Box::new(BooleanQuery::new(content_only));
        Ok((retrieval, snippet))
    }

    /// 把一条 `text:` / `content:` 操作数拼成仅检索正文 / OCR 文本的查询，
    /// 不匹配文件名（Issue #61）。返回 `(检索查询, 摘要高亮查询)`。
    fn build_text_query(&self, text: &query::TextTerm) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let content = self.fields.content;
        let tokens = query_tokens(&text.operand);
        if tokens.is_empty() {
            bail!(tr!(
                "text: 操作数 \"{}\" 里没有可检索的内容（全是标点/空白？）",
                text.operand
            ));
        }

        let make_content_query = || -> Result<Box<dyn Query>> {
            if text.phrase && tokens.len() >= 2 {
                return Ok(any_phrase_spelling(&tokens, |tokens| {
                    phrase_query(content, tokens)
                }));
            }
            let mut clauses = tokens
                .iter()
                .map(|(_, word)| {
                    let query = any_spelling(word, |word| Ok(term_query(content, word)))?;
                    Ok((Occur::Must, query))
                })
                .collect::<Result<Vec<_>>>()?;
            if clauses.len() == 1 {
                return Ok(clauses.pop().expect("len == 1").1);
            }
            Ok(Box::new(BooleanQuery::new(clauses)))
        };

        let snippet_query = make_content_query()?;

        // 非短语且含 CJK 字符（汉字 / 假名 / 谚文）时，按 `content_chars` 逐字短语匹配 CJK 段。
        if !text.phrase {
            let parts = extract_parts_from_unquoted(&text.operand);
            if parts.iter().any(|p| matches!(p, TypeaheadPart::Cjk(_))) {
                let clauses: Vec<(Occur, Box<dyn Query>)> = parts
                    .into_iter()
                    .map(|part| {
                        let q = match part {
                            TypeaheadPart::Cjk(chars) => {
                                cjk_phrase_query(self.fields.content_chars, &chars)
                            }
                            TypeaheadPart::Word(word) => {
                                any_spelling(&word, |word| Ok(term_query(content, word)))?
                            }
                        };
                        Ok((Occur::Must, q))
                    })
                    .collect::<Result<_>>()?;
                return Ok((Box::new(BooleanQuery::new(clauses)), snippet_query));
            }
        }

        Ok((make_content_query()?, snippet_query))
    }

    /// 把一条 `path:` 操作数拼成 `path_text`（及含 CJK 时的 `path` FST 正则子串）查询。
    ///
    /// - 使用与索引侧同一套位置格点的 [`crate::tokenizer::MixedTokenizer`]，确保带引号跨词短语
    ///   （如 `path:"大学\报告"`）按精确相邻位置匹配；
    /// - 当查询词包含 CJK 字符时，额外用 `Occur::Should` 并联一条针对 `fields.path`（STRING）的
    ///   安全转义子串 `RegexQuery`，无需升级 Schema 即可命中奇数长度跨词中文路径（如 `path:财务报`）。
    fn build_path_query(&self, path: &query::PathTerm) -> Result<Box<dyn Query>> {
        let field = self.fields.path_text;
        let tokens = query_tokens(&path.operand);

        let has_cjk = path.operand.chars().any(crate::tokenizer::is_cjk);
        if tokens.is_empty() && !has_cjk {
            bail!(tr!(
                "path: 操作数 \"{}\" 里没有可检索的内容（全是标点/空白？）",
                path.operand
            ));
        }

        let mut branches: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        if !tokens.is_empty() {
            let token_q = if path.phrase && tokens.len() >= 2 {
                any_phrase_spelling(&tokens, |tokens| phrase_query(field, tokens))
            } else {
                let mut clauses = tokens
                    .iter()
                    .map(|(_, word)| {
                        let query = any_spelling(word, |word| {
                            let term = Term::from_field_text(field, word);
                            Ok(Box::new(TermQuery::new(term, IndexRecordOption::Basic)))
                        })?;
                        Ok((Occur::Must, query))
                    })
                    .collect::<Result<Vec<_>>>()?;
                if clauses.len() == 1 {
                    clauses.pop().expect("len == 1").1
                } else {
                    Box::new(BooleanQuery::new(clauses))
                }
            };
            branches.push((Occur::Should, token_q));
        }

        if has_cjk {
            let mut pattern = String::with_capacity(path.operand.len() * 2 + 8);
            pattern.push_str(".*");
            push_accent_insensitive_regex_literal(path.operand.trim(), &mut pattern);
            pattern.push_str(".*");
            // 展开全部变音写法的正则在路径很长时会超出自动机的大小上限，此时退回只忽略大小写。
            let regex = RegexQuery::from_pattern(&pattern, self.fields.path).or_else(|_| {
                let mut pattern = String::from(".*");
                push_path_regex_literal(path.operand.trim(), &mut pattern);
                pattern.push_str(".*");
                RegexQuery::from_pattern(&pattern, self.fields.path)
            });
            if let Ok(rq) = regex {
                branches.push((Occur::Should, Box::new(rq)));
            }
        }

        if branches.is_empty() {
            bail!(tr!(
                "path: 操作数 \"{}\" 里没有可检索的内容（全是标点/空白？）",
                path.operand
            ));
        }
        if branches.len() == 1 {
            Ok(branches.pop().expect("len == 1").1)
        } else {
            Ok(Box::new(BooleanQuery::new(branches)))
        }
    }

    /// 构造扩展名分组过滤查询（自动裁剪空白、剥除前导 `.` 并转小写；无有效扩展名时返回 `None`）。
    /// 0 权重过滤，不干扰 BM25 打分。
    pub(crate) fn build_ext_group_query(&self, exts: &[&str]) -> Option<Box<dyn Query>> {
        let ext_should: Vec<(Occur, Box<dyn Query>)> = exts
            .iter()
            .filter_map(|ext| {
                let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                if clean.is_empty() {
                    return None;
                }
                let term = Term::from_field_text(self.fields.ext, &clean);
                Some((
                    Occur::Should,
                    Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                ))
            })
            .collect();
        if ext_should.is_empty() {
            None
        } else {
            Some(Box::new(BoostQuery::new(
                Box::new(BooleanQuery::new(ext_should)),
                0.0,
            )))
        }
    }

    /// 构造精确目录边界的 `path` 字段过滤查询（0 权重过滤，不干扰 BM25 打分）。
    ///
    /// - 相对路径（如 `exclude_path: ["tests"]` 或 `["crates/dowse/tests"]`）仅走字面目录边界正则，
    ///   绝不调用 `best_effort_normalize` 误绑到进程 CWD；
    /// - 未注册在 `registered_roots` 中的远程 UNC 路径绝不调用磁盘 `canonicalize()`，彻底阻断出站 SMB 握手。
    pub(crate) fn build_path_prefix_query(&self, raw_prefix: &str) -> Result<Box<dyn Query>> {
        let trimmed = raw_prefix.trim();
        if trimmed.is_empty() {
            bail!(crate::i18n::tr_str("path_prefix 不能为空"));
        }
        let (root_kind, _) = parse_prefix_root_and_components(trimmed)?;
        let primary_pattern = path_prefix_regex_pattern(trimmed)?;
        let mut queries: Vec<(Occur, Box<dyn Query>)> = vec![(
            Occur::Should,
            Box::new(RegexQuery::from_pattern(
                &primary_pattern,
                self.fields.path,
            )?) as Box<dyn Query>,
        )];

        if root_kind != PrefixRoot::Relative && self.can_touch_filesystem_for_path(trimmed) {
            let disk_norm = crate::meta::best_effort_normalize(Path::new(trimmed));
            let disk_norm_str = disk_norm.to_string_lossy();
            if let Ok(alt_pattern) = path_prefix_regex_pattern(&disk_norm_str)
                && alt_pattern != primary_pattern
            {
                queries.push((
                    Occur::Should,
                    Box::new(RegexQuery::from_pattern(&alt_pattern, self.fields.path)?)
                        as Box<dyn Query>,
                ));
            }
        }

        let filter: Box<dyn Query> = if queries.len() == 1 {
            queries.pop().expect("已判定长度为 1").1
        } else {
            Box::new(BooleanQuery::new(queries))
        };
        Ok(Box::new(BoostQuery::new(filter, 0.0)))
    }

    /// 把一条 `mtime:` 过滤拼成 mtime 字段上的 [`RangeQuery`]。mtime 是 i64 FAST 字段，
    /// tantivy 0.26 的 RangeQuery 直接走 fast field 扫描，不需要额外索引属性。
    /// 日期已在 [`query`] 层归约成"当天/次日 0 点"两个毫秒边界，这里只按比较符
    /// 选开闭端（见 [`query::DateBound`] 对"整天"语义的说明）。
    fn build_mtime_query(&self, bound: &query::DateBound) -> Box<dyn Query> {
        let field = self.fields.mtime;
        let start = Term::from_field_i64(field, bound.start_ms);
        let next = Term::from_field_i64(field, bound.next_ms);
        let (lower, upper) = match bound.cmp {
            Cmp::Gt => (Bound::Included(next), Bound::Unbounded),
            Cmp::Ge => (Bound::Included(start), Bound::Unbounded),
            Cmp::Lt => (Bound::Unbounded, Bound::Excluded(start)),
            Cmp::Le => (Bound::Unbounded, Bound::Excluded(next)),
        };
        Box::new(RangeQuery::new(lower, upper))
    }

    /// 把一条 `size:` 过滤拼成 size 字段上的 [`RangeQuery`]。size 是 u64 FAST 字段，
    /// 同样走 fast field 范围扫描。阈值已在 [`query`] 层折算成字节。
    fn build_size_query(&self, bound: &query::SizeBound) -> Box<dyn Query> {
        let field = self.fields.size;
        let term = Term::from_field_u64(field, bound.bytes);
        let (lower, upper) = match bound.cmp {
            Cmp::Gt => (Bound::Excluded(term), Bound::Unbounded),
            Cmp::Ge => (Bound::Included(term), Bound::Unbounded),
            Cmp::Lt => (Bound::Unbounded, Bound::Excluded(term)),
            Cmp::Le => (Bound::Unbounded, Bound::Included(term)),
        };
        Box::new(RangeQuery::new(lower, upper))
    }

    /// 索引里的文档总数，给 CLI 的状态输出用。
    ///
    /// 读的是这个 searcher 当前 reader 快照里的数字——是打开（或上一次
    /// [`reload`](Self::reload)）那一刻的定格计数，不是实时值。并发写入端提交的
    /// 新文档要等下一次 `reload` 才会反映进来。
    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    /// `root` 前缀下的文档数——多根索引（里程碑 7）托盘"索引文件夹"子菜单
    /// 每根一项要显示"路径 + N 篇"。使用大小写与 `\\?\` 前缀无关、且严格遵守目录分隔符边界的
    /// 子树查询，避免同前缀兄弟目录误计或 Windows 路径大小写/扩展前缀差异漏计。
    pub fn count_under(&self, root: &Path) -> Result<u64> {
        let query = build_path_tree_query(self.fields.path, root);
        let searcher = self.reader.searcher();
        Ok(searcher.search(&query, &Count)? as u64)
    }

    /// 重新加载 reader，读到最新一次 commit 的段。
    ///
    /// MCP server 是独立进程，只读打开浮窗侧持有写权的同一份索引：tantivy 的段文件
    /// 不可变、读写可跨进程共存，但 reader 不会自己感知到别的进程提交了新段。
    /// 调用方（MCP 工具处理函数）应在每次请求前调用一次，保证读到浮窗侧最新的索引状态。
    pub fn reload(&self) -> Result<()> {
        self.reader
            .reload()
            .context(crate::i18n::tr_str("索引 reader 重载失败"))?;
        if let Some(ref dir) = self.index_dir
            && let Ok(fresh_roots) = crate::meta::registered_roots(dir)
        {
            *self
                .registered_roots
                .write()
                .unwrap_or_else(|e| e.into_inner()) = fresh_roots;
        }
        Ok(())
    }

    fn can_touch_filesystem_for_path(&self, raw: &str) -> bool {
        if is_remote_unc_path(raw) {
            let roots = self
                .registered_roots
                .read()
                .unwrap_or_else(|e| e.into_inner());
            lexical_unc_under_registered_roots(Path::new(raw.trim()), &roots)
        } else {
            true
        }
    }

    fn is_stored_path_allowed_by_roots(&self, stored_path: &str) -> bool {
        let roots = self
            .registered_roots
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if roots.is_empty() {
            return true;
        }
        let candidate = Path::new(stored_path);
        roots
            .iter()
            .any(|root| crate::meta::path_is_same_or_inside(candidate, root))
    }

    fn path_lookup_candidates(&self, path: &str) -> Vec<String> {
        let mut out = Vec::with_capacity(5);
        let push_unique = |list: &mut Vec<String>, s: String| {
            if !s.is_empty() && !list.iter().any(|x| x == &s) {
                list.push(s);
            }
        };
        push_unique(&mut out, path.to_string());
        let norm = path.replace('/', "\\");
        push_unique(&mut out, norm.clone());
        if let Some(rest) = norm.strip_prefix(r"\\?\UNC\") {
            push_unique(&mut out, format!(r"\\{rest}"));
        } else if let Some(rest) = norm.strip_prefix(r"\\?\") {
            push_unique(&mut out, rest.to_string());
        } else if let Some(rest) = norm.strip_prefix(r"\\") {
            push_unique(&mut out, format!(r"\\?\UNC\{rest}"));
        } else {
            push_unique(&mut out, format!(r"\\?\{norm}"));
        }
        if self.can_touch_filesystem_for_path(path)
            && let Ok(canon) = Path::new(path).canonicalize()
        {
            push_unique(&mut out, canon.to_string_lossy().into_owned());
        }
        out
    }

    fn resolve_indexed_path(
        &self,
        searcher: &tantivy::Searcher,
        path: &str,
    ) -> Result<Option<(String, tantivy::DocAddress)>> {
        if crate::secret_guard::is_sensitive_path(Path::new(path.trim())) {
            return Ok(None);
        }
        for cand in self.path_lookup_candidates(path) {
            if crate::secret_guard::is_sensitive_path(Path::new(&cand)) {
                continue;
            }
            let path_query = TermQuery::new(
                Term::from_field_text(self.fields.path, &cand),
                IndexRecordOption::Basic,
            );
            let docs = searcher.search(&path_query, &TopDocs::with_limit(1).order_by_score())?;
            if let Some((_, addr)) = docs.into_iter().next() {
                let doc: TantivyDocument = searcher.doc(addr)?;
                let stored_path = doc
                    .get_first(self.fields.path)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if crate::secret_guard::is_sensitive_path(Path::new(stored_path))
                    || !self.is_stored_path_allowed_by_roots(stored_path)
                {
                    return Ok(None);
                }
                return Ok(Some((cand, addr)));
            }
        }
        Ok(None)
    }

    /// 按精确路径分块读取已索引正文。
    ///
    /// `offset_chars` 和 `max_chars` 都按 Unicode 字符计数，避免调用方处理 UTF-8 字节
    /// 边界。路径不在索引里时返回 `None`；offset 超过全文长度时返回空的末页。
    pub fn read_indexed_content_chunk(
        &self,
        path: &str,
        offset_chars: usize,
        max_chars: usize,
    ) -> Result<Option<IndexedContentChunk>> {
        if max_chars == 0 {
            bail!(crate::i18n::tr_str("max_chars 必须大于 0"));
        }
        let searcher = self.reader.searcher();
        let Some((_, addr)) = self.resolve_indexed_path(&searcher, path)? else {
            return Ok(None);
        };

        let doc: TantivyDocument = searcher.doc(addr)?;
        let content = doc
            .get_first(self.fields.content)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let mut chars = content.chars().skip(offset_chars);
        let chunk: String = chars.by_ref().take(max_chars).collect();
        let returned_chars = chunk.chars().count();
        let end = offset_chars.saturating_add(returned_chars);
        let has_more = chars.next().is_some();

        Ok(Some(IndexedContentChunk {
            content: chunk,
            offset_chars,
            returned_chars,
            next_offset_chars: has_more.then_some(end),
        }))
    }

    /// 按路径取该文档更长的预览上下文（约 1500 字），命中词区间跟 search() 同一契约。
    /// 用于浮窗右侧预览区：用户在结果列表里选中一行后，用它的 path 和当前查询词
    /// 换一份比列表摘要（160 字）长得多的窗口。
    ///
    /// path 找不到、或者该文档已不在索引里（比如原文件被删除后索引还没重建），返回 None。
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> anyhow::Result<()> {
    /// use std::path::Path;
    /// use dowse::Searcher;
    ///
    /// let searcher = Searcher::open(Path::new("./my-index"))?;
    /// let hits = searcher.search("限流器", 10)?;
    /// if let Some(hit) = hits.first() {
    ///     // 路径存在则拿到更长的预览窗口；文档已不在索引里则是 None。
    ///     match searcher.preview(&hit.path, "限流器")? {
    ///         Some(preview) => println!("{}", preview.snippet),
    ///         None => println!("该文档已不在索引里"),
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn preview(&self, path: &str, query_str: &str) -> Result<Option<PreviewHit>> {
        if query_str.len() > MAX_QUERY_BYTES {
            bail!(tr!(
                "查询串过长（{} 字节，上限 {} 字节）",
                query_str.len(),
                MAX_QUERY_BYTES
            ));
        }
        let searcher = self.reader.searcher();
        let typeahead_prefix = typeahead_prefix_token(query_str);
        let Some((matched_path, _)) = self.resolve_indexed_path(&searcher, path)? else {
            return Ok(None);
        };
        let path_term = Term::from_field_text(self.fields.path, &matched_path);
        let path_query = TermQuery::new(path_term, IndexRecordOption::Basic);

        let (_retrieval, content_query) = self.build_queries(query_str)?;
        let combined = BooleanQuery::new(vec![
            (Occur::Must, Box::new(path_query.clone()) as Box<dyn Query>),
            (Occur::Must, content_query),
        ]);

        let top_docs = searcher.search(&combined, &TopDocs::with_limit(1).order_by_score())?;
        if let Some((_, addr)) = top_docs.into_iter().next() {
            let mut snippet_gen =
                SnippetGenerator::create(&searcher, &combined, self.fields.content)?;
            snippet_gen.set_max_num_chars(PREVIEW_MAX_CHARS);

            let doc: TantivyDocument = searcher.doc(addr)?;
            let content = doc
                .get_first(self.fields.content)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let kind = doc
                .get_first(self.fields.kind)
                .and_then(|v| v.as_str())
                .unwrap_or("text");
            let (size, mtime, ext) = self.doc_meta(&doc);
            let is_paged_pdf =
                ext.eq_ignore_ascii_case("pdf") && kind != "image" && !content.is_empty();

            let matchers = extract_content_matchers(query_str).unwrap_or_default();
            let (best_anchor, merged_ranges) = if !content.is_empty() && !matchers.is_empty() {
                locate_best_anchor_and_ranges(content, &matchers)
            } else {
                (None, Vec::new())
            };

            let (snippet, highlighted) = if let Some(anchor) = best_anchor
                && !merged_ranges.is_empty()
            {
                snippet_around_anchor(
                    content,
                    anchor,
                    &merged_ranges,
                    is_paged_pdf,
                    PREVIEW_MAX_CHARS,
                )
            } else {
                match typeahead_prefix.as_deref() {
                    Some(prefix) => snippet_for_typeahead_prefix(
                        &snippet_gen,
                        content,
                        prefix,
                        PREVIEW_MAX_CHARS,
                    ),
                    None => snippet_with_fallback(&snippet_gen, content, PREVIEW_MAX_CHARS),
                }
            };
            return Ok(Some(PreviewHit {
                snippet,
                highlighted,
                size,
                mtime,
                ext,
            }));
        }

        // 查询词和该文档实际不匹配：退回纯路径匹配，给文档开头一段没有高亮的预览。
        let fallback = searcher.search(&path_query, &TopDocs::with_limit(1).order_by_score())?;
        let Some((_, addr)) = fallback.into_iter().next() else {
            return Ok(None);
        };
        let doc: TantivyDocument = searcher.doc(addr)?;
        let content = doc
            .get_first(self.fields.content)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let window: String = content.chars().take(PREVIEW_MAX_CHARS).collect();
        let (size, mtime, ext) = self.doc_meta(&doc);
        Ok(Some(PreviewHit {
            snippet: window,
            highlighted: vec![],
            size,
            mtime,
            ext,
        }))
    }

    /// 按路径提取同文件内多处命中的预览上下文窗口（至多 `max_windows` 个，最少保底 1 个），
    /// 并精确计算每个窗口对应的 1-based 源码行号或 PDF 页码。
    ///
    /// - 邻近命中会自动聚类进同一个不重叠上下文窗口（每窗约 1200 字符，硬上限 2400 字符）；
    /// - 多词查询自动按“窗口内覆盖的不同查询词数降序、最稀有查询词频次升序、原文位置升序”优选窗口，
    ///   防止首词高频词（如 `"fn"`）占满全部预览窗；
    /// - PDF 文档（含无 `\x0C` 的单页 PDF）统一返回 1-based `page`，且每个窗口严格在当前页末尾 `\x0C`
    ///   处截断（含最后一个命中窗口），杜绝跨页串文与 `char_offset` 偏移漂移；
    /// - `path` 不在索引中或命中敏感路径防火墙时返回 `Ok(None)`。
    pub fn preview_windows(
        &self,
        path: &str,
        query_str: &str,
        max_windows: usize,
    ) -> Result<Option<PreviewDetail>> {
        if query_str.len() > MAX_QUERY_BYTES {
            bail!(tr!(
                "查询串过长（{} 字节，上限 {} 字节）",
                query_str.len(),
                MAX_QUERY_BYTES
            ));
        }
        let searcher = self.reader.searcher();
        let Some((_, addr)) = self.resolve_indexed_path(&searcher, path)? else {
            return Ok(None);
        };

        let doc: TantivyDocument = searcher.doc(addr)?;
        let content = doc
            .get_first(self.fields.content)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let kind = doc
            .get_first(self.fields.kind)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let (size, mtime, ext) = self.doc_meta(&doc);

        let window_cap = max_windows.max(1);
        let total_chars = content.chars().count();
        let ext_lower = ext.to_ascii_lowercase();
        let is_paged_pdf = ext_lower == "pdf" && kind != "image" && !content.is_empty();

        let matchers = extract_content_matchers(query_str)?;
        let tagged = collect_tagged_content_matches(content, &matchers);
        let all_matches = normalize_ranges(tagged.iter().map(|(r, _)| r.clone()).collect());
        let match_count = all_matches.len();

        if all_matches.is_empty() {
            let mut win_end = step_forward_chars(content, 0, PREVIEW_WINDOW_CHARS);
            if is_paged_pdf && let Some(ff) = content[..win_end].find('\x0C') {
                win_end = ff;
            }
            let (line, page) = location_at_offset(content, &ext_lower, kind, is_paged_pdf, 0);
            let (snippet, _) = strip_form_feeds_and_adjust_ranges(&content[..win_end], Vec::new());
            return Ok(Some(PreviewDetail {
                windows: vec![PreviewWindow {
                    snippet,
                    highlighted: Vec::new(),
                    char_offset: 0,
                    line,
                    page,
                }],
                match_count: 0,
                total_chars,
                size,
                mtime,
                ext,
            }));
        }

        let num_matchers = matchers.len().max(1);
        let mut doc_freq = vec![0usize; num_matchers];
        for &(_, mid) in &tagged {
            if mid < num_matchers {
                doc_freq[mid] += 1;
            }
        }

        struct CandidateWin {
            win_start: usize,
            win_end: usize,
            match_idx_range: Range<usize>,
            char_offset: usize,
            anchor_byte: usize,
            distinct_matchers: usize,
            min_doc_freq: usize,
        }

        let mut candidates: Vec<CandidateWin> = Vec::new();
        let mut idx = 0usize;
        let mut tagged_cursor = 0usize;
        let mut prev_win_end = 0usize;
        let mut char_cursor_byte = 0usize;
        let mut char_cursor_count = 0usize;

        while idx < all_matches.len() {
            let first = &all_matches[idx];
            if first.start < prev_win_end && first.end <= prev_win_end {
                idx += 1;
                continue;
            }
            let effective_first_start = first.start.max(prev_win_end);
            let raw_start =
                step_back_chars(content, effective_first_start, PREVIEW_WINDOW_LEAD_CHARS)
                    .max(prev_win_end)
                    .min(effective_first_start);
            let win_start = if is_paged_pdf
                && let Some(rel_ff) = content[raw_start..effective_first_start].rfind('\x0C')
            {
                let mut page_start = raw_start + rel_ff + 1;
                while page_start < effective_first_start
                    && matches!(content.as_bytes()[page_start], b'\n' | b'\r')
                {
                    page_start += 1;
                }
                page_start
            } else {
                snap_window_start_to_line(content, raw_start, effective_first_start)
            };

            char_cursor_count += content[char_cursor_byte..win_start].chars().count();
            char_cursor_byte = win_start;
            let char_offset = char_cursor_count;

            // 单窗口硬上限（2400 字符）+ PDF 当前页末尾 `\x0C` 硬边界（含最后一个命中窗口！）。
            let mut hard_cap_end =
                step_forward_chars(content, win_start, MAX_SINGLE_PREVIEW_WINDOW_CHARS);
            if is_paged_pdf && let Some(rel_ff) = content[win_start..hard_cap_end].find('\x0C') {
                hard_cap_end = win_start + rel_ff;
            }
            if hard_cap_end <= win_start {
                hard_cap_end = step_forward_chars(content, win_start, 1);
            }

            let target_end = step_forward_chars(content, win_start, PREVIEW_WINDOW_CHARS);
            let mut win_end = target_end
                .max(first.end.min(hard_cap_end))
                .min(hard_cap_end);

            let mut end_idx = idx + 1;
            while end_idx < all_matches.len() {
                let candidate = &all_matches[end_idx];
                if candidate.start >= hard_cap_end {
                    break;
                }
                if candidate.end <= win_end {
                    end_idx += 1;
                } else {
                    let prev_clamped_end = all_matches[end_idx - 1].end.min(hard_cap_end);
                    win_end = win_end
                        .min(candidate.start)
                        .max(prev_clamped_end)
                        .min(hard_cap_end);
                    break;
                }
            }
            win_end = win_end.min(hard_cap_end);

            // 统计该窗口内命中的不同查询词数量、最稀有词频与最优定位锚点。
            while tagged_cursor < tagged.len() && tagged[tagged_cursor].0.end <= win_start {
                tagged_cursor += 1;
            }
            let win_tagged_start = tagged_cursor;
            let mut win_tagged_end = win_tagged_start;
            while win_tagged_end < tagged.len() && tagged[win_tagged_end].0.start < win_end {
                win_tagged_end += 1;
            }
            let win_tagged = &tagged[win_tagged_start..win_tagged_end];
            let mut seen_mask: Vec<bool> = vec![false; num_matchers];
            let mut distinct_matchers = 0usize;
            let mut min_doc_freq = usize::MAX;
            for &(_, mid) in win_tagged {
                if mid < num_matchers && !seen_mask[mid] {
                    seen_mask[mid] = true;
                    distinct_matchers += 1;
                    min_doc_freq = min_doc_freq.min(doc_freq[mid]);
                }
            }
            if distinct_matchers == 0 {
                distinct_matchers = 1;
                min_doc_freq = 1;
            }
            let anchor_byte = select_best_anchor_in_slice(win_tagged, &doc_freq, num_matchers)
                .map(|pos| pos.clamp(win_start, win_end))
                .unwrap_or(effective_first_start);

            candidates.push(CandidateWin {
                win_start,
                win_end,
                match_idx_range: idx..end_idx,
                char_offset,
                anchor_byte,
                distinct_matchers,
                min_doc_freq,
            });

            prev_win_end = win_end;
            // 若单个超长合并命中区间 `first.end > win_end` 被硬上限截断，向前推进避免死循环。
            idx = end_idx;
        }

        if num_matchers >= 2 && candidates.len() > 1 {
            candidates.sort_by(|a, b| {
                b.distinct_matchers
                    .cmp(&a.distinct_matchers)
                    .then_with(|| a.min_doc_freq.cmp(&b.min_doc_freq))
                    .then_with(|| a.win_start.cmp(&b.win_start))
            });
        }
        candidates.truncate(window_cap);

        let mut windows = Vec::with_capacity(candidates.len());
        for cand in candidates {
            let (line, page) =
                location_at_offset(content, &ext_lower, kind, is_paged_pdf, cand.anchor_byte);
            let rel_ranges: Vec<Range<usize>> = all_matches[cand.match_idx_range]
                .iter()
                .filter_map(|r| {
                    let s = r.start.clamp(cand.win_start, cand.win_end) - cand.win_start;
                    let e = r.end.clamp(cand.win_start, cand.win_end) - cand.win_start;
                    (s < e).then_some(s..e)
                })
                .collect();
            let (snippet, highlighted) = strip_form_feeds_and_adjust_ranges(
                &content[cand.win_start..cand.win_end],
                rel_ranges,
            );
            windows.push(PreviewWindow {
                snippet,
                highlighted,
                char_offset: cand.char_offset,
                line,
                page,
            });
        }

        Ok(Some(PreviewDetail {
            windows,
            match_count,
            total_chars,
            size,
            mtime,
            ext,
        }))
    }

    /// 从命中文档里取 (size, mtime, ext) 三元组，preview() 的两条分支共用。
    fn doc_meta(&self, doc: &TantivyDocument) -> (u64, i64, String) {
        let size = doc
            .get_first(self.fields.size)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let mtime = doc
            .get_first(self.fields.mtime)
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let ext = doc
            .get_first(self.fields.ext)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        (size, mtime, ext)
    }
}

/// 把 tantivy SnippetGenerator 吐出的命中区间整理成有序且互不重叠的序列。
///
/// jieba 分词器会产出重叠 token（比如"分布式"同时切出"分布"和"分布式"），
/// SnippetGenerator 按 token 逐个给区间，顺序和是否重叠都不保证。
/// 这里按起点排序，再把重叠或相邻（下一个的 start <= 当前的 end）的区间合并，
/// 让调用方可以假设区间有序不重叠、按顺序切片渲染。
///
/// 对外暴露：dowse-app 的文件名高亮（highlight.rs）自己算出的匹配区间也要走
/// 同一套归并，两处共用这一份而不是各留一份。
pub fn normalize_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| r.start);

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => {
                if r.end > last.end {
                    last.end = r.end;
                }
            }
            _ => merged.push(r),
        }
    }
    merged
}

/// 把 content 截到不超过 `SNIPPET_SCAN_MAX_BYTES` 字节的安全前缀，边界落在字符边界上，
/// 保证截出来的 `&str` 本身合法（不会切在 UTF-8 多字节字符中间导致 panic）。
fn truncate_scan_window(content: &str) -> &str {
    if content.len() <= SNIPPET_SCAN_MAX_BYTES {
        return content;
    }
    let mut end = SNIPPET_SCAN_MAX_BYTES;
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    &content[..end]
}

fn is_remote_unc_path(raw: &str) -> bool {
    let t = raw.trim();
    let bytes = t.as_bytes();
    if bytes.len() < 2 || !matches!(bytes[0], b'\\' | b'/') || !matches!(bytes[1], b'\\' | b'/') {
        return false;
    }
    if let Some(after) = t.strip_prefix(r"\\?\").or_else(|| t.strip_prefix("//?/")) {
        let ab = after.as_bytes();
        if ab.len() >= 2
            && ab[0].is_ascii_alphabetic()
            && ab[1] == b':'
            && (ab.len() == 2 || matches!(ab[2], b'\\' | b'/'))
        {
            return false;
        }
    }
    true
}

fn lexical_unc_under_registered_roots(candidate: &Path, roots: &[PathBuf]) -> bool {
    let cand_key = crate::meta::normalize_path_key(candidate);
    roots.iter().any(|root| {
        let root_key = crate::meta::normalize_path_key(root);
        if cand_key == root_key {
            return true;
        }
        let prefix = root_key.trim_end_matches('\\');
        !prefix.is_empty()
            && cand_key.len() > prefix.len()
            && cand_key.starts_with(prefix)
            && cand_key.as_bytes()[prefix.len()] == b'\\'
    })
}

/// 在 UTF-8 字符边界上查找用户仍在输入的前缀：中文按原字面子串匹配，非 CJK 字母数字前缀
/// 强制校验词首边界（前一个字符不能是非 CJK 字母数字，避免搜 `"fn cat"` 误高亮 `"// s«cat»ter"`）。
fn literal_prefix_ranges(text: &str, prefix: &str) -> Vec<Range<usize>> {
    if prefix.is_empty() || prefix.len() > text.len() {
        return Vec::new();
    }
    let require_word_start = prefix
        .chars()
        .next()
        .is_some_and(|ch| is_word_char(ch) && !crate::tokenizer::is_cjk(ch));

    let mut out = Vec::new();
    let mut prev_is_word_char = false;
    for (start, ch) in text.char_indices() {
        if (!require_word_start || !prev_is_word_char)
            && let Some(end) = match_word_prefix_bytes(&text[start..], prefix)
        {
            out.push(start..(start + end));
        }
        prev_is_word_char = (is_word_char(ch) && !crate::tokenizer::is_cjk(ch))
            || (prev_is_word_char && is_combining_accent(ch));
    }
    out
}

/// 围绕已选定的最优定位锚点 `anchor`（支持 `>= 128 KB` 位置）截取不超过 `max_chars` 字符的摘要窗口，
/// 并一次性套入查询中所有正向词项的命中区间（含多词共现高亮与 PDF 页边界 `\x0C` 隔离）。
fn snippet_around_anchor(
    content: &str,
    anchor: usize,
    merged_ranges: &[Range<usize>],
    is_paged_pdf: bool,
    max_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let clamped_anchor = anchor.min(content.len());
    let raw_start = step_back_chars(content, clamped_anchor, max_chars / 3).min(clamped_anchor);
    let win_start = if is_paged_pdf
        && let Some(rel_ff) = content[raw_start..clamped_anchor].rfind('\x0C')
    {
        let mut page_start = raw_start + rel_ff + 1;
        while page_start < clamped_anchor && matches!(content.as_bytes()[page_start], b'\n' | b'\r')
        {
            page_start += 1;
        }
        page_start
    } else {
        raw_start
    };

    let hard_cap = max_chars.clamp(1, MAX_SINGLE_PREVIEW_WINDOW_CHARS);
    let mut win_end = step_forward_chars(content, win_start, hard_cap);
    if is_paged_pdf && let Some(rel_ff) = content[win_start..win_end].find('\x0C') {
        win_end = win_start + rel_ff;
    }

    let first_idx = merged_ranges.partition_point(|r| r.end <= win_start);
    let mut rel_ranges = Vec::new();
    for r in &merged_ranges[first_idx..] {
        if r.start >= win_end {
            break;
        }
        let s = r.start.max(win_start) - win_start;
        let e = r.end.min(win_end) - win_start;
        if s < e {
            rel_ranges.push(s..e);
        }
    }

    strip_form_feeds_and_adjust_ranges(&content[win_start..win_end], rel_ranges)
}

fn cap_fragment_and_ranges(
    fragment: &str,
    ranges: Vec<Range<usize>>,
    hard_cap_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let normalized = normalize_ranges(ranges);
    if fragment.chars().count() <= hard_cap_chars {
        return strip_form_feeds_and_adjust_ranges(fragment, normalized);
    }
    let anchor = normalized
        .first()
        .map_or(0, |r| r.start.min(fragment.len()));
    let win_start = step_back_chars(fragment, anchor, hard_cap_chars / 3).min(anchor);
    let win_end = step_forward_chars(fragment, win_start, hard_cap_chars);
    let rel: Vec<Range<usize>> = normalized
        .into_iter()
        .filter_map(|r| {
            if r.end <= win_start || r.start >= win_end {
                return None;
            }
            let s = r.start.max(win_start) - win_start;
            let e = r.end.min(win_end) - win_start;
            (s < e).then_some(s..e)
        })
        .collect();
    strip_form_feeds_and_adjust_ranges(&fragment[win_start..win_end], rel)
}

fn snippet_for_typeahead_prefix(
    snippet_gen: &SnippetGenerator,
    content: &str,
    prefix: &str,
    max_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let scan_window = truncate_scan_window(content);
    let Some(first) = literal_prefix_ranges(scan_window, prefix)
        .into_iter()
        .next()
    else {
        return snippet_with_fallback(snippet_gen, content, max_chars);
    };

    let hit_char = scan_window[..first.start].chars().count();
    let start_char = hit_char.saturating_sub(max_chars / 3);
    let start_byte = scan_window
        .char_indices()
        .nth(start_char)
        .map_or(scan_window.len(), |(index, _)| index);
    let fragment: String = scan_window[start_byte..].chars().take(max_chars).collect();
    let highlighted = normalize_ranges(literal_prefix_ranges(&fragment, prefix));
    strip_form_feeds_and_adjust_ranges(&fragment, highlighted)
}

/// 在截断后的扫描窗口内生成摘要；若窗口内无命中区间则退回文档开头无高亮摘录，
/// 并强制施加单条摘要硬字符上限（`MAX_SNIPPET_HARD_CHARS = 600`，或 `preview` 的 `fallback_chars`），
/// 防止无空白超长行穿透 `SnippetGenerator` 返回上百 KB 字符串。
fn snippet_with_fallback(
    snippet_gen: &SnippetGenerator,
    content: &str,
    fallback_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let hard_cap = fallback_chars.clamp(MAX_SNIPPET_HARD_CHARS, MAX_SINGLE_PREVIEW_WINDOW_CHARS);
    let scan_window = truncate_scan_window(content);
    let snippet = snippet_gen.snippet(scan_window);
    if !snippet.highlighted().is_empty() {
        return cap_fragment_and_ranges(
            snippet.fragment(),
            snippet.highlighted().to_vec(),
            hard_cap,
        );
    }

    let head_limit = fallback_chars.min(hard_cap);
    let head: String = content
        .chars()
        .filter(|&ch| ch != '\x0C')
        .take(head_limit)
        .collect();
    (head, Vec::new())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixRoot {
    Drive(char),
    Unc,
    PosixRoot,
    Relative,
}

fn parse_prefix_root_and_components(raw: &str) -> Result<(PrefixRoot, Vec<&str>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!(crate::i18n::tr_str("path_prefix 不能为空"));
    }

    let (root, rest) = if let Some(after_verbatim) = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
    {
        if after_verbatim.len() >= 4
            && after_verbatim.is_char_boundary(4)
            && (after_verbatim[..4].eq_ignore_ascii_case("UNC\\")
                || after_verbatim[..4].eq_ignore_ascii_case("UNC/"))
        {
            (PrefixRoot::Unc, &after_verbatim[4..])
        } else if after_verbatim.len() >= 2
            && after_verbatim.as_bytes()[0].is_ascii_alphabetic()
            && after_verbatim.as_bytes()[1] == b':'
        {
            (
                PrefixRoot::Drive(after_verbatim.as_bytes()[0] as char),
                &after_verbatim[2..],
            )
        } else {
            (PrefixRoot::Relative, after_verbatim)
        }
    } else if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        (
            PrefixRoot::Drive(trimmed.as_bytes()[0] as char),
            &trimmed[2..],
        )
    } else if let Some(after_unc) = trimmed
        .strip_prefix(r"\\")
        .or_else(|| trimmed.strip_prefix("//"))
    {
        (PrefixRoot::Unc, after_unc)
    } else if let Some(after_root) = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix('\\'))
    {
        (PrefixRoot::PosixRoot, after_root)
    } else {
        (PrefixRoot::Relative, trimmed)
    };

    let mut components: Vec<&str> = Vec::new();
    for seg in rest.split(['\\', '/']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let min_keep = match root {
                PrefixRoot::Unc => 2,
                _ => 0,
            };
            if components.len() > min_keep {
                components.pop();
            }
            continue;
        }
        components.push(seg);
    }

    if root == PrefixRoot::Unc && components.len() < 2 {
        bail!(crate::i18n::tr_str(
            "UNC path_prefix 至少需要包含服务器与共享名，例如 \\\\server\\share"
        ));
    }
    if root == PrefixRoot::Relative && components.is_empty() {
        bail!(crate::i18n::tr_str(
            "path_prefix 不能为空或仅含当前目录符号"
        ));
    }
    Ok((root, components))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathRegexMode {
    /// 仅匹配严格后代（`[\\/].+`），供 `path_prefix` 搜索过滤使用。
    StrictDescendants,
    /// 仅匹配路径自身（无后缀），供 `delete_exact` 消除 Windows 单文件改大小写/`\\?\` 幽灵记录。
    ExactSelf,
    /// 同时匹配路径自身与其严格后代（`(?:[\\/].+)?`），供 `delete_tree`、`count_under` 与 `snapshot_indexed` 复用。
    SelfOrDescendants,
}

fn compile_path_regex_pattern(raw: &str, mode: PathRegexMode) -> Result<String> {
    let (root, components) = parse_prefix_root_and_components(raw)?;
    let mut pattern = String::with_capacity(raw.len() * 4 + 32);
    let push_tail = |pat: &mut String, empty_comps: bool| match mode {
        PathRegexMode::StrictDescendants => pat.push_str(r"[\\/].+"),
        PathRegexMode::ExactSelf => {
            if empty_comps {
                pat.push_str(r"[\\/]?");
            }
        }
        PathRegexMode::SelfOrDescendants => {
            if empty_comps {
                pat.push_str(r"(?:[\\/].*)?");
            } else {
                pat.push_str(r"(?:[\\/].+)?");
            }
        }
    };

    match root {
        PrefixRoot::Drive(drive) => {
            pattern.push_str(r"(?:\\\\\?\\)?[");
            pattern.push(drive.to_ascii_lowercase());
            pattern.push(drive.to_ascii_uppercase());
            pattern.push_str("]:");
            for comp in &components {
                pattern.push_str(r"[\\/]");
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            push_tail(&mut pattern, components.is_empty());
        }
        PrefixRoot::Unc => {
            pattern.push_str(r"(?:\\\\\?\\[uU][nN][cC]\\|\\\\|//)");
            for (idx, comp) in components.iter().enumerate() {
                if idx > 0 {
                    pattern.push_str(r"[\\/]");
                }
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            push_tail(&mut pattern, false);
        }
        PrefixRoot::PosixRoot => {
            for comp in &components {
                pattern.push_str(r"[\\/]");
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            push_tail(&mut pattern, components.is_empty());
        }
        PrefixRoot::Relative => {
            if mode == PathRegexMode::StrictDescendants {
                pattern.push_str(r"(?:.*[\\/])?");
            }
            for (idx, comp) in components.iter().enumerate() {
                if idx > 0 {
                    pattern.push_str(r"[\\/]");
                }
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            if mode == PathRegexMode::StrictDescendants {
                pattern.push_str(r"(?:[\\/].+)?");
            } else {
                push_tail(&mut pattern, false);
            }
        }
    }
    Ok(pattern)
}

/// 把用户传入的目录前缀编译为 `fields.path`（STRING）上的锚定正则表达式：
/// 兼容可选 `\\?\` / `\\?\UNC\` 前缀、正反斜杠混写与大小写不敏感，并强制末尾带 `[\\/].+`
/// 分隔符边界，防止 `D:\docs` 误命中同级兄弟目录 `D:\docs中文` 或 `D:\docs2`。
fn path_prefix_regex_pattern(raw: &str) -> Result<String> {
    compile_path_regex_pattern(raw, PathRegexMode::StrictDescendants)
}

#[cfg(test)]
pub(crate) fn path_regex_pattern(raw: &str, tree: bool) -> Result<String> {
    let mode = if tree {
        PathRegexMode::SelfOrDescendants
    } else {
        PathRegexMode::ExactSelf
    };
    compile_path_regex_pattern(raw, mode)
}

/// 构造单文件精确主键匹配查询（Windows 常见路径走零 regex `PathMatcher`，其余退回字面 `TermQuery` ∪ `RegexQuery`）。
pub(crate) fn build_path_exact_query(path_field: Field, target: &Path) -> Box<dyn Query> {
    let raw = target.to_string_lossy();
    // 普通路径及字面含 `~` 但无需展开的路径都走不占内存的写法；正则只留给盘根和相对路径。
    #[cfg(windows)]
    {
        let own = crate::path_match::path_query(path_field, target);
        if !raw.contains('~') {
            if let Some(query) = own {
                return query;
            }
        } else if let Some(own) = own {
            let norm = crate::meta::best_effort_normalize(target);
            if crate::meta::lexical_same_path(target, &norm) {
                return own;
            }
            if let Some(long) = crate::path_match::path_query(path_field, &norm) {
                return Box::new(BooleanQuery::new(vec![
                    (Occur::Should, own),
                    (Occur::Should, long),
                ]));
            }
        }
    }
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(
        Occur::Should,
        Box::new(TermQuery::new(
            Term::from_field_text(path_field, &raw),
            IndexRecordOption::Basic,
        )),
    )];

    #[cfg(windows)]
    {
        let mut seen_patterns = Vec::with_capacity(2);
        if let Ok(pat) = compile_path_regex_pattern(&raw, PathRegexMode::ExactSelf)
            && let Ok(rq) = RegexQuery::from_pattern(&pat, path_field)
        {
            seen_patterns.push(pat);
            clauses.push((Occur::Should, Box::new(rq)));
        }
        if raw.contains('~') {
            let norm = crate::meta::best_effort_normalize(target);
            let norm_str = norm.to_string_lossy();
            if let Ok(pat) = compile_path_regex_pattern(&norm_str, PathRegexMode::ExactSelf)
                && !seen_patterns.contains(&pat)
                && let Ok(rq) = RegexQuery::from_pattern(&pat, path_field)
            {
                clauses.push((Occur::Should, Box::new(rq)));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let disp = crate::display_path(&raw);
        if disp != raw.as_ref() {
            clauses.push((
                Occur::Should,
                Box::new(TermQuery::new(
                    Term::from_field_text(path_field, &disp),
                    IndexRecordOption::Basic,
                )),
            ));
        }
    }

    if clauses.len() == 1 {
        clauses.pop().expect("len == 1").1
    } else {
        Box::new(BooleanQuery::new(clauses))
    }
}

/// 构造路径自身或其严格目录子树匹配查询（原字面 `TermQuery + RangeQuery` ∪ Windows 大小写/`\\?\`
/// 无关且强制带 `[\\/].+` 边界的 `RegexQuery`），供 `delete_tree`、`count_under` 与 `reconcile::snapshot_indexed` 共用。
pub(crate) fn build_path_tree_query(path_field: Field, root: &Path) -> Box<dyn Query> {
    // 同 `build_path_exact_query`：删除条件要在内存里留到提交，能不编译正则就不编译；
    // 规范化后与原路径等价时只返回单条 `PathQuery`，避免对每个段重复扫两遍 FST。
    #[cfg(windows)]
    {
        if let Some(own) = crate::path_match::tree_query(path_field, root) {
            let norm = crate::meta::best_effort_normalize(root);
            if crate::meta::lexical_same_path(root, &norm) {
                return own;
            }
            if let Some(real) = crate::path_match::tree_query(path_field, &norm) {
                return Box::new(BooleanQuery::new(vec![
                    (Occur::Should, own),
                    (Occur::Should, real),
                ]));
            }
        }
    }
    let exact = root.to_string_lossy().into_owned();
    let mut prefix = exact.clone();
    if !prefix.ends_with(std::path::MAIN_SEPARATOR) {
        prefix.push(std::path::MAIN_SEPARATOR);
    }
    let upper = format!("{prefix}\u{10FFFF}");

    let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![
        (
            Occur::Should,
            Box::new(TermQuery::new(
                Term::from_field_text(path_field, &exact),
                IndexRecordOption::Basic,
            )),
        ),
        (
            Occur::Should,
            Box::new(RangeQuery::new(
                Bound::Included(Term::from_field_text(path_field, &prefix)),
                Bound::Excluded(Term::from_field_text(path_field, &upper)),
            )),
        ),
    ];

    #[cfg(windows)]
    {
        let mut seen_patterns = Vec::with_capacity(2);
        if let Ok(pat) = compile_path_regex_pattern(&exact, PathRegexMode::SelfOrDescendants)
            && let Ok(rq) = RegexQuery::from_pattern(&pat, path_field)
        {
            seen_patterns.push(pat);
            clauses.push((Occur::Should, Box::new(rq)));
        }
        let norm = crate::meta::best_effort_normalize(root);
        let norm_str = norm.to_string_lossy();
        if let Ok(pat) = compile_path_regex_pattern(&norm_str, PathRegexMode::SelfOrDescendants)
            && !seen_patterns.contains(&pat)
            && let Ok(rq) = RegexQuery::from_pattern(&pat, path_field)
        {
            clauses.push((Occur::Should, Box::new(rq)));
        }
    }

    Box::new(BooleanQuery::new(clauses))
}

fn push_case_insensitive_regex_literal(text: &str, out: &mut String) {
    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            out.push('[');
            out.push(ch.to_ascii_lowercase());
            out.push(ch.to_ascii_uppercase());
            out.push(']');
        } else if matches!(
            ch,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '|'
                | '['
                | ']'
                | '{'
                | '}'
                | '^'
                | '$'
                | '#'
                | '&'
                | '-'
                | '~'
        ) {
            out.push('\\');
            out.push(ch);
        } else {
            let mut lo_iter = ch.to_lowercase();
            let mut hi_iter = ch.to_uppercase();
            if let (Some(lo), None, Some(hi), None) = (
                lo_iter.next(),
                lo_iter.next(),
                hi_iter.next(),
                hi_iter.next(),
            ) && lo != hi
            {
                out.push('[');
                out.push(lo);
                out.push(hi);
                out.push(']');
            } else {
                out.push(ch);
            }
        }
    }
}

/// 同 [`push_case_insensitive_regex_literal`]，另让 `/` 与 `\` 互通。
fn push_path_regex_literal(text: &str, out: &mut String) {
    for ch in text.chars() {
        if matches!(ch, '/' | '\\') {
            out.push_str(r"[\\/]");
        } else {
            push_case_insensitive_regex_literal(ch.encode_utf8(&mut [0u8; 4]), out);
        }
    }
}

/// 同 [`push_path_regex_literal`]，另对拉丁/希腊变音符号不敏感。`fields.path` 存的是未归一的原文，只能在正则里把每个字母展开成全部等价写法
/// （`e` → `[eEéÉ…]` + 可选 NFD 符号，`oe` → 两个字母或 `œ`）。
fn push_accent_insensitive_regex_literal(text: &str, out: &mut String) {
    const MARKS: &str = "[\u{300}-\u{362}]*";
    let push_class = |letters: &str, out: &mut String| {
        out.push('[');
        out.push_str(letters);
        out.push(']');
        out.push_str(MARKS);
    };
    let folded = fold_for_search(text);
    let chars: Vec<char> = folded.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let mut utf8 = [0u8; 4];
        let single = chars[i].encode_utf8(&mut utf8);
        if chars[i] == '/' || chars[i] == '\\' {
            out.push_str(r"[\\/]");
        } else if let Some(letters) = letters_folding_to(single) {
            let next = chars.get(i + 1).copied();
            if let Some(next) = next
                && let Some(ligatures) = letters_folding_to(&String::from_iter([chars[i], next]))
                && let Some(second) = letters_folding_to(next.encode_utf8(&mut [0u8; 4]))
            {
                out.push_str("(?:");
                push_class(letters, out);
                push_class(second, out);
                out.push('|');
                push_class(ligatures, out);
                out.push(')');
                i += 1;
            } else {
                push_class(letters, out);
            }
        } else {
            push_case_insensitive_regex_literal(single, out);
        }
        i += 1;
    }
}

/// 正文高亮匹配单元：覆盖输入即搜（CJK 连续子串 / 词首前缀）与结构化分词（单 token / 带位置格点偏移的相邻短语）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ContentMatcher {
    CjkSubstring(String),
    WordPrefix(String),
    ExactToken(String),
    TokenPhrase(Vec<(usize, String)>),
}

fn tokenize_query_terms(text: &str) -> Vec<String> {
    let mut tokenizer = crate::tokenizer::MixedTokenizer::folded();
    let mut stream = tokenizer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

fn push_unique_matcher(matcher: ContentMatcher, out: &mut Vec<ContentMatcher>) {
    // 正文按归一写法比较，见 `collect_tagged_content_matches`。
    let matcher = match matcher {
        ContentMatcher::WordPrefix(word) => ContentMatcher::WordPrefix(fold_for_search(&word)),
        ContentMatcher::ExactToken(word) => ContentMatcher::ExactToken(fold_for_search(&word)),
        other => other,
    };
    if !out.contains(&matcher) {
        out.push(matcher);
    }
}

fn push_phrase_or_token_matcher(text: &str, out: &mut Vec<ContentMatcher>) {
    let mut tokenizer = crate::tokenizer::MixedTokenizer::folded();
    let mut stream = tokenizer.token_stream(text);
    let mut pos_terms: Vec<(usize, String)> = Vec::new();
    while stream.advance() {
        let tok = stream.token();
        pos_terms.push((tok.position, tok.text.clone()));
    }
    if pos_terms.len() == 1 {
        push_unique_matcher(
            ContentMatcher::ExactToken(pos_terms.pop().expect("len == 1").1),
            out,
        );
    } else if pos_terms.len() >= 2 {
        let base = pos_terms.iter().map(|(p, _)| *p).min().unwrap_or(0);
        let normalized: Vec<(usize, String)> =
            pos_terms.into_iter().map(|(p, t)| (p - base, t)).collect();
        push_unique_matcher(ContentMatcher::TokenPhrase(normalized), out);
    }
}

/// 解析自由文本片段（带引号短语、通配符、代码符号 `::` / IPv6 / Redis key 或普通词组），只提取正向正文匹配项。
fn push_freeform_matchers(raw: &str, out: &mut Vec<ContentMatcher>) {
    let chars: Vec<(usize, char)> = raw.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && (chars[i].1.is_whitespace() || matches!(chars[i].1, ',' | '，')) {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i].1 == '"' {
            let start_byte = chars[i].0 + 1;
            if let Some(rel_close) = raw[start_byte..].find('"') {
                let end_byte = start_byte + rel_close;
                push_phrase_or_token_matcher(&raw[start_byte..end_byte], out);
                while i < chars.len() && chars[i].0 <= end_byte {
                    i += 1;
                }
                continue;
            }
            // 未闭合孤立引号：跳过引号本体，后续按普通字面词提取。
            i += 1;
            continue;
        }

        let start_byte = chars[i].0;
        let mut end_byte = raw.len();
        while i < chars.len() {
            if chars[i].1.is_whitespace() || matches!(chars[i].1, ',' | '，') {
                end_byte = chars[i].0;
                break;
            }
            if chars[i].1 == '"' && raw[chars[i].0 + 1..].contains('"') {
                end_byte = chars[i].0;
                break;
            }
            i += 1;
        }
        let mut piece = raw[start_byte..end_byte]
            .trim_matches(|c| matches!(c, '(' | ')'))
            .trim_start_matches('+');
        if piece.is_empty() || query::as_dash_exclusion(piece).is_some() || piece == "OR" {
            continue;
        }
        if let Some((field, rest)) = piece.split_once(':')
            && !field.is_empty()
            && field.bytes().all(|b| b.is_ascii_alphabetic())
        {
            if field.eq_ignore_ascii_case("content") || field.eq_ignore_ascii_case("text") {
                if rest.is_empty() {
                    piece = field;
                } else {
                    piece = rest.trim_matches('"');
                }
            } else if matches!(
                field.to_ascii_lowercase().as_str(),
                "path" | "ext" | "mtime" | "size"
            ) {
                if rest.is_empty() {
                    piece = field;
                } else {
                    // 仅真正的非正文过滤操作符（path:/ext:/mtime:/size:）跳过；
                    // 其余含 `:` 符号（如 `Searcher::open`、`billing:ledger`、`2605:52c0:2:872`、`kind:Deployment`）
                    // 保留两侧字面词进入 matchers。
                    continue;
                }
            }
        }
        if let Some(stem) = piece.strip_suffix('*') {
            let stem = stem.trim_end_matches('*');
            if !stem.is_empty() {
                for part in extract_parts_from_unquoted(stem) {
                    match part {
                        TypeaheadPart::Cjk(c) => {
                            push_unique_matcher(ContentMatcher::CjkSubstring(c.concat()), out)
                        }
                        TypeaheadPart::Word(w) => {
                            push_unique_matcher(ContentMatcher::WordPrefix(w), out)
                        }
                    }
                }
            }
            continue;
        }
        for part in extract_parts_from_unquoted(piece) {
            match part {
                TypeaheadPart::Cjk(c) => {
                    push_unique_matcher(ContentMatcher::CjkSubstring(c.concat()), out)
                }
                TypeaheadPart::Word(w) => {
                    if w.len() >= 3 {
                        push_unique_matcher(ContentMatcher::WordPrefix(w), out);
                    } else {
                        push_unique_matcher(ContentMatcher::ExactToken(w), out);
                    }
                }
            }
        }
    }
}

fn extract_content_matchers(query_str: &str) -> Result<Vec<ContentMatcher>> {
    if query_str.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed = query::parse(query_str)?;
    let mut matchers = Vec::new();

    if !parsed.has_operators {
        let normalized = query::normalize_tag_separators(query_str);
        if let Some(parts) = plain_typeahead_parts(&normalized) {
            let prefix_last = !normalized.chars().last().is_some_and(char::is_whitespace);
            let last = parts.len() - 1;
            let single_part = parts.len() == 1;
            for (idx, part) in parts.into_iter().enumerate() {
                match part {
                    TypeaheadPart::Cjk(chars) => {
                        push_unique_matcher(
                            ContentMatcher::CjkSubstring(chars.concat()),
                            &mut matchers,
                        );
                    }
                    TypeaheadPart::Word(word)
                        if (prefix_last && idx == last) || single_part || word.len() >= 3 =>
                    {
                        push_unique_matcher(ContentMatcher::WordPrefix(word), &mut matchers);
                    }
                    TypeaheadPart::Word(word) => {
                        push_unique_matcher(ContentMatcher::ExactToken(word), &mut matchers);
                    }
                }
            }
            return Ok(matchers);
        }
        push_freeform_matchers(&normalized, &mut matchers);
        return Ok(matchers);
    }

    for group in &parsed.groups {
        for term in &group.content {
            push_freeform_matchers(term, &mut matchers);
        }
        for text_term in &group.texts {
            if text_term.phrase {
                push_phrase_or_token_matcher(&text_term.operand, &mut matchers);
            } else {
                let parts = extract_parts_from_unquoted(&text_term.operand);
                if parts.iter().any(|p| matches!(p, TypeaheadPart::Cjk(_))) {
                    for part in parts {
                        match part {
                            TypeaheadPart::Cjk(chars) => {
                                push_unique_matcher(
                                    ContentMatcher::CjkSubstring(chars.concat()),
                                    &mut matchers,
                                );
                            }
                            TypeaheadPart::Word(word) => {
                                push_unique_matcher(
                                    ContentMatcher::ExactToken(word),
                                    &mut matchers,
                                );
                            }
                        }
                    }
                } else {
                    for term in tokenize_query_terms(&text_term.operand) {
                        push_unique_matcher(ContentMatcher::ExactToken(term), &mut matchers);
                    }
                }
            }
        }
    }

    Ok(matchers)
}

/// 若 `word_slice` 归一后（小写、去变音符号）以 `lower_prefix` 开头，返回该前缀在 `word_slice` 中占用的精确 UTF-8 字节数。
fn match_word_prefix_bytes(word_slice: &str, lower_prefix: &str) -> Option<usize> {
    if lower_prefix.is_empty() {
        return None;
    }
    if word_slice.is_ascii() && lower_prefix.is_ascii() {
        return (word_slice.len() >= lower_prefix.len()
            && word_slice[..lower_prefix.len()].eq_ignore_ascii_case(lower_prefix))
        .then_some(lower_prefix.len());
    }
    let mut expected = lower_prefix.chars().peekable();
    let mut end = 0usize;
    while end < word_slice.len() {
        let cluster = &word_slice[end..end + cluster_len(&word_slice[end..])];
        end += cluster.len();
        let mut matched = true;
        // 前缀可以在连字中间用完（`co` 命中 `cœur`）：此时整个连字一起高亮。
        fold_cluster(cluster, |fc| {
            matched &= expected.next().is_none_or(|exp| exp == fc)
        });
        if !matched {
            return None;
        }
        if expected.peek().is_none() {
            return Some(end);
        }
    }
    None
}

/// 在给定 `content` 上收集带 `matcher_id` 标记的所有 UTF-8 字节命中区间（按 `(start ASC, end DESC)` 排序）。
///
/// `TokenPhrase` 采用容量仅与最长短语跨度成正比的流式 `VecDeque<PosSlot>` 位置格点滑动窗口（$O(k)$ 内存），
/// 既不在 20 MB 文档上分配整篇 `Vec<Token>`，也不会被 Jieba `Search` 模式重叠复合词打断跨界短语匹配。
fn collect_tagged_content_matches(
    content: &str,
    matchers: &[ContentMatcher],
) -> Vec<(Range<usize>, usize)> {
    if content.is_empty() || matchers.is_empty() {
        return Vec::new();
    }

    type PhraseMatcher<'a> = (&'a [(usize, String)], usize, usize);
    let mut tagged: Vec<(Range<usize>, usize)> = Vec::new();
    let mut word_prefixes: Vec<(&str, usize)> = Vec::new();
    let mut exact_tokens: Vec<(&str, usize)> = Vec::new();
    let mut phrases: Vec<PhraseMatcher<'_>> = Vec::new();

    for (mid, m) in matchers.iter().enumerate() {
        match m {
            ContentMatcher::CjkSubstring(sub) if !sub.is_empty() => {
                for (start, matched) in content.match_indices(sub.as_str()) {
                    tagged.push((start..(start + matched.len()), mid));
                }
            }
            ContentMatcher::WordPrefix(prefix) if !prefix.is_empty() => {
                word_prefixes.push((prefix.as_str(), mid));
            }
            ContentMatcher::ExactToken(tok) if !tok.is_empty() => {
                exact_tokens.push((tok.as_str(), mid));
            }
            ContentMatcher::TokenPhrase(phrase) if !phrase.is_empty() => {
                let max_rel = phrase.iter().map(|(rel, _)| *rel).max().unwrap_or(0);
                phrases.push((phrase.as_slice(), max_rel + 1, mid));
            }
            _ => {}
        }
    }

    if !word_prefixes.is_empty() {
        let mut run_start: Option<usize> = None;
        for (offset, ch) in content.char_indices() {
            if is_word_char(ch) && !crate::tokenizer::is_cjk(ch) {
                run_start.get_or_insert(offset);
            } else if run_start.is_some() && is_combining_accent(ch) {
                // NFD 变音符号属于当前词。
            } else if let Some(w_start) = run_start.take() {
                let word = &content[w_start..offset];
                for &(prefix, mid) in &word_prefixes {
                    if let Some(len) = match_word_prefix_bytes(word, prefix) {
                        tagged.push((w_start..(w_start + len), mid));
                    }
                }
            }
        }
        if let Some(w_start) = run_start {
            let word = &content[w_start..];
            for &(prefix, mid) in &word_prefixes {
                if let Some(len) = match_word_prefix_bytes(word, prefix) {
                    tagged.push((w_start..(w_start + len), mid));
                }
            }
        }
    }

    if !exact_tokens.is_empty() || !phrases.is_empty() {
        let exact_set: HashSet<&str> = exact_tokens.iter().map(|(t, _)| *t).collect();
        let mut tokenizer = crate::tokenizer::MixedTokenizer::folded();
        let mut stream = tokenizer.token_stream(content);

        if phrases.is_empty() {
            while stream.advance() {
                let tok = stream.token();
                if exact_set.contains(tok.text.as_str()) {
                    for &(expected, mid) in &exact_tokens {
                        if tok.text == expected {
                            tagged.push((tok.offset_from..tok.offset_to, mid));
                        }
                    }
                }
            }
        } else {
            struct PosSlotItem {
                text: String,
                offset_from: usize,
                offset_to: usize,
            }
            struct PosSlot {
                pos: usize,
                items: Vec<PosSlotItem>,
            }

            let max_span = phrases.iter().map(|&(_, span, _)| span).max().unwrap_or(1);
            // 额外保留 32 个槽位的回看缓冲，容纳单次汉字词组内复合词回指起始位置。
            let keep_slots = max_span + 32;
            let mut deque: VecDeque<PosSlot> = VecDeque::with_capacity(keep_slots + 2);

            let eval_front = |dq: &VecDeque<PosSlot>,
                              phrases: &[PhraseMatcher<'_>],
                              out: &mut Vec<(Range<usize>, usize)>| {
                let Some(front) = dq.front() else {
                    return;
                };
                let base_pos = front.pos;
                for &(phrase, span, mid) in phrases {
                    if dq.len() < span {
                        continue;
                    }
                    let mut min_start = usize::MAX;
                    let mut max_end = 0usize;
                    let mut all_ok = true;
                    for (rel_pos, word) in phrase {
                        let Some(slot) = dq.get(*rel_pos) else {
                            all_ok = false;
                            break;
                        };
                        if slot.pos != base_pos + *rel_pos {
                            all_ok = false;
                            break;
                        }
                        if let Some(hit) = slot.items.iter().find(|it| it.text == *word) {
                            min_start = min_start.min(hit.offset_from);
                            max_end = max_end.max(hit.offset_to);
                        } else {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok && min_start < max_end {
                        out.push((min_start..max_end, mid));
                    }
                }
            };

            while stream.advance() {
                let tok = stream.token();
                if exact_set.contains(tok.text.as_str()) {
                    for &(expected, mid) in &exact_tokens {
                        if tok.text == expected {
                            tagged.push((tok.offset_from..tok.offset_to, mid));
                        }
                    }
                }

                if deque.is_empty() {
                    deque.push_back(PosSlot {
                        pos: tok.position,
                        items: vec![PosSlotItem {
                            text: tok.text.clone(),
                            offset_from: tok.offset_from,
                            offset_to: tok.offset_to,
                        }],
                    });
                } else {
                    let front_pos = deque.front().expect("non-empty").pos;
                    if tok.position >= front_pos {
                        let rel = tok.position - front_pos;
                        while deque.len() <= rel {
                            let next_p = deque.back().expect("non-empty").pos + 1;
                            deque.push_back(PosSlot {
                                pos: next_p,
                                items: Vec::new(),
                            });
                        }
                        deque[rel].items.push(PosSlotItem {
                            text: tok.text.clone(),
                            offset_from: tok.offset_from,
                            offset_to: tok.offset_to,
                        });
                    }
                }

                while deque.len() > keep_slots {
                    eval_front(&deque, &phrases, &mut tagged);
                    deque.pop_front();
                }
            }

            while !deque.is_empty() {
                eval_front(&deque, &phrases, &mut tagged);
                deque.pop_front();
            }
        }
    }

    tagged.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then_with(|| b.0.end.cmp(&a.0.end))
    });
    tagged
}

/// 在已按起点排序的命中切片上用双指针线性滑动窗口选出最优定位锚点：
/// 优先挑选邻域（`COOCCUR_RADIUS_BYTES`）内包含最多不同查询词共现的簇起点；
/// 若各处均无多词邻近共现，则优先锚定文档内出现频次最低的稀有查询词（如 `"fn preview_windows"` 中的 `"preview_windows"`）。
fn select_best_anchor_in_slice(
    tagged: &[(Range<usize>, usize)],
    doc_freq: &[usize],
    num_matchers: usize,
) -> Option<usize> {
    if tagged.is_empty() {
        return None;
    }
    if num_matchers <= 1 {
        return Some(tagged[0].0.start);
    }

    let mut counts = vec![0u32; num_matchers];
    let mut distinct = 0usize;
    let mut left = 0usize;
    let mut right = 0usize;
    let mut best_key: Option<(usize, std::cmp::Reverse<usize>, std::cmp::Reverse<usize>)> = None;
    let mut best_byte = tagged[0].0.start;

    for i in 0..tagged.len() {
        let cur_start = tagged[i].0.start;
        let cur_end = tagged[i].0.end;
        while right < tagged.len()
            && tagged[right].0.start <= cur_end.saturating_add(COOCCUR_RADIUS_BYTES)
        {
            let mid = tagged[right].1;
            if mid < num_matchers {
                if counts[mid] == 0 {
                    distinct += 1;
                }
                counts[mid] += 1;
            }
            right += 1;
        }
        while left < i && tagged[left].0.end.saturating_add(COOCCUR_RADIUS_BYTES) < cur_start {
            let mid = tagged[left].1;
            if mid < num_matchers {
                counts[mid] -= 1;
                if counts[mid] == 0 {
                    distinct -= 1;
                }
            }
            left += 1;
        }

        let mut min_freq_in_cluster = usize::MAX;
        for (mid, &cnt) in counts.iter().enumerate() {
            if cnt > 0 {
                min_freq_in_cluster = min_freq_in_cluster.min(doc_freq[mid]);
            }
        }
        let key = (
            distinct,
            std::cmp::Reverse(min_freq_in_cluster),
            std::cmp::Reverse(cur_start),
        );
        if best_key.is_none_or(|prev| key > prev) {
            best_key = Some(key);
            best_byte = cur_start;
        }
    }

    Some(best_byte)
}

fn locate_best_anchor_and_ranges(
    content: &str,
    matchers: &[ContentMatcher],
) -> (Option<usize>, Vec<Range<usize>>) {
    let prefix_slice = truncate_scan_window(content);
    let mut tagged = collect_tagged_content_matches(prefix_slice, matchers);
    let num_matchers = matchers.len().max(1);

    let distinct_in_prefix = if num_matchers <= 1 {
        usize::from(!tagged.is_empty())
    } else {
        let mut seen = vec![false; num_matchers];
        let mut d = 0usize;
        for &(_, mid) in &tagged {
            if mid < num_matchers && !seen[mid] {
                seen[mid] = true;
                d += 1;
            }
        }
        d
    };

    // 若前 128 KB 内未找齐查询中的所有正向词项（例如首词 `"fn"` 出现在前 128 KB，
    // 但稀有词 `"preview_windows"` 或单哨兵词位于 128 KB 之后），扩展扫描全文以精确定位真实共现点。
    if prefix_slice.len() < content.len() && distinct_in_prefix < num_matchers {
        tagged = collect_tagged_content_matches(content, matchers);
    }

    if tagged.is_empty() {
        return (None, Vec::new());
    }

    let mut doc_freq = vec![0usize; num_matchers];
    for &(_, mid) in &tagged {
        if mid < num_matchers {
            doc_freq[mid] += 1;
        }
    }
    let anchor = select_best_anchor_in_slice(&tagged, &doc_freq, num_matchers);
    let merged = normalize_ranges(tagged.into_iter().map(|(r, _)| r).collect());
    (anchor, merged)
}

/// 在整篇已索引 `content` 上收集查询词的所有 UTF-8 字节命中区间（已按起点排序并去重合并）。
#[cfg(test)]
fn collect_content_match_ranges(content: &str, query_str: &str) -> Result<Vec<Range<usize>>> {
    if content.is_empty() || query_str.trim().is_empty() {
        return Ok(Vec::new());
    }
    let matchers = extract_content_matchers(query_str)?;
    if matchers.is_empty() {
        return Ok(Vec::new());
    }
    let tagged = collect_tagged_content_matches(content, &matchers);
    Ok(normalize_ranges(
        tagged.into_iter().map(|(r, _)| r).collect(),
    ))
}

fn step_back_chars(text: &str, byte_idx: usize, max_chars: usize) -> usize {
    if max_chars == 0 || byte_idx == 0 {
        return byte_idx;
    }
    text[..byte_idx]
        .char_indices()
        .rev()
        .nth(max_chars - 1)
        .map_or(0, |(idx, _)| idx)
}

fn step_forward_chars(text: &str, byte_idx: usize, max_chars: usize) -> usize {
    if byte_idx >= text.len() {
        return text.len();
    }
    if max_chars == 0 {
        return byte_idx;
    }
    text[byte_idx..]
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(rel, _)| byte_idx + rel)
}

/// 若窗口左边界不是全文起点，在邻近 48 个字符内尝试对齐到换行符之后，避免从代码标识符半截切开。
fn snap_window_start_to_line(text: &str, raw_start: usize, must_not_pass: usize) -> usize {
    if raw_start == 0 || raw_start >= must_not_pass {
        return raw_start;
    }
    let probe_end = step_forward_chars(text, raw_start, 48).min(must_not_pass);
    if let Some(rel_nl) = text[raw_start..probe_end].find('\n') {
        let snapped = raw_start + rel_nl + 1;
        if snapped <= must_not_pass {
            return snapped;
        }
    }
    raw_start
}

fn is_line_oriented_file(ext_lower: &str, kind: &str) -> bool {
    !matches!(kind, "image" | "video" | "audio")
        && !matches!(
            ext_lower,
            "pdf" | "docx" | "xlsx" | "pptx" | "ipynb" | "png" | "jpg" | "jpeg" | "webp" | "bmp"
        )
}

fn location_at_offset(
    content: &str,
    ext_lower: &str,
    kind: &str,
    is_paged_pdf: bool,
    anchor: usize,
) -> (Option<usize>, Option<usize>) {
    let clamped = anchor.min(content.len());
    if is_paged_pdf {
        let page = 1 + content.as_bytes()[..clamped]
            .iter()
            .filter(|&&b| b == b'\x0C')
            .count();
        (None, Some(page))
    } else if is_line_oriented_file(ext_lower, kind) {
        let line = 1 + content.as_bytes()[..clamped]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        (Some(line), None)
    } else {
        (None, None)
    }
}

/// 剔除窗口切片内的所有 `\x0C` 分页符，并精确平移 `highlighted` 的 UTF-8 字节偏移。
fn strip_form_feeds_and_adjust_ranges(
    raw_window: &str,
    rel_ranges: Vec<Range<usize>>,
) -> (String, Vec<Range<usize>>) {
    if !raw_window.contains('\x0C') {
        return (raw_window.to_owned(), normalize_ranges(rel_ranges));
    }

    let bytes = raw_window.as_bytes();
    let map_offset = |pos: usize| -> usize {
        let clamped = pos.min(bytes.len());
        let removed = bytes[..clamped].iter().filter(|&&b| b == b'\x0C').count();
        clamped - removed
    };

    let cleaned: String = raw_window.chars().filter(|&ch| ch != '\x0C').collect();
    let adjusted: Vec<Range<usize>> = rel_ranges
        .into_iter()
        .filter_map(|r| {
            if r.start > r.end || r.end > raw_window.len() {
                return None;
            }
            let start = map_offset(r.start);
            let end = map_offset(r.end);
            (start < end
                && end <= cleaned.len()
                && cleaned.is_char_boundary(start)
                && cleaned.is_char_boundary(end))
            .then_some(start..end)
        })
        .collect();

    (cleaned, normalize_ranges(adjusted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::doc;

    #[test]
    fn plain_typeahead_plan_is_deterministic_across_scripts() {
        assert_eq!(
            plain_typeahead_parts("北极 north-star_2026"),
            Some(vec![
                TypeaheadPart::Cjk(vec!["北".into(), "极".into()]),
                TypeaheadPart::Word("north".into()),
                TypeaheadPart::Word("star".into()),
                TypeaheadPart::Word("2026".into()),
            ])
        );
    }

    #[test]
    fn normalize_ranges_empty() {
        assert_eq!(normalize_ranges(vec![]), Vec::<Range<usize>>::new());
    }

    #[test]
    fn normalize_ranges_out_of_order() {
        let input = vec![10..13, 0..2, 5..7];
        assert_eq!(normalize_ranges(input), vec![0..2, 5..7, 10..13]);
    }

    #[test]
    fn normalize_ranges_fully_overlapping() {
        // "分布式" 和 "分布" 起点相同，"分布式" 覆盖更长
        let input = vec![0..9, 0..6];
        assert_eq!(normalize_ranges(input), vec![0..9]);
    }

    #[test]
    fn normalize_ranges_partially_overlapping() {
        let input = vec![0..6, 3..9];
        assert_eq!(normalize_ranges(input), vec![0..9]);
    }

    #[test]
    fn normalize_ranges_adjacent() {
        let input = vec![0..3, 3..6];
        assert_eq!(normalize_ranges(input), vec![0..6]);
    }

    #[test]
    fn search_jieba_overlapping_tokens_yields_sorted_nonoverlapping_ranges() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        // rebuild_index 会整棵跳过以 "." 开头的目录，tempfile 默认给临时目录
        // 起 ".tmpXXXXXX" 这样的名字，所以待索引目录要用不带点前缀的名字。
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(
            target_dir.path().join("note.md"),
            "系统采用分布式限流器保护后端服务。",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let searcher = Searcher::open(index_dir.path())?;
        let hits = searcher.search("分布式", 10)?;

        assert!(!hits.is_empty(), "应该能搜到刚建的文档");
        for hit in &hits {
            for w in hit.highlighted.windows(2) {
                assert!(
                    w[0].end <= w[1].start,
                    "区间应互不重叠且按起点排序: {:?}",
                    hit.highlighted
                );
            }
            for r in &hit.highlighted {
                assert!(r.start <= r.end);
                assert!(r.end <= hit.snippet.len());
            }
        }
        Ok(())
    }

    #[test]
    fn search_is_case_insensitive_for_latin() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("api.md"), "API design notes")?;
        std::fs::write(target_dir.path().join("fs.md"), "File system layout")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for (query, expected) in [
            ("api", "api.md"),
            ("API", "api.md"),
            ("file", "fs.md"),
            ("FILE", "fs.md"),
        ] {
            let hits = searcher.search(query, 10)?;
            assert_eq!(hits.len(), 1, "查询 {query:?} 应命中一篇");
            assert!(
                hits[0].path.ends_with(expected),
                "查询 {query:?} 应命中 {expected}，实际 {:?}",
                hits[0].path
            );
        }
        Ok(())
    }

    #[test]
    fn search_is_accent_insensitive_for_french() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(
            target_dir.path().join("Résumé.md"),
            "La déclaration française a été reçue de bon cœur.",
        )?;
        std::fs::write(
            target_dir.path().join("plain.md"),
            "la declaration a transmettre",
        )?;
        // NFD：macOS 拷来的文件名与正文
        std::fs::write(
            target_dir.path().join("me\u{301}moire.md"),
            "un the\u{301}ore\u{300}me",
        )?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for (query, expected) in [
            ("déclaration", 2),
            ("declaration", 2),
            ("DÉCLARATION", 2),
            ("de\u{301}claration", 2),
            ("décl", 2),
            ("francaise", 1),
            ("c", 1),
            ("co", 1),
            ("coe", 1),
            ("coeur", 1),
            ("cœur", 1),
            ("resume", 1),
            ("memoire", 1),
            ("mémoire", 1),
            ("théorème", 1),
            ("\"ete recue\"", 1),
            ("\"été reçue\"", 1),
            ("text:recue", 1),
            ("path:resume", 1),
            ("path:mémoire", 1),
            ("declaration -française", 1),
            ("declaration -francaise", 1),
        ] {
            assert_eq!(
                searcher.search(query, 10)?.len(),
                expected,
                "查询 {query:?} 命中数不符"
            );
        }

        for (query, highlighted) in [
            ("declaration francaise", vec!["déclaration", "française"]),
            ("coe", vec!["cœ"]),
            ("theoreme", vec!["the\u{301}ore\u{300}me"]),
            ("\"ete recue\"", vec!["été reçue"]),
        ] {
            let hits = searcher.search(query, 10)?;
            assert_eq!(hits.len(), 1, "查询 {query:?}");
            let got: Vec<&str> = hits[0]
                .highlighted
                .iter()
                .map(|r| &hits[0].snippet[r.clone()])
                .collect();
            assert_eq!(got, highlighted, "查询 {query:?} 高亮不符");
        }
        assert_eq!(literal_prefix_ranges("L'été, ete\u{301}", "ete").len(), 2);
        Ok(())
    }

    /// 升级前建的 v6 索引只有带符号的原写法：不重建也不能丢召回，新写入的文件则自动支持折叠。
    #[test]
    fn index_without_folded_tokens_keeps_working_and_improves_as_files_change() -> Result<()> {
        use tantivy::tokenizer::{LowerCaser, NgramTokenizer, SimpleTokenizer, TextAnalyzer};

        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-legacy-").tempdir()?;
        std::fs::write(docs.path().join("seed.md"), "seed")?;
        crate::rebuild_index(index_dir.path(), docs.path())?;

        // 换成旧版的切词结果：小写、不折叠。
        let data_dir = crate::meta::active_tantivy_dir(index_dir.path())?;
        let index = Index::open_in_dir(&data_dir)?;
        register_tokenizers(&index);
        index.tokenizers().register(
            "jieba",
            TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(LowerCaser)
                .build(),
        );
        for name in ["autocomplete_prefix", "name_autocomplete_prefix"] {
            index.tokenizers().register(
                name,
                TextAnalyzer::builder(NgramTokenizer::prefix_only(1, 64)?)
                    .filter(LowerCaser)
                    .build(),
            );
        }
        let (_, fields) = build_schema();
        let mut writer = index.writer_with_num_threads(1, 15_000_000)?;
        let old = docs.path().join("Été.md");
        let old_path = old.to_string_lossy().to_string();
        let body = "Résumé reçu";
        writer.add_document(doc!(
            fields.path => old_path.clone(),
            fields.name => "Été.md",
            fields.ext => "md",
            fields.content => body,
            fields.mtime => 1i64,
            fields.size => 1u64,
            fields.kind => "text",
            fields.path_text => old_path,
            fields.name_chars => "Été.md",
            fields.content_chars => body,
            fields.name_prefixes => "Été.md",
            fields.content_prefixes => body,
        ))?;
        writer.commit()?;
        drop(writer);

        let searcher = Searcher::open(index_dir.path())?;
        for query in [
            "résumé",
            "RÉSUMÉ",
            "rés",
            "re\u{301}sume\u{301}",
            "été",
            "résumé reçu",
            "\"résumé reçu\"",
            "text:reçu",
            "path:été",
        ] {
            assert_eq!(searcher.search(query, 10)?.len(), 1, "旧索引 {query:?}");
        }
        assert_eq!(searcher.search("seed -résumé", 10)?.len(), 1);
        assert_eq!(searcher.search("md -résumé", 10)?.len(), 1);
        assert_eq!(searcher.search("resume", 10)?.len(), 0);

        let new = docs.path().join("new.md");
        std::fs::write(&new, "Résumé envoyé")?;
        let mut updater = crate::IndexUpdater::open(index_dir.path())?;
        updater.apply(&[crate::PendingChange {
            path: new,
            op: crate::PendingOp::Upsert,
        }])?;
        drop(updater);
        let searcher = Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("resume", 10)?.len(), 1);
        assert_eq!(searcher.search("résumé", 10)?.len(), 2);
        Ok(())
    }

    #[test]
    fn accented_queries_rank_exact_spelling_first() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-rank-").tempdir()?;
        for (name, text) in [
            ("a.md", "das ist schon alles"),
            ("b.md", "das ist schön alles"),
            ("c.md", "die Masse ist hier"),
            ("d.md", "die Maße ist hier"),
        ] {
            std::fs::write(docs.path().join(name), text)?;
        }
        crate::rebuild_index(index_dir.path(), docs.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        for (query, first) in [
            ("schön", "b.md"),
            ("Maße", "d.md"),
            ("\"ist schön\"", "b.md"),
        ] {
            let hits = searcher.search(query, 10)?;
            assert_eq!(hits.len(), 2, "{query}");
            assert!(hits[0].path.ends_with(first), "{query}: {}", hits[0].path);
        }
        // 排除词同时排除两种写法。
        assert_eq!(searcher.search("alles -schön", 10)?.len(), 0);
        assert_eq!(searcher.search("alles -schon", 10)?.len(), 0);
        Ok(())
    }

    #[test]
    fn long_mixed_path_filter_falls_back_instead_of_losing_hits() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-long-").tempdir()?;
        let folder = "internationalization architecture documentation reference 财务报告";
        std::fs::create_dir_all(docs.path().join(folder))?;
        std::fs::write(docs.path().join(folder).join("x.md"), "alpha")?;
        crate::rebuild_index(index_dir.path(), docs.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 奇数个汉字跨越 jieba 词界，只有正则能命中。
        let operand = "Internationalization Architecture Documentation Reference 财务报";
        let mut accents = String::from(".*");
        push_accent_insensitive_regex_literal(operand, &mut accents);
        accents.push_str(".*");
        assert!(
            RegexQuery::from_pattern(&accents, searcher.fields.path).is_err(),
            "这个长度应当超出自动机上限，否则测不到退回路径"
        );
        assert_eq!(
            searcher.search(&format!("path:\"{operand}\""), 10)?.len(),
            1
        );
        Ok(())
    }

    #[test]
    fn search_folds_other_scripts_without_merging_distinct_words() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        let mixed = target_dir.path().join("été财务报告");
        let ligature = target_dir.path().join("cœur预算表");
        std::fs::create_dir_all(&mixed)?;
        std::fs::create_dir_all(&ligature)?;
        std::fs::write(mixed.join("x.md"), "alpha")?;
        std::fs::write(ligature.join("y.md"), "beta")?;
        std::fs::write(target_dir.path().join("мои\u{306}.txt"), "вои\u{306}на")?;
        std::fs::write(target_dir.path().join("g1.md"), "λογος")?;
        std::fs::write(target_dir.path().join("g2.md"), "ΛΟΓΟΣ")?;
        std::fs::write(
            target_dir.path().join("l.md"),
            "Miasto Łódź oraz Ørsted straße đường",
        )?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for (query, expected) in [
            ("мой", 1),
            ("path:мой", 1),
            ("мои", 0),
            ("война", 1),
            ("воина", 0),
            ("ΛΟΓΟΣ", 2),
            ("λογος", 2),
            ("λόγος", 2),
            ("lodz", 1),
            ("Łódź", 1),
            ("orsted", 1),
            ("strasse", 1),
            ("duong", 1),
            ("path:été财务报", 1),
            ("path:ete财务报", 1),
            ("path:ETE财务报", 1),
            ("path:eta财务报", 0),
            ("path:coeur预算", 1),
            ("path:cœur预算", 1),
        ] {
            assert_eq!(
                searcher.search(query, 10)?.len(),
                expected,
                "查询 {query:?} 命中数不符"
            );
        }
        Ok(())
    }

    #[test]
    fn search_hyphenated_string_matches_subwords() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("covid.md"), "covid-19 vaccine")?;
        std::fs::write(
            target_dir.path().join("marker.md"),
            "glimmerfrost-9931-unique-marker",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for (query, expected) in [
            ("covid", "covid.md"),
            ("19", "covid.md"),
            ("glimmerfrost", "marker.md"),
            ("9931", "marker.md"),
            ("marker", "marker.md"),
        ] {
            let hits = searcher.search(query, 10)?;
            assert!(
                hits.iter().any(|h| h.path.ends_with(expected)),
                "子词查询 {query:?} 应命中 {expected}，实际 {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
        }

        // 整串查询：AND 语义下所有子词都在同一篇，应该命中。
        let full = searcher.search("glimmerfrost-9931-unique-marker", 10)?;
        assert!(
            full.iter().any(|h| h.path.ends_with("marker.md")),
            "整串查询应命中 marker.md，实际 {:?}",
            full.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn search_mixed_cjk_latin_document() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(
            target_dir.path().join("mixed.md"),
            "用 GPT-4 写的 covid-19 报告",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for query in ["gpt", "covid", "报告"] {
            let hits = searcher.search(query, 10)?;
            assert!(
                hits.iter().any(|h| h.path.ends_with("mixed.md")),
                "混合文档查询 {query:?} 应命中 mixed.md，实际 {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
        }
        Ok(())
    }

    #[test]
    fn typeahead_prefixes_keep_recall_stable_across_scripts() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        for (name, content) in [
            (
                "brief.md",
                "北极星计划的检索质量用户访谈和周会纪要，搜索体验 northstar，版本 2026",
            ),
            (
                "meeting.md",
                "北极星计划检索质量复盘、用户访谈和周会纪要，搜索体验 northstar，目标 2026",
            ),
            ("north-cn.md", "北方项目检查记录"),
            ("north-en.md", "northbound migration notes"),
            ("number.md", "2048 capacity plan"),
            ("system.md", "搜索体系说明"),
            ("south.md", "南方项目复盘"),
        ] {
            std::fs::write(target_dir.path().join(name), content)?;
        }

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for prefixes in [
            &["北", "北极", "北极星", "北极星计", "北极星计划"][..],
            &["检", "检索", "检索质", "检索质量"][..],
            &["用户", "用户访", "用户访谈"][..],
            &["n", "no", "nor", "north", "norths", "northstar"][..],
            &["2", "20", "202", "2026"][..],
            &["搜索 体", "搜索 体验"][..],
            &["周", "周会", "周会纪", "周会纪要"][..],
        ] {
            let mut previous: Option<std::collections::BTreeSet<String>> = None;
            for query in prefixes {
                let hits = searcher.search(query, 10)?;
                let paths: std::collections::BTreeSet<String> =
                    hits.iter().map(|hit| hit.path.clone()).collect();
                assert!(
                    paths.iter().any(|path| path.ends_with("brief.md"))
                        && paths.iter().any(|path| path.ends_with("meeting.md")),
                    "逐字输入 {query:?} 时不能丢失目标文档，实际 {paths:?}"
                );
                if let Some(previous) = &previous {
                    assert!(
                        paths.is_subset(previous),
                        "查询前缀变长时命中集合只能收窄，不能新增：{query:?} 得到 {paths:?}，上一步是 {previous:?}"
                    );
                }
                previous = Some(paths);
            }
        }
        Ok(())
    }

    #[test]
    fn cjk_typeahead_requires_real_adjacency() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("joined.md"), "北极项目")?;
        std::fs::write(target_dir.path().join("separated.md"), "北-A-极项目")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        let hits = searcher.search("北极", 10)?;
        assert!(hits.iter().any(|hit| hit.path.ends_with("joined.md")));
        assert!(
            !hits.iter().any(|hit| hit.path.ends_with("separated.md")),
            "非 CJK 间隔不能被逐字字段吞掉"
        );
        Ok(())
    }

    #[test]
    fn typeahead_prefix_recall_is_not_capped_by_term_expansion() -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer(50_000_000)?;

        for id in 0..2_500 {
            let path = format!("doc-{id:04}.md");
            let content = format!("n{id:04}marker");
            writer.add_document(doc!(
                fields.path => path.clone(),
                fields.name => path.clone(),
                fields.ext => "md",
                fields.content => content.clone(),
                fields.mtime => 0i64,
                fields.size => 0u64,
                fields.kind => "text",
                fields.path_text => path,
                fields.name_chars => "",
                fields.content_chars => "",
                fields.name_prefixes => content.clone(),
                fields.content_prefixes => content,
            ))?;
        }
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        let totals = ["n", "n2", "n24"]
            .into_iter()
            .map(|query| {
                searcher
                    .search_paged(query, 10, 0, None, SortMode::Relevance)
                    .map(|page| page.total)
            })
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(totals, vec![2_500, 500, 100]);
        assert!(
            totals.windows(2).all(|pair| pair[1] <= pair[0]),
            "前缀词典再大也只能收窄召回"
        );
        Ok(())
    }

    #[test]
    fn very_long_word_prefixes_fall_back_without_breaking_monotonicity() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        let word = format!("{}z", "a".repeat(70));
        std::fs::write(target_dir.path().join("long.md"), &word)?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        for length in [64, 65, 70, 71] {
            let query: String = word.chars().take(length).collect();
            assert_eq!(
                searcher.search(&query, 10)?.len(),
                1,
                "长度 {length} 的前缀仍应命中"
            );
        }
        Ok(())
    }

    #[test]
    fn search_mixed_document_highlight_ranges_are_valid() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(
            target_dir.path().join("mixed.md"),
            "这是一份关于 glimmerfrost-9931 的中文说明，包含 API 设计与 covid-19 数据。",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search("glimmerfrost", 10)?;
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert!(!hit.highlighted.is_empty(), "命中词应该被标记出来");
        for w in hit.highlighted.windows(2) {
            assert!(w[0].end <= w[1].start, "区间应互不重叠且按起点排序");
        }
        for r in &hit.highlighted {
            assert!(r.start <= r.end);
            assert!(r.end <= hit.snippet.len());
            // 切片不 panic，且切出来的确实是原查询子串（小写归一后一致）。
            assert!(hit.snippet.is_char_boundary(r.start));
            assert!(hit.snippet.is_char_boundary(r.end));
            assert_eq!(hit.snippet[r.start..r.end].to_lowercase(), "glimmerfrost");
        }
        Ok(())
    }

    #[test]
    fn phrase_query_matches_adjacent_terms_under_sequential_positions() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(
            target_dir.path().join("marker.md"),
            "glimmerfrost-9931-unique-marker",
        )?;
        std::fs::write(
            target_dir.path().join("cn.md"),
            "系统采用分布式限流器保护后端服务。",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 英文短语：unique 和 marker 在新的顺序 position 方案下相邻，短语应命中。
        let phrase = searcher.search("\"unique marker\"", 10)?;
        assert!(
            phrase.iter().any(|h| h.path.ends_with("marker.md")),
            "短语 \"unique marker\" 应命中 marker.md，实际 {:?}",
            phrase.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        // 顺序打乱的短语不应命中（验证短语确实按相邻位置匹配，不是退化成 OR）。
        let reversed = searcher.search("\"marker unique\"", 10)?;
        assert!(
            !reversed.iter().any(|h| h.path.ends_with("marker.md")),
            "词序颠倒的短语不该命中，实际 {:?}",
            reversed.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        // 中文短语：证明短语语法对 jieba 段照样解析并匹配。
        let cn = searcher.search("\"分布式\"", 10)?;
        assert!(
            cn.iter().any(|h| h.path.ends_with("cn.md")),
            "中文短语应命中 cn.md，实际 {:?}",
            cn.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn search_multi_word_query_defaults_to_and() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        // 两个词都有
        std::fs::write(target_dir.path().join("both.md"), "限流中间件的实现细节")?;
        // 只有一个词
        std::fs::write(target_dir.path().join("one.md"), "限流方案对比笔记")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // tantivy 默认词间是 OR，这里验证已经被 Searcher::open 显式改成 AND：
        // 两个词都出现的文档才应该命中。
        let hits = searcher.search("限流 中间件", 10)?;
        assert_eq!(
            hits.len(),
            1,
            "AND 语义下只有同时含两个词的文档命中: {hits:?}",
            hits = hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(hits[0].path.ends_with("both.md"));
        Ok(())
    }

    #[test]
    fn search_filtered_by_ext_only_matches_that_extension() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("note.md"), "限流方案对比")?;
        std::fs::write(target_dir.path().join("note.txt"), "限流方案对比")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search_filtered("限流", 10, Some("md"))?;
        assert_eq!(
            hits.len(),
            1,
            "ext 过滤后应该只剩 .md 那篇: {hits:?}",
            hits = hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(hits[0].path.ends_with("note.md"));
        assert_eq!(hits[0].ext, "md");

        // 不传 ext 过滤，两篇都应该命中
        let unfiltered = searcher.search("限流", 10)?;
        assert_eq!(unfiltered.len(), 2);
        Ok(())
    }

    #[test]
    fn search_advanced_ext_group_matches_only_group_members() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("note.md"), "限流方案")?;
        std::fs::write(target_dir.path().join("main.rs"), "限流方案 fn main")?;
        std::fs::write(target_dir.path().join("note.txt"), "限流方案")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 代码分组（BooleanQuery Should 并集）应该只命中 .rs，md/txt 都不在这组里。
        let code_hits = searcher.search_advanced(
            "限流",
            10,
            Some(&crate::ext_groups::CODE),
            SortMode::Relevance,
        )?;
        assert_eq!(
            code_hits.len(),
            1,
            "代码分组应该只命中 .rs: {:?}",
            code_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(code_hits[0].path.ends_with("main.rs"));

        // 文档分组同时含 md 和 txt，验证并集确实取的是"任意一个成员命中"。
        let doc_hits = searcher.search_advanced(
            "限流",
            10,
            Some(crate::ext_groups::DOC),
            SortMode::Relevance,
        )?;
        assert_eq!(
            doc_hits.len(),
            2,
            "文档分组应该命中 .md 和 .txt 两篇: {:?}",
            doc_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        Ok(())
    }

    /// 扩展名分组只是过滤条件：组里较少见的扩展名不能因为 IDF 高就排到前面。
    #[test]
    fn ext_group_filter_does_not_change_the_ranking() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        for i in 0..20 {
            std::fs::write(
                target_dir.path().join(format!("note{i}.md")),
                "budget ".repeat(8),
            )?;
        }
        // 唯一的 .txt：正文很长，只提到一次。
        std::fs::write(
            target_dir.path().join("long.txt"),
            format!("budget {}", "filler ".repeat(3000)),
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        let search = |exts: Option<&[&str]>| -> Result<Vec<(String, f32)>> {
            Ok(searcher
                .search_advanced("budget", 50, exts, SortMode::Relevance)?
                .into_iter()
                .map(|hit| (hit.path, hit.score))
                .collect())
        };

        let unfiltered = search(None)?;
        assert_eq!(unfiltered.len(), 21);
        assert!(unfiltered[20].0.ends_with("long.txt"));
        assert_eq!(search(Some(&["md", "txt"]))?, unfiltered);
        Ok(())
    }

    #[test]
    fn search_sorted_by_mtime_desc_orders_newest_first() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("old.md"), "笔记 alpha")?;
        // 相邻写入间隔一小段时间，保证两篇的 mtime 毫秒级可区分。
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(target_dir.path().join("new.md"), "笔记 beta")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search_advanced("笔记", 10, None, SortMode::MtimeDesc)?;
        assert_eq!(hits.len(), 2);
        assert!(
            hits[0].path.ends_with("new.md"),
            "mtime 降序，最新的应排第一: {:?}",
            hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(hits[1].path.ends_with("old.md"));
        Ok(())
    }

    #[test]
    fn search_sorted_by_mtime_asc_orders_oldest_first() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("old.md"), "笔记 alpha")?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(target_dir.path().join("new.md"), "笔记 beta")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search_advanced("笔记", 10, None, SortMode::MtimeAsc)?;
        assert_eq!(hits.len(), 2);
        assert!(
            hits[0].path.ends_with("old.md"),
            "mtime 升序，最旧的应排第一: {:?}",
            hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(hits[1].path.ends_with("new.md"));
        Ok(())
    }

    #[test]
    fn search_sorted_by_size_desc_orders_largest_first() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("small.md"), "笔记")?;
        std::fs::write(target_dir.path().join("big.md"), "笔记".repeat(500))?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search_advanced("笔记", 10, None, SortMode::SizeDesc)?;
        assert_eq!(hits.len(), 2);
        assert!(
            hits[0].path.ends_with("big.md"),
            "size 降序，最大的应排第一: {:?}",
            hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(hits[1].path.ends_with("small.md"));
        Ok(())
    }

    #[test]
    fn preview_returns_window_around_hit_with_normalized_ranges() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        // 构造一篇比 1500 字窗口长得多的文档，命中词埋在中间。
        let filler_before = "无关内容。".repeat(400);
        let filler_after = "更多无关内容。".repeat(400);
        let content = format!("{filler_before}这里是分布式限流器的核心实现。{filler_after}");
        let doc_path = target_dir.path().join("long.md");
        std::fs::write(&doc_path, &content)?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search("限流器", 10)?;
        assert_eq!(hits.len(), 1);
        let full_path = &hits[0].path;

        let preview = searcher
            .preview(full_path, "限流器")?
            .expect("文档存在，preview 不应为 None");

        assert!(!preview.snippet.is_empty());
        assert!(
            preview.snippet.chars().count() < content.chars().count(),
            "预览窗口应该比全文短——验证确实做了截窗而不是整篇塞回来"
        );
        assert!(!preview.highlighted.is_empty(), "命中词应该被标记出来");
        for w in preview.highlighted.windows(2) {
            assert!(w[0].end <= w[1].start, "区间应互不重叠且按起点排序");
        }
        for r in &preview.highlighted {
            assert!(r.end <= preview.snippet.len());
            assert!(preview.snippet.is_char_boundary(r.start));
            assert!(preview.snippet.is_char_boundary(r.end));
        }
        Ok(())
    }

    #[test]
    fn count_under_only_counts_docs_within_root_prefix() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("a.md"), "内容")?;
        std::fs::write(target_dir.path().join("b.md"), "内容")?;
        let sibling_named_with_shared_prefix = target_dir.path().with_file_name(format!(
            "{}-sibling",
            target_dir.path().file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&sibling_named_with_shared_prefix)?;
        std::fs::write(sibling_named_with_shared_prefix.join("c.md"), "内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        assert_eq!(searcher.count_under(target_dir.path())?, 2);
        if cfg!(windows) {
            let canonical = target_dir.path().canonicalize()?;
            let upper = std::path::PathBuf::from(
                crate::display_path(&canonical.to_string_lossy()).to_uppercase(),
            );
            assert_eq!(
                searcher.count_under(&upper)?,
                2,
                "Windows 下 count_under 应兼容大小写与 \\\\?\\ 前缀差异且不误计同前缀兄弟目录"
            );
        }

        std::fs::remove_dir_all(&sibling_named_with_shared_prefix).ok();
        Ok(())
    }

    #[test]
    fn preview_unknown_path_returns_none() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "随便写点什么")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let searcher = Searcher::open(index_dir.path())?;
        let preview = searcher.preview("C:\\不存在\\的路径.md", "什么")?;
        assert!(preview.is_none());
        Ok(())
    }

    #[test]
    fn preview_falls_back_to_head_when_query_does_not_match_doc() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "这篇笔记不含查询词")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let searcher = Searcher::open(index_dir.path())?;
        let hits = searcher.search("笔记", 10)?;
        let path = &hits[0].path;

        // 查询词和文档实际内容不匹配（调用方传了跟原查询不一致的词），
        // 应该退回文档开头预览，而不是返回 None 或报错。
        let preview = searcher
            .preview(path, "完全不相关的词汇")?
            .expect("路径存在，应该退回开头预览而不是 None");
        assert!(!preview.snippet.is_empty());
        assert!(preview.highlighted.is_empty(), "回退分支不应该产生假的高亮");
        Ok(())
    }

    #[test]
    fn read_indexed_content_chunk_pages_by_unicode_chars() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "甲乙丙丁abc")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let searcher = Searcher::open(index_dir.path())?;
        let path = &searcher.search("甲乙", 1)?[0].path;
        let first = searcher
            .read_indexed_content_chunk(path, 0, 3)?
            .expect("已索引路径应该能读取");
        assert_eq!(first.content, "甲乙丙");
        assert_eq!(first.returned_chars, 3);
        assert_eq!(first.next_offset_chars, Some(3));

        let second = searcher
            .read_indexed_content_chunk(path, first.next_offset_chars.unwrap(), 10)?
            .expect("第二页仍应命中同一文档");
        assert_eq!(second.content, "丁abc");
        assert_eq!(second.next_offset_chars, None);
        Ok(())
    }

    #[test]
    fn search_path_operator_matches_by_directory_and_filename() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        // 一篇埋在带辨识度名字的子目录里，一篇直接放根下。
        let sub = target_dir.path().join("zzreportfolder");
        std::fs::create_dir_all(&sub)?;
        std::fs::write(sub.join("note.md"), "内容")?;
        std::fs::write(target_dir.path().join("other.md"), "内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // path: 命中目录名——只应中子目录里那篇。
        let by_dir = searcher.search("path:zzreportfolder", 10)?;
        assert_eq!(
            by_dir.len(),
            1,
            "path: 目录名应只中一篇: {by_dir:?}",
            by_dir = by_dir.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        assert!(by_dir[0].path.ends_with("note.md"));

        // path: 命中文件名词——only other.md 名里有 other。
        let by_name = searcher.search("path:other", 10)?;
        assert_eq!(by_name.len(), 1);
        assert!(by_name[0].path.ends_with("other.md"));

        // 内容词 AND path: 组合——两篇都含"内容"，但只有子目录那篇路径含 zzreportfolder。
        let combined = searcher.search("内容 path:zzreportfolder", 10)?;
        assert_eq!(combined.len(), 1);
        assert!(combined[0].path.ends_with("note.md"));
        Ok(())
    }

    #[test]
    fn search_path_operator_quoted_phrase_operand() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        // 目录名切成相邻的两个 token（my / docs），验证带引号按整体（相邻短语）匹配。
        let sub = target_dir.path().join("my docs");
        std::fs::create_dir_all(&sub)?;
        std::fs::write(sub.join("a.md"), "内容")?;
        std::fs::write(target_dir.path().join("b.md"), "内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search("path:\"my docs\"", 10)?;
        assert_eq!(hits.len(), 1, "带引号的 path 操作数应按整体匹配那一篇");
        assert!(hits[0].path.ends_with("a.md"));
        Ok(())
    }

    #[test]
    fn search_mtime_operator_filters_by_date() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "笔记内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 文件 mtime 是"现在"，稳定地落在 2000 与 2099 之间，无需 sleep 也确定。
        assert_eq!(searcher.search("笔记 mtime:>2000-01-01", 10)?.len(), 1);
        assert_eq!(searcher.search("笔记 mtime:>=2000-01", 10)?.len(), 1);
        assert_eq!(
            searcher.search("笔记 mtime:<2000-01-01", 10)?.len(),
            0,
            "2000 年之前的过滤应把当前文件排除"
        );
        assert_eq!(
            searcher.search("笔记 mtime:>2099-01-01", 10)?.len(),
            0,
            "未来日期之后的过滤应无命中"
        );
        Ok(())
    }

    #[test]
    fn search_size_operator_filters_by_bytes() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("small.md"), "小")?;
        // 2KB 以上的大文件。
        std::fs::write(target_dir.path().join("big.md"), "大".repeat(2000))?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let big = searcher.search("size:>1kb", 10)?;
        assert_eq!(big.len(), 1, "size:>1kb 只应中大文件");
        assert!(big[0].path.ends_with("big.md"));

        let small = searcher.search("size:<1kb", 10)?;
        assert_eq!(small.len(), 1, "size:<1kb 只应中小文件");
        assert!(small[0].path.ends_with("small.md"));
        Ok(())
    }

    #[test]
    fn search_or_groups_and_within_group_and() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("a.md"), "alpha 内容")?;
        std::fs::write(target_dir.path().join("b.md"), "beta 内容")?;
        std::fs::write(target_dir.path().join("c.md"), "gamma 内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // OR：两组各中一篇。
        let either = searcher.search("alpha OR beta", 10)?;
        assert_eq!(either.len(), 2, "alpha OR beta 应中两篇");

        // OR 里有一组无命中：只中 alpha 那篇。
        let one = searcher.search("alpha OR zzznotthere", 10)?;
        assert_eq!(one.len(), 1);
        assert!(one[0].path.ends_with("a.md"));

        // 组内 AND 优先于 OR：`alpha 缺失词 OR beta` → 第一组 (alpha AND 缺失词) 无命中，
        // 只剩第二组 beta。
        let grouped = searcher.search("alpha zzmissing OR beta", 10)?;
        assert_eq!(grouped.len(), 1, "AND 组优先，只应中 beta 那篇");
        assert!(grouped[0].path.ends_with("b.md"));
        Ok(())
    }

    #[test]
    fn search_exclusion_via_dash_and_not() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("keep.md"), "限流 中间件")?;
        std::fs::write(target_dir.path().join("drop.md"), "限流 废弃")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for query in ["限流 -废弃", "限流 NOT 废弃"] {
            let hits = searcher.search(query, 10)?;
            assert_eq!(hits.len(), 1, "查询 {query:?} 应排除含'废弃'那篇");
            assert!(hits[0].path.ends_with("keep.md"), "查询 {query:?} 结果不对");
        }
        Ok(())
    }

    #[test]
    fn search_invalid_operand_errors_not_silently_ignored() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 非法操作数必须报错，而不是静默当普通词——否则用户以为过滤生效了。
        assert!(searcher.search("mtime:>abc", 10).is_err());
        assert!(searcher.search("size:>10tb", 10).is_err());
        assert!(
            searcher.search("mtime:2026-01-01", 10).is_err(),
            "缺比较符应报错"
        );
        Ok(())
    }

    #[test]
    fn plain_query_without_operators_is_unchanged_regression() -> Result<()> {
        // 不含操作符的查询要跟从前逐字节一致：多词 AND + 短语都照旧。
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("both.md"), "限流中间件的实现")?;
        std::fs::write(target_dir.path().join("one.md"), "限流方案对比")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 多词默认 AND（无操作符走老路径）。
        let and_hits = searcher.search("限流 中间件", 10)?;
        assert_eq!(and_hits.len(), 1);
        assert!(and_hits[0].path.ends_with("both.md"));

        // 短语查询照旧。
        let phrase = searcher.search("\"限流中间件\"", 10)?;
        assert!(phrase.iter().any(|h| h.path.ends_with("both.md")));
        Ok(())
    }

    #[test]
    fn search_snippet_scan_truncation_keeps_retrieval_and_falls_back_beyond_scan_window()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        // 哨兵词用纯英文字母数字串，避免中文分词器按上下文动态切词导致
        // 同一个词在不同句子里切法不一致（jieba 是上下文相关的统计分词，
        // 中文短语嵌进不同句子可能被切成不同的 token 边界）。
        const SENTINEL: &str = "zzzsentinelprobe888";

        // 大文档：哨兵词只出现在文档末尾，且前面的填充内容远超摘要扫描窗口
        // （128KB），所以扫描窗口内绝不会看到哨兵词。用于验证：
        // 1) 检索命中不受摘要截断影响（截断只影响摘要生成，不影响倒排检索）；
        // 2) 摘要生成因为扫描窗口内没有命中区间而退回无高亮兜底，不 panic。
        let filler = "填充内容占位符文本。".repeat(20_000);
        assert!(
            filler.len() > SNIPPET_SCAN_MAX_BYTES,
            "语料要真的超过截断阈值才能验证截断生效"
        );
        let big_content = format!("{filler}文档末尾出现了 {SENTINEL} 这个词。");
        std::fs::write(target_dir.path().join("big.md"), &big_content)?;

        // 小文档：哨兵词在开头，落在扫描窗口内，摘要应该正常带高亮。
        let small_content = format!("{SENTINEL} 出现在这篇小文档的开头。");
        std::fs::write(target_dir.path().join("small.md"), &small_content)?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let hits = searcher.search(SENTINEL, 10)?;
        assert_eq!(hits.len(), 2, "检索不该被摘要截断影响，两篇文档都要命中");

        let big_hit = hits
            .iter()
            .find(|h| h.path.ends_with("big.md"))
            .expect("大文档应该命中");
        assert!(
            !big_hit.highlighted.is_empty() && big_hit.snippet.contains(SENTINEL),
            "超过 128 KB 截断窗口的命中也应围绕真实锚点截取小窗口高亮摘要，不把整篇喂给 SnippetGenerator"
        );
        assert!(big_hit.snippet.chars().count() <= MAX_SNIPPET_HARD_CHARS);

        let small_hit = hits
            .iter()
            .find(|h| h.path.ends_with("small.md"))
            .expect("小文档应该命中");
        assert!(
            !small_hit.highlighted.is_empty(),
            "命中词在扫描窗口内，摘要应该正常高亮"
        );

        Ok(())
    }

    #[test]
    fn issue_61_multi_tag_comma_and_text_body_only_search() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-tags-").tempdir()?;

        // 模拟三类文件/截图：
        // 1) 正文同时包含 dog 和 cat（但分布在不同位置，不相邻）；
        // 2) 文件名含 dog，但正文只有 cat（测试 `text:` 严格排除文件名误命中）；
        // 3) 正文同时包含中文子串“北极星”与“体验看板”。
        std::fs::write(
            target_dir.path().join("shot_both.txt"),
            "Top banner shows a sleepy dog.\n\nFooter caption mentions a curious cat.",
        )?;
        std::fs::write(
            target_dir.path().join("dog_only_in_name.txt"),
            "This screenshot only talks about a curious cat in the body.",
        )?;
        std::fs::write(
            target_dir.path().join("only_dog.txt"),
            "A happy dog running outside.",
        )?;
        std::fs::write(
            target_dir.path().join("cjk_shot.txt"),
            "北极星计划路线图\n其他段落\n体验看板汇总",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // `"dog", "cat"`、`"dog","cat"`、`dog, cat` 均按多标签 AND 匹配。
        for q in ["\"dog\", \"cat\"", "\"dog\",\"cat\"", "dog, cat"] {
            let hits = searcher.search(q, 10)?;
            let names: Vec<&str> = hits
                .iter()
                .map(|h| Path::new(&h.path).file_name().unwrap().to_str().unwrap())
                .collect();
            assert!(
                names.contains(&"shot_both.txt"),
                "查询 `{q}` 应命中同时含两词的文档: {names:?}"
            );
            assert!(
                !names.contains(&"only_dog.txt"),
                "查询 `{q}` 不应命中仅含单标签的文档: {names:?}"
            );
        }

        // `text:` / `content:` 仅查正文/OCR 文本，严格排除“一个词在文件名、一个词在正文”的误命中。
        for q in [
            "text:dog text:cat",
            "text:\"dog\", text:\"cat\"",
            "content:dog, content:cat",
        ] {
            let hits = searcher.search(q, 10)?;
            assert_eq!(hits.len(), 1, "查询 `{q}` 应只命中正文同时含两词的文件");
            assert!(hits[0].path.ends_with("shot_both.txt"));
            assert!(
                !hits[0].highlighted.is_empty(),
                "查询 `{q}` 的摘要应高亮正文命中词"
            );
        }

        // 中文逗号 + `text:` 正文子串联合匹配。
        let cjk_hits = searcher.search("text:北极，text:看板", 10)?;
        assert_eq!(cjk_hits.len(), 1);
        assert!(cjk_hits[0].path.ends_with("cjk_shot.txt"));
        Ok(())
    }

    fn write_minimal_office_zip(path: &Path, entry_name: &str, xml_body: &str) -> Result<()> {
        use std::io::Write;
        let file = std::fs::File::create(path)?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file(entry_name, opts)?;
        zip.write_all(xml_body.as_bytes())?;
        zip.finish()?;
        Ok(())
    }

    #[test]
    fn filename_pinyin_recalls_initials_full_trailing_space_multiword_and_heteronyms() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-pinyin-").tempdir()?;

        // 正文故意不含文件名里的拼音字母或关键词，确保命中 100% 来自文件名拼音索引。
        write_minimal_office_zip(
            &target_dir.path().join("2026财务报销规范_终版.docx"),
            "word/document.xml",
            "<w:document><w:body><w:p><w:t>差旅与发票核验流程说明</w:t></w:p></w:body></w:document>",
        )?;
        write_minimal_office_zip(
            &target_dir.path().join("银行对账单.xlsx"),
            "xl/sharedStrings.xml",
            "<sst><si><t>季度流水明细汇总</t></si></sst>",
        )?;
        std::fs::write(
            target_dir.path().join("行动方案.md"),
            "第一阶段里程碑推进表",
        )?;
        std::fs::write(
            target_dir.path().join("noise.md"),
            "无关背景材料，正文里即使有文字也不会产生拼音词项",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for query in [
            "cwbxgf",
            "bxgf",
            "baoxiao",
            "guifan",
            "bxgf ",
            "2026 bxgf",
            "bxgf 2026",
            "bxgf docx",
            "baoxiao guifan",
        ] {
            let hits = searcher.search(query, 10)?;
            assert_eq!(
                hits.len(),
                1,
                "查询 {query:?} 应精确召回 2026财务报销规范_终版.docx，实际: {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
            assert!(
                hits[0].path.ends_with("2026财务报销规范_终版.docx"),
                "查询 {query:?} 命中文件不符: {}",
                hits[0].path
            );
        }

        // 多音字 `行`：银行 (yinhang / yhdzd) 与 行动 (xingdong / xdfa) 互不漏召回。
        let bank_hits = searcher.search("yinhang", 10)?;
        assert_eq!(bank_hits.len(), 1);
        assert!(bank_hits[0].path.ends_with("银行对账单.xlsx"));

        let action_hits = searcher.search("xingdong", 10)?;
        assert_eq!(action_hits.len(), 1);
        assert!(action_hits[0].path.ends_with("行动方案.md"));

        // 正文不建立拼音索引：正文中的“差旅”（chalv / cl）不应通过拼音被召回。
        assert!(
            searcher.search("chalv", 10)?.is_empty(),
            "正文不建拼音索引，保证零正文索引膨胀"
        );
        Ok(())
    }

    #[test]
    fn preview_windows_clusters_nearby_matches_and_tracks_exact_line_numbers() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-preview-win-")
            .tempdir()?;

        let mut lines: Vec<String> = vec![
            "// Line 1: module header".to_string(),
            "// Line 2:架构背景说明".to_string(),
            "pub fn init_limiter() { /* 分布式限流入口 COMPACTION_TAG */ }".to_string(), // line 3
            "let step_a = 1;".to_string(),                                               // line 4
            "let step_b = 2;".to_string(),                                               // line 5
            "// Line 6: 紧邻的第二处 分布式 命中与 COMPACTION_TAG 复核".to_string(),     // line 6
        ];

        // 填充足够长且超过单窗 1200 字的行（每行约 50 字 × 38 行 ≈ 1900 字）
        while lines.len() < 44 {
            let ln = lines.len() + 1;
            lines.push(format!(
                "// filler line {ln:03}: 常规监控采样日志与无关缓冲区状态检查 padding_data_block"
            ));
        }
        assert_eq!(lines.len(), 44);
        lines.push(
            "fn middle_checkpoint() { tracing::info!(\"第45行触发 分布式 熔断与 COMPACTION_TAG\"); }"
                .to_string(),
        ); // line 45

        while lines.len() < 91 {
            let ln = lines.len() + 1;
            lines.push(format!(
                "// filler line {ln:03}: 后续批处理队列扫描与磁盘落盘指标统计 padding_data_block"
            ));
        }
        assert_eq!(lines.len(), 91);
        lines.push(
            "fn tail_recovery() { println!(\"第92行恢复 分布式 令牌桶 COMPACTION_TAG\"); }"
                .to_string(),
        ); // line 92

        let file_path = target_dir.path().join("limiter.rs");
        std::fs::write(&file_path, lines.join("\n"))?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        let hits = searcher.search("分布式 COMPACTION_TAG", 10)?;
        assert_eq!(hits.len(), 1);
        let indexed_path = &hits[0].path;

        let detail = searcher
            .preview_windows(indexed_path, "分布式 COMPACTION_TAG", 24)?
            .expect("indexed file must return PreviewDetail");

        // `_` 在分词器中作为子词分隔符，每处命中行包含 "分布式" + "COMPACTION" + "TAG" 3 个区间，4 行共 12 处
        assert_eq!(detail.match_count, 12);
        assert_eq!(
            detail.windows.len(),
            3,
            "第 3 行与第 6 行邻近命中应聚为第 1 窗，45 行与 92 行各自独立成窗"
        );
        assert_eq!(detail.windows[0].line, Some(3));
        assert_eq!(detail.windows[1].line, Some(45));
        assert_eq!(detail.windows[2].line, Some(92));
        assert!(detail.windows.iter().all(|w| w.page.is_none()));

        assert_eq!(
            detail.windows[0].highlighted.len(),
            6,
            "首个聚类窗口应包含第 3 行与第 6 行的全部 6 处子词高亮"
        );
        for win in &detail.windows {
            for pair in win.highlighted.windows(2) {
                assert!(pair[0].end <= pair[1].start);
            }
            for r in &win.highlighted {
                let matched = &win.snippet[r.clone()];
                assert!(
                    matched == "分布式"
                        || matched.eq_ignore_ascii_case("COMPACTION")
                        || matched.eq_ignore_ascii_case("TAG"),
                    "高亮字节区间切片应精确还原命中词，实际得到: {matched:?}"
                );
            }
        }

        // 验证 max_windows 截断上限生效且保留完整 match_count
        let capped = searcher
            .preview_windows(indexed_path, "分布式 COMPACTION_TAG", 2)?
            .expect("capped preview detail");
        assert_eq!(capped.windows.len(), 2);
        assert_eq!(capped.match_count, 12);
        Ok(())
    }

    #[test]
    fn legacy_v6_index_with_autocomplete_prefix_on_name_opens_seamlessly() -> Result<()> {
        use tantivy::schema::{
            FAST, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions,
        };

        let index_dir = tempfile::tempdir()?;
        let mut builder = Schema::builder();
        let jieba_indexing = TextFieldIndexing::default()
            .set_tokenizer("jieba")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let jieba_text = TextOptions::default()
            .set_indexing_options(jieba_indexing.clone())
            .set_stored();
        let jieba_indexed_only = TextOptions::default().set_indexing_options(jieba_indexing);
        let cjk_chars_indexing = TextFieldIndexing::default()
            .set_tokenizer("cjk_chars")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let cjk_chars_indexed_only =
            TextOptions::default().set_indexing_options(cjk_chars_indexing);
        let legacy_prefix_indexing = TextFieldIndexing::default()
            .set_tokenizer("autocomplete_prefix")
            .set_index_option(IndexRecordOption::WithFreqs);
        let legacy_prefix_indexed_only =
            TextOptions::default().set_indexing_options(legacy_prefix_indexing);

        let f_path = builder.add_text_field("path", STRING | STORED);
        let f_name = builder.add_text_field("name", jieba_text.clone());
        let f_ext = builder.add_text_field("ext", STRING | STORED);
        let f_content = builder.add_text_field("content", jieba_text);
        let f_mtime = builder.add_i64_field("mtime", STORED | FAST);
        let f_size = builder.add_u64_field("size", STORED | FAST);
        let f_kind = builder.add_text_field("kind", STRING | STORED);
        let f_path_text = builder.add_text_field("path_text", jieba_indexed_only);
        let f_name_chars = builder.add_text_field("name_chars", cjk_chars_indexed_only.clone());
        let f_content_chars = builder.add_text_field("content_chars", cjk_chars_indexed_only);
        let f_name_prefixes =
            builder.add_text_field("name_prefixes", legacy_prefix_indexed_only.clone());
        let f_content_prefixes =
            builder.add_text_field("content_prefixes", legacy_prefix_indexed_only);
        let legacy_schema = builder.build();

        let index = Index::create_in_dir(index_dir.path(), legacy_schema)?;
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15_000_000)?;
        writer.add_document(doc!(
            f_path => r"D:\notes\northstar.md",
            f_name => "northstar.md",
            f_ext => "md",
            f_content => "legacy v1.3.0 schema v6 body",
            f_mtime => 1i64,
            f_size => 28u64,
            f_kind => "text",
            f_path_text => r"D:\notes\northstar.md",
            f_name_chars => "northstar.md",
            f_content_chars => "legacy v1.3.0 schema v6 body",
            f_name_prefixes => "northstar.md",
            f_content_prefixes => "legacy v1.3.0 schema v6 body",
        ))?;
        writer.commit()?;
        drop(writer);

        crate::meta::save_meta(
            index_dir.path(),
            &crate::meta::IndexMeta {
                schema_version: crate::meta::SCHEMA_VERSION,
                roots: vec![std::path::PathBuf::from(r"D:\notes")],
                usn_cursors: std::collections::HashMap::new(),
                active_generation: None,
                root_options: std::collections::HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;

        let searcher = Searcher::open(index_dir.path())?;
        let hits = searcher.search("north", 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, r"D:\notes\northstar.md");
        Ok(())
    }

    #[test]
    fn path_prefix_enforces_exact_directory_boundary_verbatim_unc_and_pagination() -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 20_000_000)?;

        let entries = [
            (r"D:\docs\a.md", 300u64),
            (r"\\?\D:\docs\sub\b.md", 200u64),
            (r"d:\DOCS\deep\c.md", 100u64),
            (r"D:\docs中文\leak_cn.md", 400u64),
            (r"D:\docs2\leak_num.md", 500u64),
            (r"D:\docs_archive\leak_under.md", 600u64),
            (r"\\?\D:\docs中文\leak_verbatim.md", 700u64),
            (r"\\server\share\docs\u1.md", 250u64),
            (r"\\?\UNC\SERVER\Share\docs\sub\u2.md", 150u64),
            (r"\\server\share\docs2\u_leak.md", 350u64),
        ];

        for (p, sz) in entries {
            let content = "统一检索标记 tokenmarker";
            writer.add_document(doc!(
                fields.path => p,
                fields.name => "doc.md",
                fields.ext => "md",
                fields.content => content,
                fields.mtime => 100i64,
                fields.size => sz,
                fields.kind => "text",
                fields.path_text => p,
                fields.name_chars => "doc.md",
                fields.content_chars => content,
                fields.name_prefixes => "doc.md",
                fields.content_prefixes => content,
            ))?;
        }
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        for variant in [
            r"D:\docs",
            r"D:\docs\",
            "D:/docs",
            "d:/DOCS/",
            r"\\?\D:\docs",
        ] {
            let page1 = searcher.search_paged_with_prefix(
                "tokenmarker",
                2,
                0,
                None,
                SortMode::SizeDesc,
                Some(variant),
            )?;
            assert_eq!(
                page1.total, 3,
                "前缀 {variant:?} 应严格匹配 D:\\docs 下的 3 个文件，排除兄弟目录"
            );
            assert_eq!(page1.hits.len(), 2);
            assert_eq!(page1.hits[0].path, r"D:\docs\a.md");
            assert_eq!(page1.hits[1].path, r"\\?\D:\docs\sub\b.md");

            let page2 = searcher.search_paged_with_prefix(
                "tokenmarker",
                2,
                2,
                None,
                SortMode::SizeDesc,
                Some(variant),
            )?;
            assert_eq!(page2.total, 3);
            assert_eq!(page2.hits.len(), 1);
            assert_eq!(page2.hits[0].path, r"d:\DOCS\deep\c.md");
        }

        // UNC 与 \\?\UNC\ 归一及兄弟目录隔离。
        let unc_page = searcher.search_paged_with_prefix(
            "tokenmarker",
            10,
            0,
            None,
            SortMode::SizeDesc,
            Some(r"\\server\share\docs"),
        )?;
        assert_eq!(unc_page.total, 2);
        assert_eq!(unc_page.hits[0].path, r"\\server\share\docs\u1.md");
        assert_eq!(
            unc_page.hits[1].path,
            r"\\?\UNC\SERVER\Share\docs\sub\u2.md"
        );

        // 真实临时目录索引：验证 docs vs docs中文 & docs_archive 在磁盘重建路径下同样严格隔离。
        let disk_index = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-pfx-").tempdir()?;
        let docs_dir = root.path().join("docs");
        let docs_sub = docs_dir.join("sub");
        let docs_cn = root.path().join("docs中文");
        let docs_arch = root.path().join("docs_archive");
        for dir in [&docs_sub, &docs_cn, &docs_arch] {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(docs_dir.join("one.md"), "shared_keyword")?;
        std::fs::write(docs_sub.join("two.md"), "shared_keyword")?;
        std::fs::write(docs_cn.join("three.md"), "shared_keyword")?;
        std::fs::write(docs_arch.join("four.md"), "shared_keyword")?;

        crate::rebuild_index(disk_index.path(), root.path())?;
        let disk_searcher = Searcher::open(disk_index.path())?;
        let docs_prefix_forward = docs_dir.to_string_lossy().replace('\\', "/");
        let p1 = disk_searcher.search_paged_with_prefix(
            "shared_keyword",
            1,
            0,
            None,
            SortMode::Relevance,
            Some(&docs_prefix_forward),
        )?;
        let p2 = disk_searcher.search_paged_with_prefix(
            "shared_keyword",
            1,
            1,
            None,
            SortMode::Relevance,
            Some(&docs_prefix_forward),
        )?;
        assert_eq!(p1.total, 2);
        assert_eq!(p2.total, 2);
        assert_eq!(p1.hits.len(), 1);
        assert_eq!(p2.hits.len(), 1);
        assert_ne!(p1.hits[0].path, p2.hits[0].path);
        for hit in p1.hits.iter().chain(p2.hits.iter()) {
            assert!(
                !hit.path.contains("docs中文") && !hit.path.contains("docs_archive"),
                "不应泄漏兄弟目录结果: {}",
                hit.path
            );
        }

        // `\\?\` 后紧跟多字节汉字时不发生 UTF-8 切串越界。
        let cjk_verbatim = searcher.search_paged_with_prefix(
            "tokenmarker",
            10,
            0,
            None,
            SortMode::Relevance,
            Some(r"\\?\中文目录"),
        )?;
        assert_eq!(cjk_verbatim.total, 0);

        Ok(())
    }

    #[test]
    fn preview_windows_computes_pdf_pages_and_strips_form_feeds_preserving_cjk_highlights()
    -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer(30_000_000)?;

        // 构造带 \x0C 分页符的多页 PDF（第 1 页命中、第 2 页命中、第 3 页空白跳过、第 4 页命中）
        let pdf_content = concat!(
            "第一页总览：北极星架构指标摘要。\x0C",
            "第二页正文：多语言检索与北极星延迟曲线分析。\x0C",
            "第三页附录：纯图表无关键词。\x0C",
            "第四页结论：北极星压测达标，并且同页再次提及北极星稳定性。"
        );
        writer.add_document(doc!(
            fields.path => r"D:\docs\architecture.pdf",
            fields.name => "architecture.pdf",
            fields.ext => "pdf",
            fields.content => pdf_content,
            fields.mtime => 1_700_000_000_000i64,
            fields.size => 4096u64,
            fields.kind => "text",
            fields.path_text => r"D:\docs\architecture.pdf",
            fields.name_chars => "",
            fields.content_chars => pdf_content,
            fields.name_prefixes => "architecture pdf",
            fields.content_prefixes => "",
        ))?;

        // 构造单窗内跨多个 \x0C 控制符的多字节中文文本文件，专门验证 \x0C 剥离后的字节偏移零错位
        let mixed_ff_text = "前置段落说明\x0C首段核心限流器设计\x0C\x0C次段核心限流器压测报告";
        writer.add_document(doc!(
            fields.path => r"D:\docs\raw_notes.txt",
            fields.name => "raw_notes.txt",
            fields.ext => "txt",
            fields.content => mixed_ff_text,
            fields.mtime => 1_700_000_000_000i64,
            fields.size => 512u64,
            fields.kind => "text",
            fields.path_text => r"D:\docs\raw_notes.txt",
            fields.name_chars => "",
            fields.content_chars => mixed_ff_text,
            fields.name_prefixes => "raw notes txt",
            fields.content_prefixes => "",
        ))?;

        // 构造 docx 与 image 文档：既不报行号也不报页码
        writer.add_document(doc!(
            fields.path => r"D:\docs\spec.docx",
            fields.name => "spec.docx",
            fields.ext => "docx",
            fields.content => "第一段\n第二段北极星方案",
            fields.mtime => 0i64,
            fields.size => 128u64,
            fields.kind => "text",
            fields.path_text => r"D:\docs\spec.docx",
            fields.name_chars => "",
            fields.content_chars => "第一段\n第二段北极星方案",
            fields.name_prefixes => "spec docx",
            fields.content_prefixes => "",
        ))?;
        writer.add_document(doc!(
            fields.path => r"D:\docs\shot.png",
            fields.name => "shot.png",
            fields.ext => "png",
            fields.content => "截图第一行\n截图第二行北极星面板",
            fields.mtime => 0i64,
            fields.size => 128u64,
            fields.kind => "image",
            fields.path_text => r"D:\docs\shot.png",
            fields.name_chars => "",
            fields.content_chars => "截图第一行\n截图第二行北极星面板",
            fields.name_prefixes => "shot png",
            fields.content_prefixes => "",
        ))?;
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        let pdf_detail = searcher
            .preview_windows(r"D:\docs\architecture.pdf", "北极星", 24)?
            .expect("pdf detail");
        assert_eq!(pdf_detail.match_count, 4);
        assert_eq!(pdf_detail.windows.len(), 3);
        assert_eq!(pdf_detail.windows[0].page, Some(1));
        assert_eq!(pdf_detail.windows[1].page, Some(2));
        assert_eq!(pdf_detail.windows[2].page, Some(4));
        assert!(pdf_detail.windows.iter().all(|w| w.line.is_none()));
        for win in &pdf_detail.windows {
            assert!(
                !win.snippet.contains('\x0C'),
                "PDF 窗口文本必须剔除 \\x0C: {:?}",
                win.snippet
            );
            assert!(!win.highlighted.is_empty());
            for r in &win.highlighted {
                assert_eq!(&win.snippet[r.clone()], "北极星");
            }
        }

        let ff_txt = searcher
            .preview_windows(r"D:\docs\raw_notes.txt", "限流器", 24)?
            .expect("txt with form feeds");
        assert_eq!(ff_txt.windows.len(), 1);
        let win = &ff_txt.windows[0];
        assert!(!win.snippet.contains('\x0C'));
        assert_eq!(win.line, Some(1));
        assert_eq!(win.page, None);
        assert_eq!(win.highlighted.len(), 2);
        for r in &win.highlighted {
            assert_eq!(&win.snippet[r.clone()], "限流器");
        }

        let docx_detail = searcher
            .preview_windows(r"D:\docs\spec.docx", "北极星", 24)?
            .expect("docx detail");
        assert_eq!(docx_detail.windows[0].line, None);
        assert_eq!(docx_detail.windows[0].page, None);

        let img_detail = searcher
            .preview_windows(r"D:\docs\shot.png", "北极星", 24)?
            .expect("image detail");
        assert_eq!(img_detail.windows[0].line, None);
        assert_eq!(img_detail.windows[0].page, None);

        Ok(())
    }

    #[test]
    fn preview_windows_filename_only_match_returns_leading_fallback_window() -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer(30_000_000)?;

        writer.add_document(doc!(
            fields.path => r"D:\repo\src\rate_limiter.rs",
            fields.name => "rate_limiter.rs",
            fields.ext => "rs",
            fields.content => "pub struct TokenBucket {\n    capacity: usize,\n}\n",
            fields.mtime => 0i64,
            fields.size => 64u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\src\rate_limiter.rs",
            fields.name_chars => "",
            fields.content_chars => "",
            fields.name_prefixes => "rate limiter rs",
            fields.content_prefixes => "pub struct tokenbucket capacity usize",
        ))?;
        writer.add_document(doc!(
            fields.path => r"D:\repo\docs\quarterly_budget.pdf",
            fields.name => "quarterly_budget.pdf",
            fields.ext => "pdf",
            fields.content => "封面与财务说明\x0C附录明细表",
            fields.mtime => 0i64,
            fields.size => 128u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\docs\quarterly_budget.pdf",
            fields.name_chars => "",
            fields.content_chars => "封面与财务说明\x0C附录明细表",
            fields.name_prefixes => "quarterly budget pdf",
            fields.content_prefixes => "",
        ))?;
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        let code_fallback = searcher
            .preview_windows(r"D:\repo\src\rate_limiter.rs", "rate_limiter", 24)?
            .expect("code filename-only fallback");
        assert_eq!(code_fallback.match_count, 0);
        assert_eq!(code_fallback.windows.len(), 1);
        assert!(code_fallback.windows[0].highlighted.is_empty());
        assert_eq!(code_fallback.windows[0].line, Some(1));
        assert_eq!(code_fallback.windows[0].page, None);
        assert!(code_fallback.windows[0].snippet.contains("TokenBucket"));

        let pdf_fallback = searcher
            .preview_windows(r"D:\repo\docs\quarterly_budget.pdf", "quarterly", 24)?
            .expect("pdf filename-only fallback");
        assert_eq!(pdf_fallback.match_count, 0);
        assert_eq!(pdf_fallback.windows.len(), 1);
        assert!(pdf_fallback.windows[0].highlighted.is_empty());
        assert_eq!(pdf_fallback.windows[0].line, None);
        assert_eq!(pdf_fallback.windows[0].page, Some(1));
        assert!(!pdf_fallback.windows[0].snippet.contains('\x0C'));

        assert!(
            searcher
                .preview_windows(r"D:\repo\src\nonexistent.rs", "rate", 24)?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn preview_windows_char_offset_round_trips_with_read_indexed_content_chunk() -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer(30_000_000)?;

        // 1) 多段中英混排长源码：验证 total_chars 与各窗口 char_offset -> read_indexed_content_chunk 零误差对齐
        let mut code_lines = vec![
            "// 头部注释：初始化配置模块".to_string(),
            "pub fn stage_one() { let marker = \"北极星锚点\"; }".to_string(),
        ];
        while code_lines.len() < 45 {
            code_lines.push(format!(
                "// line {:03}: 中英混排填充段落 padding_segment_data 指标监控流水",
                code_lines.len() + 1
            ));
        }
        code_lines.push("pub fn stage_two() { println!(\"第二段 北极星锚点 触发\"); }".to_string());
        while code_lines.len() < 90 {
            code_lines.push(format!(
                "// line {:03}: 尾部填充段落 trailing_buffer_check 状态巡检记录",
                code_lines.len() + 1
            ));
        }
        code_lines
            .push("pub fn stage_three() { println!(\"第三段 北极星锚点 收尾\"); }".to_string());
        let code_body = code_lines.join("\n");

        writer.add_document(doc!(
            fields.path => r"D:\repo\src\stages.rs",
            fields.name => "stages.rs",
            fields.ext => "rs",
            fields.content => code_body.as_str(),
            fields.mtime => 1_700_000_000_000i64,
            fields.size => code_body.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\src\stages.rs",
            fields.name_chars => "",
            fields.content_chars => code_body.as_str(),
            fields.name_prefixes => "stages rs",
            fields.content_prefixes => code_body.as_str(),
        ))?;

        // 2) 带 \x0C 分页符的多页 PDF：验证跨页窗口 char_offset 直达目标页正文开头，无前页残留或前导 \x0C
        let pdf_body = concat!(
            "封面与目录：2026 年度系统稳定性白皮书，含北极星锚点总览。\x0C",
            "第二页空白填充：本页仅展示拓扑示意图，不含检索词。\x0C",
            "第三页核心方案：多路 RRF 检索与北极星锚点分块直跳协议详解。\x0C",
            "第四页压测数据：北极星锚点 P99 延迟低于 5ms。"
        );
        writer.add_document(doc!(
            fields.path => r"D:\repo\docs\whitepaper.pdf",
            fields.name => "whitepaper.pdf",
            fields.ext => "pdf",
            fields.content => pdf_body,
            fields.mtime => 1_700_000_000_000i64,
            fields.size => pdf_body.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\docs\whitepaper.pdf",
            fields.name_chars => "",
            fields.content_chars => pdf_body,
            fields.name_prefixes => "whitepaper pdf",
            fields.content_prefixes => "",
        ))?;
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        let code_detail = searcher
            .preview_windows(r"D:\repo\src\stages.rs", "北极星锚点", 8)?
            .expect("code preview detail");
        assert_eq!(code_detail.total_chars, code_body.chars().count());
        assert_eq!(code_detail.windows.len(), 3);
        assert_eq!(code_detail.windows[0].char_offset, 0);
        assert!(code_detail.windows[1].char_offset > 0);
        assert!(code_detail.windows[2].char_offset > code_detail.windows[1].char_offset);
        for (idx, win) in code_detail.windows.iter().enumerate() {
            let win_chars = win.snippet.chars().count();
            let chunk = searcher
                .read_indexed_content_chunk(r"D:\repo\src\stages.rs", win.char_offset, win_chars)?
                .expect("chunk at char_offset");
            assert_eq!(
                chunk.content, win.snippet,
                "源码窗口 #{idx} 的 char_offset 传给 read_indexed_content_chunk 应逐字符吻合"
            );
        }

        let pdf_detail = searcher
            .preview_windows(r"D:\repo\docs\whitepaper.pdf", "北极星锚点", 8)?
            .expect("pdf preview detail");
        assert_eq!(pdf_detail.total_chars, pdf_body.chars().count());
        assert_eq!(pdf_detail.windows.len(), 3);
        assert_eq!(pdf_detail.windows[0].page, Some(1));
        assert_eq!(pdf_detail.windows[1].page, Some(3));
        assert_eq!(pdf_detail.windows[2].page, Some(4));
        for (idx, win) in pdf_detail.windows.iter().enumerate() {
            let win_chars = win.snippet.chars().count();
            let chunk = searcher
                .read_indexed_content_chunk(
                    r"D:\repo\docs\whitepaper.pdf",
                    win.char_offset,
                    win_chars,
                )?
                .expect("pdf chunk at char_offset");
            assert_eq!(
                chunk.content, win.snippet,
                "PDF 窗口 #{idx} (page {:?}) 的 char_offset 应直达该页正文起点",
                win.page
            );
        }

        Ok(())
    }

    #[test]
    fn search_paged_with_filters_computes_first_line_first_page_and_excludes() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-filt-").tempdir()?;
        let src = root.path().join("src");
        let tests_dir = root.path().join("tests");
        std::fs::create_dir_all(&src)?;
        std::fs::create_dir_all(&tests_dir)?;

        std::fs::write(
            src.join("lib.rs"),
            "line1\nline2\nfn anchor_hit() {}\nline4\n",
        )?;
        std::fs::write(src.join("dump.csv"), "col\nanchor_hit\n")?;
        std::fs::write(tests_dir.join("unit.rs"), "fn anchor_hit() {}")?;
        // 构造一页含 \x0C 分页符的文本（直接模拟分页文档）检验 first_page=2。
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 20 * 1024 * 1024)?;
        let pdf_body = "Page1 filler\n\x0C\nPage2 anchor_hit here";
        writer.add_document(doc!(
            fields.path => r"D:\repo\docs\manual.pdf",
            fields.name => "manual.pdf",
            fields.ext => "pdf",
            fields.content => pdf_body,
            fields.mtime => 1_700_000_000_000i64,
            fields.size => 128u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\docs\manual.pdf",
            fields.name_chars => "manual.pdf",
            fields.content_chars => pdf_body,
            fields.name_prefixes => "manual.pdf",
            fields.content_prefixes => pdf_body,
        ))?;
        writer.commit()?;
        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let ram_searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };
        let pdf_hits = ram_searcher.search("anchor_hit", 5)?;
        assert_eq!(pdf_hits.len(), 1);
        assert_eq!(pdf_hits[0].first_line, None);
        assert_eq!(pdf_hits[0].first_page, Some(2));

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        let tests_str = tests_dir.to_string_lossy();
        let page = searcher.search_paged_with_filters(
            "anchor_hit",
            10,
            0,
            SortMode::Relevance,
            SearchFilters {
                exclude_exts: Some(&["csv"]),
                exclude_paths: Some(&[tests_str.as_ref()]),
                ..SearchFilters::default()
            },
        )?;
        assert_eq!(page.total, 1);
        assert_eq!(page.hits.len(), 1);
        assert!(page.hits[0].path.ends_with("lib.rs"));
        assert_eq!(page.hits[0].first_line, Some(3));
        assert_eq!(page.hits[0].first_page, None);
        Ok(())
    }

    #[test]
    fn resilient_query_handles_code_symbols_ipv6_and_redis_keys() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-resilient-")
            .tempdir()?;
        std::fs::write(
            root.path().join("ops.go"),
            r#"package ops
// XADD {billing}:ledger transport switch
// envoy ipv6 2605:52c0:2:872::1
func wire() {
    _ = NewSSUserAuthHandler(nil, cfg)
    r.GET("/health", healthHandler)
}
"#,
        )?;
        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open_manual_reload(index_dir.path())?;

        for q in [
            "billing:ledger",
            "2605:52c0:2:872",
            "{billing} ledger",
            "NewSSUserAuthHandler(nil",
            "r.GET(\"/health\"",
        ] {
            let hits = searcher.search(q, 5)?;
            assert_eq!(hits.len(), 1, "查询 {q:?} 应容错命中 ops.go");
            assert!(hits[0].path.ends_with("ops.go"));
        }

        // 纯标点应安全返回 0 命中而非报错
        assert!(searcher.search(":::", 5)?.is_empty());

        // 显式内联过滤器语法错误仍必须严格报错
        assert!(searcher.search("mtime:>abc", 5).is_err());
        assert!(searcher.search("size:>10tb", 5).is_err());
        Ok(())
    }

    #[test]
    fn preview_and_read_chunk_accept_both_verbatim_and_plain_paths() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-pathnorm-")
            .tempdir()?;
        let file = root.path().join("note.md");
        std::fs::write(&file, "第一行内容 path_norm_probe\n第二行正文")?;
        let canon_root = root.path().canonicalize()?;
        crate::rebuild_index(index_dir.path(), &canon_root)?;

        let searcher = Searcher::open_manual_reload(index_dir.path())?;
        let hits = searcher.search("path_norm_probe", 5)?;
        assert_eq!(hits.len(), 1);
        let verbatim = &hits[0].path;
        let plain = crate::display_path(verbatim);

        for candidate in [verbatim.as_str(), plain.as_str()] {
            let p1 = searcher.preview(candidate, "path_norm_probe")?;
            assert!(
                p1.as_ref()
                    .is_some_and(|h| h.snippet.contains("path_norm_probe"))
            );
            let p2 = searcher.preview_windows(candidate, "path_norm_probe", 3)?;
            assert!(p2.as_ref().is_some_and(|d| d.match_count >= 1));
            let c = searcher.read_indexed_content_chunk(candidate, 0, 50)?;
            assert!(
                c.as_ref()
                    .is_some_and(|ch| ch.content.contains("path_norm_probe"))
            );
        }
        Ok(())
    }

    #[test]
    fn red_srch_01_eliminates_operator_recall_cliff_odd_cjk_path_kana_hangul_and_trailing_space()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-srch01-").tempdir()?;

        let finance_dir = root.path().join("财务制度");
        std::fs::create_dir_all(&finance_dir)?;
        write_minimal_office_zip(
            &finance_dir.join("2026财务报销规范_终版.docx"),
            "word/document.xml",
            "<w:document><w:body><w:p><w:t>差旅报销审批与网关 /v1/domains 接口路由说明</w:t></w:p></w:body></w:document>",
        )?;
        std::fs::write(
            finance_dir.join("废弃旧规.md"),
            "差旅报销旧版草稿，已废弃。",
        )?;
        std::fs::write(
            root.path().join("worker.rs"),
            "pub struct BillingProjectionWorker {\n    pub batch_size: usize,\n}\n",
        )?;
        std::fs::write(
            root.path().join("billing_exact.rs"),
            "pub mod billing {\n    pub fn run_worker() {}\n}\n",
        )?;
        std::fs::write(
            root.path().join("これはテストです.md"),
            "東京メトロの路線図とシステム設計",
        )?;
        std::fs::write(
            root.path().join("kr_guide.md"),
            "한국어 검색 엔진 아키텍처 테스트 문서",
        )?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 1) 操作符 / 标点组合查询保持完整拼音、单汉字、跨词子串召回，不再掉回裸 Jieba 0 命中
        for q in [
            "bxgf ext:docx",
            "bxgf ext:DOCX",
            "bxgf mtime:>2020-01-01",
            "报 -废弃",
            "旅报 /v1/domains",
            "path:财务报",
        ] {
            let hits = searcher.search(q, 10)?;
            assert!(
                hits.iter()
                    .any(|h| h.path.ends_with("2026财务报销规范_终版.docx")),
                "查询 {q:?} 应稳定命中 2026财务报销规范_终版.docx，实际: {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
            assert!(
                !hits.iter().any(|h| h.path.ends_with("废弃旧规.md"))
                    || (!q.contains("-废弃")
                        && !q.contains("ext:")
                        && !q.contains("/v1/domains")
                        && !q.contains("path:财务报")),
                "查询 {q:?} 不应误带被排除文件"
            );
        }

        // 2) 日文假名 / 韩文谚文带操作符与 path: 子串均一致命中
        for (q, expected) in [
            ("メトロ mtime:>2020-01-01", "これはテストです.md"),
            ("テスト -废弃", "これはテストです.md"),
            ("path:テスト", "これはテストです.md"),
            ("\"東京 メトロ\"", "これはテストです.md"),
            ("한국어 mtime:>2020-01-01", "kr_guide.md"),
            ("\"한국어 검색\"", "kr_guide.md"),
        ] {
            let hits = searcher.search(q, 10)?;
            assert!(
                hits.iter().any(|h| h.path.ends_with(expected)),
                "多语种查询 {q:?} 应命中 {expected}，实际: {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
        }

        // 3) 末尾空格与非末词前缀单调无断崖，且精确词排在前缀命中之前
        for q in ["Billing", "Billing ", "Billing bat", "Billing batch"] {
            let hits = searcher.search(q, 10)?;
            assert!(
                hits.iter().any(|h| h.path.ends_with("worker.rs")),
                "查询 {q:?} 不应发生前缀断崖漏掉 BillingProjectionWorker: {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
        }
        let ranked = searcher.search("billing ", 10)?;
        assert!(
            ranked[0].path.ends_with("billing_exact.rs"),
            "精确词命中应比前缀命中获得更高排序权重: {:?}",
            ranked.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        Ok(())
    }

    #[test]
    fn red_srch_02_jieba_compound_position_lattice_matches_cross_boundary_phrases() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-srch02-").tempdir()?;

        let pku_dir = root.path().join("北京大学");
        std::fs::create_dir_all(&pku_dir)?;
        std::fs::write(
            pku_dir.join("报告.md"),
            "第一行导言\n合作方为北京大学 api 网关团队；同期对标中等技术学校 report 评测基线。",
        )?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for q in [
            "\"北京 大学\"",
            "\"北京大学 api\"",
            "\"大学 api\"",
            "text:\"大学 api\"",
            "\"技术 学校\"",
            "\"技术学校 report\"",
            "\"学校 report\"",
            r#"path:"大学\报告""#,
        ] {
            let hits = searcher.search(q, 10)?;
            assert_eq!(
                hits.len(),
                1,
                "跨复合词边界精确短语查询 {q:?} 必须 100% 命中 报告.md"
            );
        }

        // 同时验证流式短语定位器 collect_content_match_ranges 不被重叠复合词打断
        let sample = "合作方为北京大学 api 网关与技术学校 report 报告";
        let r1 = collect_content_match_ranges(sample, "\"大学 api\"")?;
        assert_eq!(
            r1.iter().map(|r| &sample[r.clone()]).collect::<Vec<_>>(),
            vec!["大学 api"]
        );
        let r2 = collect_content_match_ranges(sample, "\"学校 report\"")?;
        assert_eq!(
            r2.iter().map(|r| &sample[r.clone()]).collect::<Vec<_>>(),
            vec!["学校 report"]
        );

        Ok(())
    }

    #[test]
    fn red_srch_03_prevents_silent_query_parser_hijacking_on_code_sql_k8s_and_exponents()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-srch03-").tempdir()?;

        std::fs::write(
            root.path().join("types.rs"),
            concat!(
                "pub struct Entry {\n",
                "    pub size: u64,\n",
                "    pub mtime: i64,\n",
                "    pub ext: String,\n",
                "    pub content: String,\n",
                "    pub content_chars: usize,\n",
                "}\n",
                "pub fn check(path: &Path, text: &str) -> i32 {\n",
                "    // launch via: code --goto file:10\n",
                "    return -1;\n",
                "}\n",
            ),
        )?;
        std::fs::write(
            root.path().join("schema.sql"),
            "CREATE TABLE IF NOT EXISTS users (id BIGINT NOT NULL, quota INT DEFAULT -1);\n",
        )?;
        std::fs::write(
            root.path().join("deploy.yaml"),
            "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: anygate\n",
        )?;
        std::fs::write(
            root.path().join("NOTES.md"),
            "Git commit HEAD^2 scales bucket to 2^10 slots and polynomial x^0 term.\n",
        )?;
        std::fs::write(
            root.path().join("decoy_head.md"),
            "Git commit HEAD^1 without exponent two.\n",
        )?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        for (q, expected) in [
            ("size: u64", "types.rs"),
            ("mtime: i64", "types.rs"),
            ("path: &Path", "types.rs"),
            ("text: &str", "types.rs"),
            ("content: String", "types.rs"),
            ("pub ext: String", "types.rs"),
            ("content_chars: usize", "types.rs"),
            ("code --goto", "types.rs"),
            ("return -1", "types.rs"),
            ("CREATE TABLE users NOT NULL", "schema.sql"),
            ("IF NOT EXISTS users", "schema.sql"),
            ("kind: Deployment", "deploy.yaml"),
            ("kind:Deployment", "deploy.yaml"),
            ("name: anygate", "deploy.yaml"),
            ("name:anygate", "deploy.yaml"),
            ("ext:MD slots", "NOTES.md"),
            ("ext:.MD slots", "NOTES.md"),
            ("2^10", "NOTES.md"),
            ("x^0", "NOTES.md"),
        ] {
            let hits = searcher.search(q, 10)?;
            assert!(
                hits.iter().any(|h| h.path.ends_with(expected)),
                "查询 {q:?} 应命中 {expected}，不被语法劫持: {:?}",
                hits.iter().map(|h| &h.path).collect::<Vec<_>>()
            );
        }

        // HEAD^2 必须同时要求 "head" 与 "2"，绝不能被 BoostQuery 吃掉 "^2" 误命中只有 HEAD^1 的 decoy_head.md
        let head2_hits = searcher.search("HEAD^2", 10)?;
        assert_eq!(head2_hits.len(), 1);
        assert!(head2_hits[0].path.ends_with("NOTES.md"));

        // 孤立星号分隔线 `* * *` 不得变成 AllQuery 全表扫描，必须安全返回 0 命中
        assert!(searcher.search("* * *", 10)?.is_empty());

        Ok(())
    }

    #[test]
    fn red_srch_04_heteronym_budget_and_short_ascii_non_last_word_anti_false_positive() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-srch04-").tempdir()?;

        write_minimal_office_zip(
            &root.path().join("长途调度银行对账单.xlsx"),
            "xl/sharedStrings.xml",
            "<sst><si><t>银企直连对账明细</t></si></sst>",
        )?;
        write_minimal_office_zip(
            &root.path().join("年度重大会计行业报告.docx"),
            "word/document.xml",
            "<w:document><w:body><w:p><w:t>宏观数据综述</w:t></w:p></w:body></w:document>",
        )?;
        write_minimal_office_zip(
            &root.path().join("2026公司报销规范.docx"),
            "word/document.xml",
            "<w:document><w:body><w:p><w:t>员工差旅费用报销规定</w:t></w:p></w:body></w:document>",
        )?;
        std::fs::write(
            root.path().join("检索架构设计.md"),
            "倒排索引与分词存储架构说明",
        )?;
        std::fs::write(
            root.path().join("go_服务开发规范.md"),
            "服务分层与错误处理规范",
        )?;
        std::fs::write(root.path().join("js_前端架构.md"), "组件状态管理架构")?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 1) 前序多音字不挤占后段多音字路径预算
        for (q, expected) in [
            ("yinhang", "长途调度银行对账单.xlsx"),
            ("yhdzd", "长途调度银行对账单.xlsx"),
            ("hangye", "年度重大会计行业报告.docx"),
            ("hybg", "年度重大会计行业报告.docx"),
        ] {
            let hits = searcher.search(q, 10)?;
            assert_eq!(hits.len(), 1, "查询 {q:?} 应唯一命中 {expected}");
            assert!(hits[0].path.ends_with(expected));
        }

        // 2) 非末词 1~2 字母英文词（如 "go 规范"、"js 架构"）不得假阳性召回 "公[gong]" 或 "检索[js]"
        let go_spec = searcher.search("go 规范", 10)?;
        assert_eq!(go_spec.len(), 1, "go 规范不应误召回 2026公司报销规范.docx");
        assert!(go_spec[0].path.ends_with("go_服务开发规范.md"));

        let js_arch = searcher.search("js 架构", 10)?;
        assert_eq!(js_arch.len(), 1, "js 架构不应误召回 检索架构设计.md");
        assert!(js_arch[0].path.ends_with("js_前端架构.md"));

        // 3) 单词输入 "go"、完整全拼 "gong" / "gong 规范"、首字母缩写 "gs" 照常命中
        assert!(
            searcher
                .search("go", 10)?
                .iter()
                .any(|h| h.path.ends_with("go_服务开发规范.md"))
        );
        for valid_py in ["gong", "gong 规范", "gs"] {
            let hits = searcher.search(valid_py, 10)?;
            assert!(
                hits.iter()
                    .any(|h| h.path.ends_with("2026公司报销规范.docx")),
                "合法拼音查询 {valid_py:?} 仍应命中 2026公司报销规范.docx"
            );
        }

        Ok(())
    }

    #[test]
    fn red_srch_06_anchors_ipynb_single_page_pdf_colon_symbols_cooccurrence_and_pdf_tail_ff()
    -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 30_000_000)?;

        // (a) .ipynb：拼接 cells[].source 不应报告虚假 JSON 行号
        let nb_body = "# Cell 1\n\nimport torch\nx = notebook_target_anchor()\n";
        writer.add_document(doc!(
            fields.path => r"D:\repo\exp.ipynb",
            fields.name => "exp.ipynb",
            fields.ext => "ipynb",
            fields.content => nb_body,
            fields.mtime => 1i64,
            fields.size => 64u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\exp.ipynb",
            fields.name_chars => "exp.ipynb",
            fields.content_chars => nb_body,
            fields.name_prefixes => "exp ipynb",
            fields.content_prefixes => nb_body,
        ))?;

        // (b) 单页 PDF（不含 \x0C）：仍必须返回 first_page = Some(1) 与 window.page = Some(1)
        let single_pdf = "Single page executive summary with single_pdf_beacon.";
        writer.add_document(doc!(
            fields.path => r"D:\repo\one_page.pdf",
            fields.name => "one_page.pdf",
            fields.ext => "pdf",
            fields.content => single_pdf,
            fields.mtime => 1i64,
            fields.size => 64u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\one_page.pdf",
            fields.name_chars => "one_page.pdf",
            fields.content_chars => single_pdf,
            fields.name_prefixes => "one page pdf",
            fields.content_prefixes => single_pdf,
        ))?;

        // (c) 含 `:` 代码符号 / Rust `::` / IPv6 + (e) 词首边界防 s«cat»ter 误高亮
        let rust_code = concat!(
            "// line 1: scatter helper note\n",
            "// line 2: redis billing:ledger and ipv6 2605:52c0:2:872::1\n",
            "pub fn cat() {\n",
            "    let _ = Searcher::open(Path::new(\".\"));\n",
            "}\n",
        );
        writer.add_document(doc!(
            fields.path => r"D:\repo\src\cat.rs",
            fields.name => "cat.rs",
            fields.ext => "rs",
            fields.content => rust_code,
            fields.mtime => 1i64,
            fields.size => rust_code.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\src\cat.rs",
            fields.name_chars => "cat.rs",
            fields.content_chars => rust_code,
            fields.name_prefixes => "cat rs",
            fields.content_prefixes => rust_code,
        ))?;

        // (d) >128 KB 长源码多词 AND 防首词高频劫持：前 140 KB 布满 50 个 `fn filler_xx()`，
        // 真实共现 `pub fn preview_windows()` 在第 260 行（>140 KB）
        let mut big_rs_lines = Vec::with_capacity(265);
        for ln in 1..260 {
            if ln % 5 == 0 {
                big_rs_lines.push(format!(
                    "fn filler_routine_{ln:03}() {{ let pad = \"{}\"; }}",
                    "x".repeat(620)
                ));
            } else {
                big_rs_lines.push(format!("// line {ln:03}: {}", "p".repeat(620)));
            }
        }
        assert_eq!(big_rs_lines.len(), 259);
        big_rs_lines.push(
            "pub fn preview_windows(&self, max_windows: usize) { /* cooccurrence target */ }"
                .to_string(),
        ); // line 260
        let big_rs = big_rs_lines.join("\n");
        assert!(big_rs.len() > SNIPPET_SCAN_MAX_BYTES + 16 * 1024);

        writer.add_document(doc!(
            fields.path => r"D:\repo\src\big_engine.rs",
            fields.name => "big_engine.rs",
            fields.ext => "rs",
            fields.content => big_rs.as_str(),
            fields.mtime => 1i64,
            fields.size => big_rs.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\src\big_engine.rs",
            fields.name_chars => "big_engine.rs",
            fields.content_chars => big_rs.as_str(),
            fields.name_prefixes => "big engine rs",
            fields.content_prefixes => big_rs.as_str(),
        ))?;

        // (e) 多页 PDF 最后一个命中位于第 2 页、第 3 页无命中但紧邻：窗口必须在第 2 页末尾 \x0C 截断
        let three_page_pdf = concat!(
            "Page1 intro text.\x0C",
            "Page2 hit tail_pdf_keyword right before break.\x0C",
            "Page3 trailing appendix MUST_NOT_BLEED_INTO_PAGE2_WINDOW."
        );
        writer.add_document(doc!(
            fields.path => r"D:\repo\three_page.pdf",
            fields.name => "three_page.pdf",
            fields.ext => "pdf",
            fields.content => three_page_pdf,
            fields.mtime => 1i64,
            fields.size => three_page_pdf.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\repo\three_page.pdf",
            fields.name_chars => "three_page.pdf",
            fields.content_chars => three_page_pdf,
            fields.name_prefixes => "three page pdf",
            fields.content_prefixes => three_page_pdf,
        ))?;
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(Vec::new()),
        };

        // (a) .ipynb 不报虚假行号或页码
        let nb_hits = searcher.search("notebook_target_anchor", 5)?;
        assert_eq!(nb_hits.len(), 1);
        assert_eq!(nb_hits[0].first_line, None);
        assert_eq!(nb_hits[0].first_page, None);
        let nb_prev = searcher
            .preview_windows(r"D:\repo\exp.ipynb", "notebook_target_anchor", 4)?
            .unwrap();
        assert_eq!(nb_prev.windows[0].line, None);
        assert_eq!(nb_prev.windows[0].page, None);

        // (b) 单页 PDF 返回 first_page = Some(1)
        let pdf1_hits = searcher.search("single_pdf_beacon", 5)?;
        assert_eq!(pdf1_hits.len(), 1);
        assert_eq!(pdf1_hits[0].first_line, None);
        assert_eq!(pdf1_hits[0].first_page, Some(1));
        let pdf1_prev = searcher
            .preview_windows(r"D:\repo\one_page.pdf", "single_pdf_beacon", 4)?
            .unwrap();
        assert_eq!(pdf1_prev.windows[0].page, Some(1));

        // (c) 含 `:` 代码符号保留精准 first_line 与高亮
        for (q, expected_line) in [
            ("Searcher::open", 4usize),
            ("billing:ledger", 2usize),
            ("2605:52c0:2:872", 2usize),
        ] {
            let hits = searcher.search(q, 5)?;
            assert_eq!(hits.len(), 1, "query={q}");
            assert_eq!(hits[0].first_line, Some(expected_line), "query={q}");
            assert!(!hits[0].highlighted.is_empty(), "query={q} 摘要应有高亮");
            let pw = searcher
                .preview_windows(r"D:\repo\src\cat.rs", q, 4)?
                .unwrap();
            assert!(
                pw.match_count >= 2,
                "query={q} preview_windows 应保留匹配项"
            );
            assert_eq!(pw.windows[0].line, Some(expected_line));
        }

        // (e) `literal_prefix_ranges` 词首边界 + 多词同时高亮（"fn cat" 不误高亮 "scatter"）
        assert_eq!(
            literal_prefix_ranges("// scatter\npub fn cat()", "cat")
                .into_iter()
                .map(|r| &"// scatter\npub fn cat()"[r])
                .collect::<Vec<_>>(),
            vec!["cat"]
        );
        let cat_hits = searcher.search("fn cat", 5)?;
        assert_eq!(cat_hits.len(), 1);
        assert_eq!(cat_hits[0].first_line, Some(3));
        let hl_tokens: Vec<&str> = cat_hits[0]
            .highlighted
            .iter()
            .map(|r| &cat_hits[0].snippet[r.clone()])
            .collect();
        assert!(
            hl_tokens.contains(&"fn") && hl_tokens.contains(&"cat"),
            "多词查询摘要应同时高亮 fn 与 cat，且不误伤 scatter，实际: {hl_tokens:?}"
        );
        assert_eq!(
            hl_tokens.iter().filter(|&&s| s == "cat").count(),
            1,
            "scatter 中的 cat 子串不得被高亮: {hl_tokens:?}"
        );

        // (d) >128 KB 多词共现锚定第 260 行，不被前 50 个高频 `fn` 劫持
        let co_hits = searcher.search("fn preview_windows", 5)?;
        assert_eq!(co_hits.len(), 1);
        assert_eq!(co_hits[0].first_line, Some(260));
        assert!(
            co_hits[0].snippet.contains("preview_windows") && !co_hits[0].highlighted.is_empty(),
            ">128 KB 共现命中摘要必须对齐到第 260 行并高亮: {:?}",
            co_hits[0].snippet
        );
        let co_prev = searcher
            .preview_windows(r"D:\repo\src\big_engine.rs", "fn preview_windows", 8)?
            .unwrap();
        assert_eq!(
            co_prev.windows[0].line,
            Some(260),
            "主预览窗应优先展示多词共现的第 260 行，而非第 1 个高频 fn"
        );

        // (e) 多页 PDF 最后一个命中窗口也在当前页末尾 \x0C 截断，零跨页泄漏与 char_offset 漂移
        let p3_prev = searcher
            .preview_windows(r"D:\repo\three_page.pdf", "tail_pdf_keyword", 4)?
            .unwrap();
        assert_eq!(p3_prev.windows.len(), 1);
        assert_eq!(p3_prev.windows[0].page, Some(2));
        assert!(
            !p3_prev.windows[0]
                .snippet
                .contains("MUST_NOT_BLEED_INTO_PAGE2_WINDOW"),
            "PDF 末尾命中窗口必须在当页 \\x0C 截断，不得跨入第 3 页: {:?}",
            p3_prev.windows[0].snippet
        );
        let chunk = searcher
            .read_indexed_content_chunk(
                r"D:\repo\three_page.pdf",
                p3_prev.windows[0].char_offset,
                p3_prev.windows[0].snippet.chars().count(),
            )?
            .unwrap();
        assert_eq!(chunk.content, p3_prev.windows[0].snippet);

        Ok(())
    }

    #[test]
    fn p1_hardening_unc_guard_sensitive_filter_window_query_caps_zero_limit_and_relative_paths()
    -> Result<()> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 30_000_000)?;

        // 1) 超长无换行单行连续命中文本（10_000 词连续相邻，归一化合并为单条 ~60 KB 命中区间）
        let minified = "tok ".repeat(12_000);
        writer.add_document(doc!(
            fields.path => r"D:\workspace\app\src\bundle.js",
            fields.name => "bundle.js",
            fields.ext => "js",
            fields.content => minified.as_str(),
            fields.mtime => 1i64,
            fields.size => minified.len() as u64,
            fields.kind => "text",
            fields.path_text => r"D:\workspace\app\src\bundle.js",
            fields.name_chars => "",
            fields.content_chars => "",
            fields.name_prefixes => "bundle js",
            fields.content_prefixes => minified.as_str(),
        ))?;
        writer.add_document(doc!(
            fields.path => r"D:\workspace\app\tests\integration.rs",
            fields.name => "integration.rs",
            fields.ext => "rs",
            fields.content => "shared_rel_filter_probe",
            fields.mtime => 1i64,
            fields.size => 32u64,
            fields.kind => "text",
            fields.path_text => r"D:\workspace\app\tests\integration.rs",
            fields.name_chars => "",
            fields.content_chars => "",
            fields.name_prefixes => "integration rs",
            fields.content_prefixes => "shared_rel_filter_probe",
        ))?;
        writer.add_document(doc!(
            fields.path => r"D:\workspace\app\my_tests\keep_me.rs",
            fields.name => "keep_me.rs",
            fields.ext => "rs",
            fields.content => "shared_rel_filter_probe",
            fields.mtime => 1i64,
            fields.size => 32u64,
            fields.kind => "text",
            fields.path_text => r"D:\workspace\app\my_tests\keep_me.rs",
            fields.name_chars => "",
            fields.content_chars => "",
            fields.name_prefixes => "keep me rs",
            fields.content_prefixes => "shared_rel_filter_probe",
        ))?;
        // 模拟遗留敏感文档
        writer.add_document(doc!(
            fields.path => r"D:\workspace\app\.env.production",
            fields.name => ".env.production",
            fields.ext => "production",
            fields.content => "shared_rel_filter_probe secret_val",
            fields.mtime => 1i64,
            fields.size => 32u64,
            fields.kind => "text",
            fields.path_text => r"D:\workspace\app\.env.production",
            fields.name_chars => "",
            fields.content_chars => "",
            fields.name_prefixes => "env production",
            fields.content_prefixes => "shared_rel_filter_probe secret_val",
        ))?;
        writer.commit()?;

        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
        parser.set_conjunction_by_default();
        let searcher = Searcher {
            reader: index.reader()?,
            parser,
            fields,
            index_dir: None,
            registered_roots: std::sync::RwLock::new(vec![PathBuf::from(r"D:\workspace\app")]),
        };

        // P1-13: 未注册远程 UNC 禁止触发磁盘 canonicalize（即使传入不可达 TEST-NET IP 也瞬间纯内存返回）
        assert!(!searcher.can_touch_filesystem_for_path(r"\\192.0.2.1\share\secret.txt"));
        assert!(!searcher.can_touch_filesystem_for_path("//192.0.2.1/share/secret.txt"));
        assert!(!searcher.can_touch_filesystem_for_path(r"\\?\UNC\192.0.2.1\share\secret.txt"));
        assert!(searcher.can_touch_filesystem_for_path(r"\\?\D:\workspace\app\src\bundle.js"));

        // P1-13: Searcher 读取侧二次敏感路径拦截覆盖 search / preview / preview_windows / read_indexed_content_chunk
        let all_probe = searcher.search("shared_rel_filter_probe", 10)?;
        assert!(
            all_probe
                .iter()
                .all(|h| !h.path.contains(".env.production")),
            "Searcher 输出层必须二次拦截敏感路径"
        );
        assert!(
            searcher
                .preview(r"D:\workspace\app\.env.production", "secret_val")?
                .is_none()
        );
        assert!(
            searcher
                .preview_windows(r"D:\workspace\app\.env.production", "secret_val", 4)?
                .is_none()
        );
        assert!(
            searcher
                .read_indexed_content_chunk(r"D:\workspace\app\.env.production", 0, 100)?
                .is_none()
        );

        // P1-14: 超长单行连续命中单窗硬上限（<= 2400 chars）与搜索摘要硬上限（<= 600 chars）
        let tok_hits = searcher.search("tok", 5)?;
        assert_eq!(tok_hits.len(), 1);
        assert!(tok_hits[0].snippet.chars().count() <= MAX_SNIPPET_HARD_CHARS);
        for r in &tok_hits[0].highlighted {
            assert!(r.start < r.end && r.end <= tok_hits[0].snippet.len());
        }
        let min_prev = searcher
            .preview_windows(r"D:\workspace\app\src\bundle.js", "tok", 3)?
            .unwrap();
        assert!(!min_prev.windows.is_empty());
        for win in &min_prev.windows {
            assert!(
                win.snippet.chars().count() <= MAX_SINGLE_PREVIEW_WINDOW_CHARS,
                "单个预览窗不得被连续命中无界撑大，实际字符数: {}",
                win.snippet.chars().count()
            );
            for r in &win.highlighted {
                assert!(r.start < r.end && r.end <= win.snippet.len());
            }
        }

        // P1-14: 超长 query（> 4096 bytes）立即报错拦截
        let huge_q = "a ".repeat(2500);
        assert!(huge_q.len() > MAX_QUERY_BYTES);
        assert!(searcher.search(&huge_q, 5).is_err());
        assert!(
            searcher
                .preview(r"D:\workspace\app\src\bundle.js", &huge_q)
                .is_err()
        );
        assert!(
            searcher
                .preview_windows(r"D:\workspace\app\src\bundle.js", &huge_q, 3)
                .is_err()
        );

        // P1-16: limit == 0 安全返回 Err，绝不触发 Tantivy TopDocs assert_ne!(limit, 0) panic
        assert!(searcher.search("tok", 0).is_err());

        // P1-17: ext_group 支持前导 `.` 与空白/大写清洗；相对 exclude_paths/path_prefix 精准目录边界匹配且不误伤 my_tests
        let dot_ext_page = searcher.search_paged_with_filters(
            "shared_rel_filter_probe",
            10,
            0,
            SortMode::Relevance,
            SearchFilters {
                ext_group: Some(&[" .RS "]),
                exclude_paths: Some(&["tests"]),
                ..SearchFilters::default()
            },
        )?;
        assert_eq!(dot_ext_page.total, 1);
        assert_eq!(dot_ext_page.hits.len(), 1);
        assert_eq!(
            dot_ext_page.hits[0].path,
            r"D:\workspace\app\my_tests\keep_me.rs"
        );

        let rel_inc_page = searcher.search_paged_with_filters(
            "shared_rel_filter_probe",
            10,
            0,
            SortMode::Relevance,
            SearchFilters {
                path_prefix: Some("app/tests"),
                ..SearchFilters::default()
            },
        )?;
        assert_eq!(rel_inc_page.total, 1);
        assert_eq!(
            rel_inc_page.hits[0].path,
            r"D:\workspace\app\tests\integration.rs"
        );

        // P1-13 深度防御：即便调用方通过已注册根内的软链/目录联接经 canonicalize() 解析到了已注销孤儿根的文档，
        // resolve_indexed_path 也必须在命中后再次核验 stored_path 归属当前 registered_roots，且 reload() 同步刷新根表。
        let storage = tempfile::tempdir()?;
        let disk_idx = storage.path().join("index");
        let root_keep = tempfile::Builder::new()
            .prefix("dowse-sr-keep-")
            .tempdir()?;
        let root_orphan = tempfile::Builder::new()
            .prefix("dowse-sr-orph-")
            .tempdir()?;
        let keep_file = root_keep.path().join("keep.md");
        let orphan_file = root_orphan.path().join("orphan.md");
        std::fs::write(&keep_file, "post_lookup_root_guard_token alpha")?;
        std::fs::write(&orphan_file, "post_lookup_root_guard_token secret_orphan")?;

        crate::rebuild_index(&disk_idx, root_keep.path())?;
        {
            let mut updater = crate::IndexUpdater::open(&disk_idx)?;
            crate::index_root_incremental(&disk_idx, root_orphan.path(), &mut updater)?;
        }
        let disk_searcher = Searcher::open_manual_reload(&disk_idx)?;
        let orphan_canon_str = orphan_file.canonicalize()?.to_string_lossy().into_owned();
        assert!(
            disk_searcher
                .preview_windows(&orphan_canon_str, "secret_orphan", 2)?
                .is_some()
        );

        // 模拟 meta.json 已移除 root_orphan，但 Tantivy 段内尚未清掉孤儿文档，且 disk_searcher 是旧缓存实例
        let meta_file = storage.path().join("index-meta.json");
        let mut meta_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta_file)?)?;
        meta_json["roots"] = serde_json::json!([root_keep.path().canonicalize()?]);
        std::fs::write(&meta_file, serde_json::to_vec(&meta_json)?)?;

        disk_searcher.reload()?;
        assert!(
            disk_searcher
                .preview(&orphan_canon_str, "secret_orphan")?
                .is_none(),
            "reload 刷新 registered_roots 后，孤儿根文档在 preview 中必须被后置校验拦截"
        );
        assert!(
            disk_searcher
                .preview_windows(&orphan_canon_str, "secret_orphan", 2)?
                .is_none()
        );
        assert!(
            disk_searcher
                .read_indexed_content_chunk(&orphan_canon_str, 0, 100)?
                .is_none()
        );

        #[cfg(windows)]
        {
            // 在已注册 root_keep 内创建指向已注销 root_orphan 的目录联接（Junction）：
            // 输入路径字面上位于 root_keep 内，但 canonicalize() 会落到孤儿根文档，必须同样返回 None！
            let junction_dir = root_keep.path().join("linked_orphan_dir");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction_dir)
                .arg(root_orphan.path())
                .output();
            if let Ok(out) = status
                && out.status.success()
            {
                let via_junction = junction_dir
                    .join("orphan.md")
                    .to_string_lossy()
                    .into_owned();
                assert!(
                    disk_searcher
                        .preview_windows(&via_junction, "secret_orphan", 2)?
                        .is_none(),
                    "通过已注册根内目录联接绕过前置校验的孤儿文档，必须被 resolve_indexed_path 后置根校验拦截"
                );
                assert!(
                    disk_searcher
                        .read_indexed_content_chunk(&via_junction, 0, 100)?
                        .is_none()
                );
                let _ = std::fs::remove_dir(&junction_dir);
            }
        }

        Ok(())
    }
}
