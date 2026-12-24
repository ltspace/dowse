//! 只读搜索入口。[`Searcher::open`] 打开一个索引的只读句柄，
//! [`Searcher::search`]/[`Searcher::search_filtered`]/[`Searcher::search_advanced`]
//! 执行查询并返回 [`SearchHit`]（含 BM25 分数、命中片段、高亮区间），
//! [`SortMode`] 控制按相关性还是按 mtime/size 排序。也提供按路径取更大窗口
//! 预览内容（[`PreviewHit`]）、多处命中跳转预览窗口（[`PreviewDetail`]/[`PreviewWindow`]）
//! 和分块读取已索引正文（[`IndexedContentChunk`]）的能力。

use std::collections::HashSet;
use std::ops::{Bound, Range};
use std::path::Path;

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
        || !query
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch.is_whitespace() || matches!(ch, '-' | '_' | '.'))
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
            Some(Kind::Word) => parts.push(TypeaheadPart::Word(value.to_lowercase())),
            None => {}
        }
    };

    for ch in query.trim().chars() {
        let next = if crate::tokenizer::is_cjk(ch) {
            Some(Kind::Cjk)
        } else if ch.is_alphanumeric() {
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
        TypeaheadPart::Word(word) => Some(word),
    }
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
/// （全部小写化以避开 Tantivy 大写保留字 `AND`/`OR`/`NOT`/`IN`/`TO`）。
fn sanitize_literal_query(raw: &str) -> String {
    let mut buf = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_alphanumeric() || crate::tokenizer::is_cjk(ch) {
            for lower in ch.to_lowercase() {
                buf.push(lower);
            }
        } else {
            buf.push(' ');
        }
    }
    buf.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 常见前缀直接查索引期 edge-ngram 的精确 term；超过索引上限的极端长词改走
/// Tantivy 的正则自动机。后者没有“最多展开 N 个词项”的截断，因此仍保持集合单调。
fn word_prefix_query(prefix_field: Field, word_field: Field, text: &str) -> Result<Box<dyn Query>> {
    if text.chars().count() <= crate::tokenizer::AUTOCOMPLETE_MAX_PREFIX_CHARS {
        return Ok(term_query(prefix_field, text));
    }
    Ok(Box::new(RegexQuery::from_pattern(
        &format!("{text}.*"),
        word_field,
    )?))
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

/// 搜索结果列表里单条摘要的目标字符数（跟 tantivy `SnippetGenerator::set_max_num_chars` 对齐）。
const SNIPPET_MAX_CHARS: usize = 160;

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
        let index = Index::open_in_dir(&data_dir)
            .context("打不开索引目录，先跑 `dowse index <目录>` 建一次索引")?;
        register_tokenizers(&index);

        let (_, fields) = build_schema();
        // 不带字段前缀的查询词，默认同时查文件名和正文
        let mut parser = QueryParser::for_index(&index, vec![fields.name, fields.content]);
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
        // 把查询串解析成（检索用查询, 只含内容词的高亮查询）：普通输入走稳定的
        // autocomplete 召回；查询语法和结构化操作符仍按原 QueryParser/规则拼。摘要只
        // 认内容词那份，path:/mtime:/size: 这些操作符不进高亮（它们的 term 落在别的
        // 字段上，SnippetGenerator 绑定在 content 字段，本就不会拿它们去标原文，这里
        // 再用纯内容查询喂它是双保险，也让意图更清楚）。
        let typeahead_prefix = typeahead_prefix_token(query_str);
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

        // 相关性排序保留真实 BM25 分数；其余三档按 fast field 排，doc 顺序
        // 就是最终顺序，score 字段填 0.0——非相关性排序下这个分数没有意义，
        // 调用方（前端/MCP）不应该拿它做展示或二次排序。
        //
        // 每档都把 `TopDocs`（带 offset）和 `Count` 打成 tuple 收集器一次跑完：
        // TopDocs 和 Count 本来都要遍历全部命中文档，合成一次遍历顺带拿到总数，
        // 供分页调用方判断还有没有下一页。
        let (addrs, total): (Vec<(f32, DocAddress)>, usize) = match sort {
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

        let mut hits = Vec::with_capacity(addrs.len());
        for (score, addr) in addrs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let path = doc
                .get_first(self.fields.path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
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
            let is_paged_pdf = ext_lower == "pdf" && content.contains('\x0C');
            let (first_line, first_page) = if !content.is_empty()
                && (is_paged_pdf || is_line_oriented_file(&ext_lower, kind))
            {
                let prefix_slice = truncate_scan_window(content);
                let mut ranges =
                    collect_content_match_ranges(prefix_slice, query_str).unwrap_or_default();
                if ranges.is_empty() && prefix_slice.len() < content.len() {
                    ranges = collect_content_match_ranges(content, query_str).unwrap_or_default();
                }
                if let Some(first) = ranges.first() {
                    location_at_offset(content, &ext_lower, kind, is_paged_pdf, first.start)
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };

            let (snippet, highlighted) = match typeahead_prefix.as_deref() {
                Some(prefix) => {
                    snippet_for_typeahead_prefix(&snippet_gen, content, prefix, SNIPPET_MAX_CHARS)
                }
                None => snippet_with_fallback(&snippet_gen, content, SNIPPET_MAX_CHARS),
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
        match self.parser.parse_query(raw) {
            Ok(q) => Ok(q),
            Err(_) => {
                let sanitized = sanitize_literal_query(raw);
                if sanitized.is_empty() {
                    Ok(Box::new(BooleanQuery::new(Vec::new())))
                } else {
                    Ok(self
                        .parser
                        .parse_query(&sanitized)
                        .unwrap_or_else(|_| Box::new(BooleanQuery::new(Vec::new()))))
                }
            }
        }
    }

    fn build_queries(&self, query_str: &str) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let parsed = query::parse(query_str)?;
        if !parsed.has_operators {
            let normalized = query::normalize_tag_separators(query_str);
            if let Some(parts) = plain_typeahead_parts(&normalized) {
                let prefix_last = !normalized.chars().last().is_some_and(char::is_whitespace);
                return self.build_typeahead_queries(&normalized, &parts, prefix_last);
            }
            return Ok((
                self.parse_query_resilient(&normalized)?,
                self.parse_query_resilient(&normalized)?,
            ));
        }
        self.build_from_parsed(&parsed)
    }

    /// 普通输入走独立 autocomplete 召回通道：每个 CJK 连续段是逐字短语，普通词的
    /// 最后一段查索引期前缀，之前的段精确 AND。主 jieba 查询只是 Should 加分，
    /// 所以分词边界无论怎样变化，都只能改变排序，不能让更长查询凭空新增文档。
    fn build_typeahead_queries(
        &self,
        query_str: &str,
        parts: &[TypeaheadPart],
        prefix_last: bool,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let last = parts.len() - 1;
        let mut recall = Vec::with_capacity(parts.len());
        let mut snippet = Vec::with_capacity(parts.len());

        for (index, part) in parts.iter().enumerate() {
            let (name_query, content_query, snippet_query) = match part {
                TypeaheadPart::Cjk(chars) => (
                    cjk_phrase_query(self.fields.name_chars, chars),
                    cjk_phrase_query(self.fields.content_chars, chars),
                    cjk_phrase_query(self.fields.content_chars, chars),
                ),
                TypeaheadPart::Word(word) if prefix_last && index == last => (
                    word_prefix_query(self.fields.name_prefixes, self.fields.name, word)?,
                    word_prefix_query(self.fields.content_prefixes, self.fields.content, word)?,
                    word_prefix_query(self.fields.content_prefixes, self.fields.content, word)?,
                ),
                TypeaheadPart::Word(word) => (
                    word_prefix_query(self.fields.name_prefixes, self.fields.name, word)?,
                    term_query(self.fields.content, word),
                    term_query(self.fields.content, word),
                ),
            };
            recall.push((
                Occur::Must,
                Box::new(BooleanQuery::new(vec![
                    (Occur::Should, name_query),
                    (Occur::Should, content_query),
                ])) as Box<dyn Query>,
            ));
            snippet.push((Occur::Must, snippet_query));
        }

        let stable_recall = Box::new(BooleanQuery::new(recall)) as Box<dyn Query>;
        let relevance_boost = BoostQuery::new(self.parse_query_resilient(query_str)?, 2.0);
        Ok((
            Box::new(BooleanQuery::new(vec![
                (Occur::Must, stable_recall),
                (Occur::Should, Box::new(relevance_boost)),
            ])),
            Box::new(BooleanQuery::new(snippet)),
        ))
    }

    /// 把结构化的 [`query::Parsed`] 拼成（检索查询, 纯内容高亮查询）。
    ///
    /// 组内各条件 AND（`Occur::Must`，排除词走 `Occur::MustNot`），组间 OR
    /// （`Occur::Should`），落实"AND 优先级高于 OR"。纯内容查询把所有组的正内容词
    /// 以 `Should` 并起来喂给 SnippetGenerator——高亮只关心"哪些词出现在原文里"，
    /// 不需要复刻 AND/OR 的结构。
    fn build_from_parsed(
        &self,
        parsed: &query::Parsed,
    ) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let mut group_queries: Vec<Box<dyn Query>> = Vec::new();
        // 所有组的正内容词并集，只给高亮用。
        let mut content_only: Vec<(Occur, Box<dyn Query>)> = Vec::new();

        for group in &parsed.groups {
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();

            for term in &group.content {
                // 内容词原样交给主 QueryParser（同时查 name+content，短语/子词都由它处理），
                // 遇到代码标点/未知字段前缀时自动降级为字面分词查询。
                clauses.push((Occur::Must, self.parse_query_resilient(term)?));
                // 再解析一份进高亮集合——Box<dyn Query> 不能克隆，只能重解析一次。
                content_only.push((Occur::Should, self.parse_query_resilient(term)?));
            }
            for text in &group.texts {
                let (retrieval_q, snippet_q) = self.build_text_query(text)?;
                clauses.push((Occur::Must, retrieval_q));
                content_only.push((Occur::Should, snippet_q));
            }
            for term in &group.excluded {
                clauses.push((Occur::MustNot, self.parse_query_resilient(term)?));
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

            // 只有排除条件、没有任何正向条件的组（如 `-草稿` 单独成组）：tantivy 的
            // BooleanQuery 只有 MustNot 会匹配空集，补一个 AllQuery 当正向底座，
            // 语义才是"全部里排掉这些"。
            let has_positive = clauses.iter().any(|(occ, _)| *occ != Occur::MustNot);
            if !has_positive {
                clauses.push((Occur::Must, Box::new(AllQuery)));
            }
            group_queries.push(Box::new(BooleanQuery::new(clauses)));
        }

        let retrieval: Box<dyn Query> = if group_queries.len() == 1 {
            // 单组不套 OR 外壳，省一层 BooleanQuery。
            group_queries.pop().expect("已判定非空")
        } else {
            let shoulds = group_queries
                .into_iter()
                .map(|q| (Occur::Should, q))
                .collect();
            Box::new(BooleanQuery::new(shoulds))
        };

        // 纯内容查询可能为空（整串只有操作符、没有内容词）：空 BooleanQuery 不匹配任何
        // term，SnippetGenerator 拿不到高亮词，摘要走"文档开头无高亮"兜底，符合预期。
        let snippet: Box<dyn Query> = Box::new(BooleanQuery::new(content_only));
        Ok((retrieval, snippet))
    }

    /// 把一条 `text:` / `content:` 操作数拼成仅检索正文 / OCR 文本的查询，
    /// 不匹配文件名（Issue #61）。返回 `(检索查询, 摘要高亮查询)`。
    fn build_text_query(&self, text: &query::TextTerm) -> Result<(Box<dyn Query>, Box<dyn Query>)> {
        let mut tokenizer = crate::tokenizer::MixedTokenizer::new();
        let mut stream = tokenizer.token_stream(&text.operand);
        let mut terms: Vec<Term> = Vec::new();
        while stream.advance() {
            terms.push(Term::from_field_text(
                self.fields.content,
                &stream.token().text,
            ));
        }
        if terms.is_empty() {
            bail!(
                "text: 操作数 \"{}\" 里没有可检索的内容（全是标点/空白？）",
                text.operand
            );
        }

        let make_content_query = |terms: &[Term]| -> Box<dyn Query> {
            if text.phrase && terms.len() >= 2 {
                Box::new(PhraseQuery::new(terms.to_vec()))
            } else if terms.len() == 1 {
                Box::new(TermQuery::new(
                    terms[0].clone(),
                    IndexRecordOption::WithFreqs,
                ))
            } else {
                let clauses = terms
                    .iter()
                    .map(|t| {
                        (
                            Occur::Must,
                            Box::new(TermQuery::new(t.clone(), IndexRecordOption::WithFreqs))
                                as Box<dyn Query>,
                        )
                    })
                    .collect();
                Box::new(BooleanQuery::new(clauses))
            }
        };

        let snippet_query = make_content_query(&terms);

        // 非短语且含连续汉字时，按 `content_chars` 逐字短语匹配 CJK 段，避免因 jieba
        // 把“北极星”切成单 token 而漏掉 `text:北极`。
        if !text.phrase
            && let Some(parts) = plain_typeahead_parts(&text.operand)
            && parts.iter().any(|p| matches!(p, TypeaheadPart::Cjk(_)))
        {
            let clauses: Vec<(Occur, Box<dyn Query>)> = parts
                .into_iter()
                .map(|part| {
                    let q: Box<dyn Query> = match part {
                        TypeaheadPart::Cjk(chars) => {
                            cjk_phrase_query(self.fields.content_chars, &chars)
                        }
                        TypeaheadPart::Word(word) => term_query(self.fields.content, &word),
                    };
                    (Occur::Must, q)
                })
                .collect();
            return Ok((Box::new(BooleanQuery::new(clauses)), snippet_query));
        }

        Ok((make_content_query(&terms), snippet_query))
    }

    /// 把一条 `path:` 操作数拼成 path_text 字段上的查询。
    ///
    /// 用跟索引侧同一个 [`crate::tokenizer::MixedTokenizer`] 把操作数切成 token，
    /// 保证"查"和"建"两侧口径一致（否则大小写/子词边界对不上就搜不到）。带引号的
    /// 操作数（`path:"my docs"`）且切出多个 token 时按短语（相邻位置）匹配，落实
    /// "按整体处理"；否则多个 token 之间 AND、单 token 直接一个 TermQuery。
    fn build_path_query(&self, path: &query::PathTerm) -> Result<Box<dyn Query>> {
        let mut tokenizer = crate::tokenizer::MixedTokenizer::new();
        let mut stream = tokenizer.token_stream(&path.operand);
        let mut terms: Vec<Term> = Vec::new();
        while stream.advance() {
            terms.push(Term::from_field_text(
                self.fields.path_text,
                &stream.token().text,
            ));
        }
        if terms.is_empty() {
            bail!(
                "path: 操作数 \"{}\" 里没有可检索的内容（全是标点/空白？）",
                path.operand
            );
        }
        if path.phrase && terms.len() >= 2 {
            return Ok(Box::new(PhraseQuery::new(terms)));
        }
        if terms.len() == 1 {
            let term = terms.pop().expect("刚判过长度为 1");
            return Ok(Box::new(TermQuery::new(term, IndexRecordOption::Basic)));
        }
        let clauses: Vec<(Occur, Box<dyn Query>)> = terms
            .into_iter()
            .map(|t| {
                (
                    Occur::Must,
                    Box::new(TermQuery::new(t, IndexRecordOption::Basic)) as Box<dyn Query>,
                )
            })
            .collect();
        Ok(Box::new(BooleanQuery::new(clauses)))
    }

    /// 构造扩展名分组过滤查询（`exts` 为空切片时返回 `None`）。
    pub(crate) fn build_ext_group_query(&self, exts: &[&str]) -> Option<Box<dyn Query>> {
        if exts.is_empty() {
            return None;
        }
        let ext_should: Vec<(Occur, Box<dyn Query>)> = exts
            .iter()
            .map(|ext| {
                let term = Term::from_field_text(self.fields.ext, &ext.to_ascii_lowercase());
                (
                    Occur::Should,
                    Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                )
            })
            .collect();
        Some(Box::new(BooleanQuery::new(ext_should)))
    }

    /// 构造精确目录边界的 `path` 字段过滤查询（0 权重过滤，不干扰 BM25 打分）。
    ///
    /// 同时兼容字面归一形态与磁盘 canonicalize（展开 Windows 8.3 短名）后的形态，确保
    /// 无论索引存的是原始路径还是 `\\?\` 扩展长路径，都能严格按目录分隔符边界命中。
    pub(crate) fn build_path_prefix_query(&self, raw_prefix: &str) -> Result<Box<dyn Query>> {
        let trimmed = raw_prefix.trim();
        if trimmed.is_empty() {
            bail!("path_prefix 不能为空");
        }
        let primary_pattern = path_prefix_regex_pattern(trimmed)?;
        let mut queries: Vec<(Occur, Box<dyn Query>)> = vec![(
            Occur::Should,
            Box::new(RegexQuery::from_pattern(
                &primary_pattern,
                self.fields.path,
            )?) as Box<dyn Query>,
        )];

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
    /// 每根一项要显示"路径 + N 篇"。查询构造跟 `updater.rs::delete_tree`
    /// 是同一套"精确项 ∪ 前缀区间"思路（同前缀不误伤兄弟目录），这里只读
    /// 计数、不删文档。
    pub fn count_under(&self, root: &Path) -> Result<u64> {
        let exact = root.to_string_lossy().into_owned();
        let mut prefix = exact.clone();
        if !prefix.ends_with(std::path::MAIN_SEPARATOR) {
            prefix.push(std::path::MAIN_SEPARATOR);
        }
        let upper = format!("{prefix}\u{10FFFF}");

        let exact_query = TermQuery::new(
            Term::from_field_text(self.fields.path, &exact),
            IndexRecordOption::Basic,
        );
        let subtree_query = RangeQuery::new(
            Bound::Included(Term::from_field_text(self.fields.path, &prefix)),
            Bound::Excluded(Term::from_field_text(self.fields.path, &upper)),
        );
        let query = BooleanQuery::new(vec![
            (Occur::Should, Box::new(exact_query) as Box<dyn Query>),
            (Occur::Should, Box::new(subtree_query) as Box<dyn Query>),
        ]);

        let searcher = self.reader.searcher();
        Ok(searcher.search(&query, &Count)? as u64)
    }

    /// 重新加载 reader，读到最新一次 commit 的段。
    ///
    /// MCP server 是独立进程，只读打开浮窗侧持有写权的同一份索引：tantivy 的段文件
    /// 不可变、读写可跨进程共存，但 reader 不会自己感知到别的进程提交了新段。
    /// 调用方（MCP 工具处理函数）应在每次请求前调用一次，保证读到浮窗侧最新的索引状态。
    pub fn reload(&self) -> Result<()> {
        self.reader.reload().context("索引 reader 重载失败")
    }

    fn path_lookup_candidates(path: &str) -> Vec<String> {
        let mut out = Vec::with_capacity(4);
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
        if let Ok(canon) = std::path::Path::new(path).canonicalize() {
            push_unique(&mut out, canon.to_string_lossy().into_owned());
        }
        out
    }

    fn resolve_indexed_path(
        &self,
        searcher: &tantivy::Searcher,
        path: &str,
    ) -> Result<Option<(String, tantivy::DocAddress)>> {
        for cand in Self::path_lookup_candidates(path) {
            let path_query = TermQuery::new(
                Term::from_field_text(self.fields.path, &cand),
                IndexRecordOption::Basic,
            );
            let docs = searcher.search(&path_query, &TopDocs::with_limit(1).order_by_score())?;
            if let Some((_, addr)) = docs.into_iter().next() {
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
            bail!("max_chars 必须大于 0");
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
        let searcher = self.reader.searcher();
        let typeahead_prefix = typeahead_prefix_token(query_str);
        let Some((matched_path, _)) = self.resolve_indexed_path(&searcher, path)? else {
            return Ok(None);
        };
        let path_term = Term::from_field_text(self.fields.path, &matched_path);
        let path_query = TermQuery::new(path_term, IndexRecordOption::Basic);

        // path 精确匹配 AND 用户查询词的**内容词部分**：既锁定这一篇文档，又让
        // SnippetGenerator 拿到内容词去定位高亮位置。用内容词那份而不是整串，是为了
        // 让预览查询词里若带了 path:/mtime:/size: 等操作符时不会把预览搞挂——操作符
        // 交给搜索层过滤即可，预览只关心"高亮哪些词"。普通输入下这份对应正文侧的
        // autocomplete 召回条件。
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
            let (snippet, highlighted) = match typeahead_prefix.as_deref() {
                Some(prefix) => {
                    snippet_for_typeahead_prefix(&snippet_gen, content, prefix, PREVIEW_MAX_CHARS)
                }
                None => snippet_with_fallback(&snippet_gen, content, PREVIEW_MAX_CHARS),
            };
            let (size, mtime, ext) = self.doc_meta(&doc);
            return Ok(Some(PreviewHit {
                snippet,
                highlighted,
                size,
                mtime,
                ext,
            }));
        }

        // 查询词和该文档实际不匹配（比如查询语法变了，或者调用方传了不相关的 query_str）：
        // 退回纯路径匹配，给文档开头一段没有高亮的预览，而不是彻底失败。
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
    /// 并精确计算每个窗口对应的 1-based 源码行号或分页 PDF 页码。
    ///
    /// - 邻近命中会自动聚类进同一个不重叠上下文窗口（每窗约 1200 字符）；
    /// - 若正文内无查询词命中（如仅文件名匹配），仍返回文档开头的 1 个兜底窗口
    ///   （`highlighted` 为空，`match_count` 为 `0`，文本文件 `line` 为 `Some(1)`，
    ///   带 `\x0C` 分页符的 PDF `page` 为 `Some(1)`）；
    /// - 切片内所有 `\x0C` 分页符均被干净剔除，并同步修正后续 UTF-8 多字节高亮区间偏移；
    /// - `path` 不在索引中时返回 `Ok(None)`。
    pub fn preview_windows(
        &self,
        path: &str,
        query_str: &str,
        max_windows: usize,
    ) -> Result<Option<PreviewDetail>> {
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
        let is_paged_pdf = ext_lower == "pdf" && content.contains('\x0C');
        let all_matches = collect_content_match_ranges(content, query_str)?;
        let match_count = all_matches.len();

        if all_matches.is_empty() {
            let win_end = step_forward_chars(content, 0, PREVIEW_WINDOW_CHARS);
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

        let mut windows = Vec::with_capacity(all_matches.len().min(window_cap));
        let mut idx = 0usize;
        let mut prev_win_end = 0usize;
        let mut char_cursor_byte = 0usize;
        let mut char_cursor_count = 0usize;

        while idx < all_matches.len() && windows.len() < window_cap {
            let first = &all_matches[idx];
            let raw_start = step_back_chars(content, first.start, PREVIEW_WINDOW_LEAD_CHARS)
                .max(prev_win_end)
                .min(first.start);
            let win_start = if is_paged_pdf
                && let Some(rel_ff) = content[raw_start..first.start].rfind('\x0C')
            {
                let mut page_start = raw_start + rel_ff + 1;
                while page_start < first.start
                    && matches!(content.as_bytes()[page_start], b'\n' | b'\r')
                {
                    page_start += 1;
                }
                page_start
            } else {
                snap_window_start_to_line(content, raw_start, first.start)
            };
            char_cursor_count += content[char_cursor_byte..win_start].chars().count();
            char_cursor_byte = win_start;
            let char_offset = char_cursor_count;

            let mut win_end =
                step_forward_chars(content, win_start, PREVIEW_WINDOW_CHARS).max(first.end);

            let mut end_idx = idx + 1;
            while end_idx < all_matches.len() {
                let candidate = &all_matches[end_idx];
                if is_paged_pdf && content[first.start..candidate.start].contains('\x0C') {
                    let prev_end = all_matches[end_idx - 1].end;
                    if let Some(rel_ff) = content[prev_end..candidate.start].find('\x0C') {
                        win_end = win_end.min(prev_end + rel_ff).max(prev_end);
                    }
                    break;
                }
                if candidate.end <= win_end {
                    end_idx += 1;
                } else {
                    win_end = win_end
                        .min(candidate.start)
                        .max(all_matches[end_idx - 1].end);
                    break;
                }
            }

            let anchor = first.start;
            let (line, page) = location_at_offset(content, &ext_lower, kind, is_paged_pdf, anchor);
            let rel_ranges: Vec<Range<usize>> = all_matches[idx..end_idx]
                .iter()
                .map(|r| (r.start - win_start)..(r.end - win_start))
                .collect();
            let (snippet, highlighted) =
                strip_form_feeds_and_adjust_ranges(&content[win_start..win_end], rel_ranges);

            windows.push(PreviewWindow {
                snippet,
                highlighted,
                char_offset,
                line,
                page,
            });

            prev_win_end = win_end;
            idx = end_idx;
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

/// 在 UTF-8 字符边界上查找用户仍在输入的最后一段。中文按原字面匹配，ASCII
/// 忽略大小写；返回的仍是原文 byte range，可直接交给前端切片。
fn literal_prefix_ranges(text: &str, prefix: &str) -> Vec<Range<usize>> {
    if prefix.is_empty() || prefix.len() > text.len() {
        return Vec::new();
    }

    text.char_indices()
        .filter_map(|(start, _)| {
            let end = start + prefix.len();
            (end <= text.len()
                && text.is_char_boundary(end)
                && text[start..end].eq_ignore_ascii_case(prefix))
            .then_some(start..end)
        })
        .collect()
}

/// autocomplete 辅助字段不属于正文原字段，SnippetGenerator 不会据此计算高亮。
/// 若扫描窗口里有字面前缀，主动
/// 取它周围的窗口并只高亮用户已经输入的部分；命中只在文件名或超长正文后段时，
/// 仍复用原来的安全兜底，保持截断边界不变。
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
    (fragment, highlighted)
}

/// 在截断后的扫描窗口内生成摘要；如果窗口内一个命中区间都没有（比如命中词
/// 只出现在文档中后段、被截断切掉了），退回“文档开头一段、无高亮”的摘录，
/// 跟 `preview()` 里查询词和文档完全不匹配时的回退写法保持一致——
/// 都是“有文件但没有预览片段”的可接受降级，而不是给用户一个空字符串。
fn snippet_with_fallback(
    snippet_gen: &SnippetGenerator,
    content: &str,
    fallback_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let scan_window = truncate_scan_window(content);
    let snippet = snippet_gen.snippet(scan_window);
    if !snippet.highlighted().is_empty() {
        return (
            snippet.fragment().to_owned(),
            normalize_ranges(snippet.highlighted().to_vec()),
        );
    }

    let head: String = content.chars().take(fallback_chars).collect();
    (head, Vec::new())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixRoot {
    Drive(char),
    Unc,
    PosixRoot,
    Relative,
}

/// 把用户传入的目录前缀编译为 `fields.path`（STRING）上的锚定正则表达式：
/// 兼容可选 `\\?\` / `\\?\UNC\` 前缀、正反斜杠混写与大小写不敏感，并强制末尾带 `[\\/].+`
/// 分隔符边界，防止 `D:\docs` 误命中同级兄弟目录 `D:\docs中文` 或 `D:\docs2`。
fn path_prefix_regex_pattern(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("path_prefix 不能为空");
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
        bail!("UNC path_prefix 至少需要包含服务器与共享名，例如 \\\\server\\share");
    }
    if root == PrefixRoot::Relative && components.is_empty() {
        bail!("path_prefix 不能为空或仅含当前目录符号");
    }

    let mut pattern = String::with_capacity(trimmed.len() * 4 + 32);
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
            pattern.push_str(r"[\\/].+");
        }
        PrefixRoot::Unc => {
            pattern.push_str(r"(?:\\\\\?\\[uU][nN][cC]\\|\\\\|//)");
            for (idx, comp) in components.iter().enumerate() {
                if idx > 0 {
                    pattern.push_str(r"[\\/]");
                }
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            pattern.push_str(r"[\\/].+");
        }
        PrefixRoot::PosixRoot => {
            for comp in &components {
                pattern.push_str(r"[\\/]");
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            pattern.push_str(r"[\\/].+");
        }
        PrefixRoot::Relative => {
            for (idx, comp) in components.iter().enumerate() {
                if idx > 0 {
                    pattern.push_str(r"[\\/]");
                }
                push_case_insensitive_regex_literal(comp, &mut pattern);
            }
            pattern.push_str(r"[\\/].+");
        }
    }
    Ok(pattern)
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

/// 正文高亮匹配单元：覆盖输入即搜（CJK 连续子串 / 末尾词前缀）与结构化分词（单 token / 相邻短语）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ContentMatcher {
    CjkSubstring(String),
    WordPrefix(String),
    ExactToken(String),
    TokenPhrase(Vec<String>),
}

fn tokenize_query_terms(text: &str) -> Vec<String> {
    let mut tokenizer = crate::tokenizer::MixedTokenizer::new();
    let mut stream = tokenizer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

fn push_phrase_or_token_matcher(text: &str, out: &mut Vec<ContentMatcher>) {
    let mut terms = tokenize_query_terms(text);
    if terms.len() == 1 {
        out.push(ContentMatcher::ExactToken(terms.pop().expect("len == 1")));
    } else if terms.len() >= 2 {
        out.push(ContentMatcher::TokenPhrase(terms));
    }
}

/// 解析交给 QueryParser 的自由文本片段（如带引号短语、通配符或普通词组），只提取正向正文匹配项。
fn push_freeform_matchers(raw: &str, out: &mut Vec<ContentMatcher>) {
    let chars: Vec<(usize, char)> = raw.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].1.is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i].1 == '"' {
            let start_byte = chars[i].0 + 1;
            i += 1;
            let mut end_byte = raw.len();
            while i < chars.len() {
                if chars[i].1 == '"' {
                    end_byte = chars[i].0;
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_phrase_or_token_matcher(&raw[start_byte..end_byte], out);
            continue;
        }

        let start_byte = chars[i].0;
        let mut end_byte = raw.len();
        while i < chars.len() {
            if chars[i].1.is_whitespace() || chars[i].1 == '"' {
                end_byte = chars[i].0;
                break;
            }
            i += 1;
        }
        let mut piece = raw[start_byte..end_byte]
            .trim_matches(|c| matches!(c, '(' | ')'))
            .trim_start_matches('+');
        if piece.is_empty()
            || piece.starts_with('-')
            || piece.eq_ignore_ascii_case("AND")
            || piece.eq_ignore_ascii_case("OR")
            || piece.eq_ignore_ascii_case("NOT")
        {
            continue;
        }
        if let Some((field, rest)) = piece.split_once(':') {
            if field.eq_ignore_ascii_case("content") || field.eq_ignore_ascii_case("text") {
                piece = rest.trim_matches('"');
            } else {
                continue;
            }
        }
        if let Some(stem) = piece.strip_suffix('*') {
            let stem = stem.trim_end_matches('*');
            if !stem.is_empty() {
                if stem.chars().all(crate::tokenizer::is_cjk) {
                    out.push(ContentMatcher::CjkSubstring(stem.to_owned()));
                } else {
                    out.push(ContentMatcher::WordPrefix(stem.to_lowercase()));
                }
            }
            continue;
        }
        for term in tokenize_query_terms(piece) {
            out.push(ContentMatcher::ExactToken(term));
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
            for (idx, part) in parts.into_iter().enumerate() {
                match part {
                    TypeaheadPart::Cjk(chars) => {
                        matchers.push(ContentMatcher::CjkSubstring(chars.concat()));
                    }
                    TypeaheadPart::Word(word) if prefix_last && idx == last => {
                        matchers.push(ContentMatcher::WordPrefix(word));
                    }
                    TypeaheadPart::Word(word) => {
                        matchers.push(ContentMatcher::ExactToken(word));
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
            } else if let Some(parts) = plain_typeahead_parts(&text_term.operand)
                && parts.iter().any(|p| matches!(p, TypeaheadPart::Cjk(_)))
            {
                for part in parts {
                    match part {
                        TypeaheadPart::Cjk(chars) => {
                            matchers.push(ContentMatcher::CjkSubstring(chars.concat()));
                        }
                        TypeaheadPart::Word(word) => {
                            matchers.push(ContentMatcher::ExactToken(word));
                        }
                    }
                }
            } else {
                for term in tokenize_query_terms(&text_term.operand) {
                    matchers.push(ContentMatcher::ExactToken(term));
                }
            }
        }
    }

    Ok(matchers)
}

/// 若 `word_slice` 的小写前缀等于 `lower_prefix`，返回该前缀在 `word_slice` 中占用的精确 UTF-8 字节数。
fn match_word_prefix_bytes(word_slice: &str, lower_prefix: &str) -> Option<usize> {
    if lower_prefix.is_empty() {
        return None;
    }
    if word_slice.is_ascii() && lower_prefix.is_ascii() {
        return (word_slice.len() >= lower_prefix.len()
            && word_slice[..lower_prefix.len()].eq_ignore_ascii_case(lower_prefix))
        .then_some(lower_prefix.len());
    }
    let mut expected = lower_prefix.chars();
    for (rel_idx, ch) in word_slice.char_indices() {
        for lc in ch.to_lowercase() {
            match expected.next() {
                Some(exp) if exp == lc => {}
                _ => return None,
            }
        }
        let end_byte = rel_idx + ch.len_utf8();
        if expected.clone().next().is_none() {
            return Some(end_byte);
        }
    }
    None
}

/// 在整篇已索引 `content` 上收集查询词的所有 UTF-8 字节命中区间（已按起点排序并去重合并）。
fn collect_content_match_ranges(content: &str, query_str: &str) -> Result<Vec<Range<usize>>> {
    if content.is_empty() || query_str.trim().is_empty() {
        return Ok(Vec::new());
    }
    let matchers = extract_content_matchers(query_str)?;
    if matchers.is_empty() {
        return Ok(Vec::new());
    }

    let mut raw: Vec<Range<usize>> = Vec::new();
    let mut word_prefixes: Vec<&str> = Vec::new();
    let mut exact_tokens: HashSet<&str> = HashSet::new();
    let mut phrases: Vec<&[String]> = Vec::new();

    for m in &matchers {
        match m {
            ContentMatcher::CjkSubstring(sub) if !sub.is_empty() => {
                for (start, matched) in content.match_indices(sub.as_str()) {
                    raw.push(start..(start + matched.len()));
                }
            }
            ContentMatcher::WordPrefix(prefix) if !prefix.is_empty() => {
                word_prefixes.push(prefix.as_str());
            }
            ContentMatcher::ExactToken(tok) if !tok.is_empty() => {
                exact_tokens.insert(tok.as_str());
            }
            ContentMatcher::TokenPhrase(phrase) if !phrase.is_empty() => {
                phrases.push(phrase.as_slice());
            }
            _ => {}
        }
    }

    if !word_prefixes.is_empty() {
        let mut run_start: Option<usize> = None;
        for (offset, ch) in content.char_indices() {
            if ch.is_alphanumeric() && !crate::tokenizer::is_cjk(ch) {
                run_start.get_or_insert(offset);
            } else if let Some(w_start) = run_start.take() {
                let word = &content[w_start..offset];
                for prefix in &word_prefixes {
                    if let Some(len) = match_word_prefix_bytes(word, prefix) {
                        raw.push(w_start..(w_start + len));
                    }
                }
            }
        }
        if let Some(w_start) = run_start {
            let word = &content[w_start..];
            for prefix in &word_prefixes {
                if let Some(len) = match_word_prefix_bytes(word, prefix) {
                    raw.push(w_start..(w_start + len));
                }
            }
        }
    }

    if !exact_tokens.is_empty() || !phrases.is_empty() {
        let mut tokenizer = crate::tokenizer::MixedTokenizer::new();
        let mut stream = tokenizer.token_stream(content);
        if phrases.is_empty() {
            while stream.advance() {
                let tok = stream.token();
                if exact_tokens.contains(tok.text.as_str()) {
                    raw.push(tok.offset_from..tok.offset_to);
                }
            }
        } else {
            let mut doc_tokens = Vec::new();
            while stream.advance() {
                let tok = stream.token().clone();
                if exact_tokens.contains(tok.text.as_str()) {
                    raw.push(tok.offset_from..tok.offset_to);
                }
                doc_tokens.push(tok);
            }
            for phrase in &phrases {
                let k = phrase.len();
                if k <= doc_tokens.len() {
                    for win in doc_tokens.windows(k) {
                        if win.iter().zip(phrase.iter()).all(|(tok, p)| tok.text == *p) {
                            let start = win.iter().map(|t| t.offset_from).min().unwrap_or(0);
                            let end = win.iter().map(|t| t.offset_to).max().unwrap_or(start);
                            if start < end {
                                raw.push(start..end);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(normalize_ranges(raw))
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
    kind != "image"
        && !matches!(
            ext_lower,
            "pdf" | "docx" | "xlsx" | "pptx" | "png" | "jpg" | "jpeg" | "webp" | "bmp"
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
            Some(crate::ext_groups::CODE),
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
            big_hit.highlighted.is_empty(),
            "命中词被截断窗口挡在外面，摘要应退回无高亮兜底"
        );
        assert!(!big_hit.snippet.is_empty(), "兜底摘要不应该是空字符串");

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
}
